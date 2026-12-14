//! Backups: one file holding every record of a budget, and putting it back.
//!
//! # What a backup holds
//!
//! Every table of budget data, whatever each record's status, because other
//! records depend on them: a transaction still points at the account it was
//! made in after that account is closed, and a split child at its parent.
//! That is accounts, categories (with their hierarchy), transactions (split
//! parents and children, both halves of every transfer), budgets, recurring
//! transactions, savings goals and their contributions, category rules and the
//! history of cancelled subscriptions.
//!
//! # What it leaves out, on purpose
//!
//! See [`EXCLUDED_FROM_BACKUPS`], which is also written into each backup's
//! metadata and shown in Settings. In short: anything that describes this
//! computer or grants access. Settings hold SimpleFIN credentials and the
//! host this computer joined; people, grants, paired devices and the sharing
//! identity decide who may reach the budget, and a restore must never be a
//! way to give someone access; and the encryption setup belongs to this
//! computer's password. A restore never touches any of them.
//!
//! # Restoring
//!
//! A restore happens inside one SQLite transaction, so it either completes or
//! leaves the budget exactly as it was. Before writing anything, every
//! reference in the backup is checked against the records in the backup and
//! those already in the budget; then records go in parents first.
//!
//! Records are matched by id. Ids are random UUIDs (or the fixed ids of the
//! built-in categories), so a record with the same id is the same record, not
//! a coincidence:
//!
//! * **Not in the budget** — added, keeping its id.
//! * **Same id, same content** — already present, skipped. "Content" means
//!   every field a person can see or that the app computes with; bookkeeping
//!   that moves on its own (timestamps, the row version, an account's derived
//!   balance) is ignored.
//! * **Same id, different content** — the same record, changed since the
//!   backup was made. The budget's copy is kept and the record is reported as
//!   such, because the backup is the older of the two.
//!
//! Which of two behaviours applies is decided by the destination:
//!
//! * [`RestoreMode::Empty`] — the budget has no records of its own (only the
//!   built-in categories the app creates on first start). The result is an
//!   exact copy of the backup, ids preserved. A built-in category the backup
//!   holds a changed copy of (renamed, recoloured, switched off) takes the
//!   backup's version.
//! * [`RestoreMode::Merge`] — the budget already has data. Only records it
//!   does not have are added; nothing already there is changed.
//!
//! # Versions
//!
//! Format 2.0 added inactive records, goal contributions, cancelled
//! subscriptions and the origin of category rules. Format 1.0 files are still
//! read; see [`parse_account`] for the one field whose meaning changed.

use chrono::Utc;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

use super::backup_envelope::{self, Envelope, EnvelopeError};
use crate::database::{repository, Database, DatabaseError};
use crate::models::{
    Account, Budget, CancelledSubscription, Category, CategoryRule, GoalContribution,
    RecurringTransaction, SavingsGoal, Transaction,
};

#[derive(Error, Debug)]
pub enum BackupError {
    #[error("The backup file could not be read or written ({0}).")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Database(String),
    #[error("This file is not an indiBudget backup, or it is damaged ({0}).")]
    Serialization(#[from] serde_json::Error),
    #[error("{0}")]
    InvalidBackup(String),
    #[error("This backup uses format {got}, which this version of indiBudget cannot read (it reads {expected}). Update indiBudget and try again.")]
    VersionMismatch { expected: String, got: String },
    #[error(transparent)]
    Envelope(#[from] EnvelopeError),
    /// The restore was stopped and rolled back; the sentence names the record.
    #[error("{0}")]
    Refused(String),
}

impl From<DatabaseError> for BackupError {
    fn from(e: DatabaseError) -> Self {
        BackupError::Database(e.to_string())
    }
}

impl From<rusqlite::Error> for BackupError {
    fn from(e: rusqlite::Error) -> Self {
        BackupError::Database(DatabaseError::from(e).to_string())
    }
}

/// The format this version writes.
pub const BACKUP_VERSION: &str = "2.0";
/// Every format this version can restore.
const READABLE_VERSIONS: &[&str] = &["1.0", "2.0"];

/// What a backup deliberately does not contain, in words a person can read.
///
/// Written into every backup's metadata and shown in Settings, so nobody has
/// to discover by losing them that these stay with the computer.
pub const EXCLUDED_FROM_BACKUPS: &[&str] = &[
    "Settings kept on this computer, including SimpleFIN access details, the budget this computer joined, and acceptance of the user agreement. They hold credentials or describe this computer, so a restore leaves them as they are.",
    "People who can sign in, what each may see, paired devices and this computer's sharing identity. A restore must never be a way to give someone access, so these are not backed up or restored.",
    "The app password and encryption setup, which belong to this computer.",
    "The log of past file imports, which nothing in the app reads.",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupMetadata {
    pub version: String,
    pub created_at: String,
    pub app_version: String,
    pub account_count: usize,
    pub transaction_count: usize,
    pub category_count: usize,
    // Counted from format 2.0; a 1.0 file reads as zero for these.
    #[serde(default)]
    pub budget_count: usize,
    #[serde(default)]
    pub recurring_count: usize,
    #[serde(default)]
    pub goal_count: usize,
    #[serde(default)]
    pub goal_contribution_count: usize,
    #[serde(default)]
    pub category_rule_count: usize,
    #[serde(default)]
    pub cancelled_subscription_count: usize,
    #[serde(default)]
    pub excluded: Vec<String>,
}

/// The file as written. Records stay raw JSON until restore so that legacy
/// fields can be judged on what the file actually says (see [`parse_account`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupData {
    pub metadata: BackupMetadata,
    pub accounts: Vec<Value>,
    pub transactions: Vec<Value>,
    pub categories: Vec<Value>,
    pub budgets: Vec<Value>,
    pub recurring: Vec<Value>,
    pub goals: Vec<Value>,
    #[serde(default)]
    pub goal_contributions: Vec<Value>,
    pub category_rules: Vec<Value>,
    #[serde(default)]
    pub cancelled_subscriptions: Vec<Value>,
}

/// A category rule as backed up: the rule, plus whether a person made it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupCategoryRule {
    #[serde(flatten)]
    pub rule: CategoryRule,
    /// Absent from 1.0 files, which did not record it.
    #[serde(default)]
    pub is_user_created: bool,
}

/// What a backup file is, before any password is asked for.
#[derive(Debug, Clone, Serialize)]
pub struct BackupFileInfo {
    pub encrypted: bool,
    pub created_at: Option<String>,
    /// Only for an unprotected file; a protected one keeps even its counts
    /// inside the encryption.
    pub metadata: Option<BackupMetadata>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreMode {
    /// The budget had no records of its own: the result is an exact copy.
    Empty,
    /// The budget already had data: only records it lacked were added.
    Merge,
}

/// What a restore did, or would do, for one kind of record.
#[derive(Debug, Clone, Serialize)]
pub struct RestoreCounts {
    pub kind: &'static str,
    pub label: &'static str,
    /// The label for exactly one record, so a screen can say "1 account".
    pub singular: &'static str,
    pub in_backup: usize,
    /// Not in the budget before; now added with the backup's id.
    pub added: usize,
    /// Already in the budget, identical; skipped.
    pub already_present: usize,
    /// Already in the budget but changed since the backup; the budget's copy
    /// was kept.
    pub kept_existing: usize,
    /// Built-in categories replaced with the backup's copy (empty mode only).
    pub replaced: usize,
}

/// What actually happened, counted record by record rather than read from the
/// backup file.
#[derive(Debug, Clone, Serialize)]
pub struct RestoreReport {
    pub mode: RestoreMode,
    /// True for a preview: everything was checked and counted, then undone.
    pub dry_run: bool,
    pub backup: BackupMetadata,
    pub kinds: Vec<RestoreCounts>,
}

impl RestoreReport {
    /// The counts for one kind, by its key (`"accounts"`, `"transactions"`…).
    pub fn counts(&self, kind: &str) -> &RestoreCounts {
        self.kinds
            .iter()
            .find(|k| k.kind == kind)
            .unwrap_or_else(|| panic!("no such record kind: {kind}"))
    }

    pub fn total_added(&self) -> usize {
        self.kinds.iter().map(|k| k.added + k.replaced).sum()
    }
}

// ---------------------------------------------------------------------------
// Typed records
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Kind {
    Categories,
    Accounts,
    Transactions,
    Budgets,
    Recurring,
    Goals,
    GoalContributions,
    CategoryRules,
    CancelledSubscriptions,
}

impl Kind {
    fn key(self) -> &'static str {
        match self {
            Kind::Categories => "categories",
            Kind::Accounts => "accounts",
            Kind::Transactions => "transactions",
            Kind::Budgets => "budgets",
            Kind::Recurring => "recurring",
            Kind::Goals => "goals",
            Kind::GoalContributions => "goal_contributions",
            Kind::CategoryRules => "category_rules",
            Kind::CancelledSubscriptions => "cancelled_subscriptions",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Kind::Categories => "Categories",
            Kind::Accounts => "Accounts",
            Kind::Transactions => "Transactions",
            Kind::Budgets => "Budgets",
            Kind::Recurring => "Recurring transactions",
            Kind::Goals => "Savings goals",
            Kind::GoalContributions => "Goal contributions",
            Kind::CategoryRules => "Category rules",
            Kind::CancelledSubscriptions => "Cancelled subscriptions",
        }
    }

    fn singular(self) -> &'static str {
        match self {
            Kind::Categories => "category",
            Kind::Accounts => "account",
            Kind::Transactions => "transaction",
            Kind::Budgets => "budget",
            Kind::Recurring => "recurring transaction",
            Kind::Goals => "savings goal",
            Kind::GoalContributions => "goal contribution",
            Kind::CategoryRules => "category rule",
            Kind::CancelledSubscriptions => "cancelled subscription",
        }
    }
}

/// Every record of a backup, typed, de-duplicated and in insertion order.
struct Records {
    categories: Vec<Category>,
    accounts: Vec<Account>,
    transactions: Vec<Transaction>,
    budgets: Vec<Budget>,
    recurring: Vec<RecurringTransaction>,
    goals: Vec<SavingsGoal>,
    goal_contributions: Vec<GoalContribution>,
    category_rules: Vec<BackupCategoryRule>,
    cancelled_subscriptions: Vec<CancelledSubscription>,
}

fn describe_category(c: &Category) -> String {
    format!("category \"{}\"", c.name)
}
fn describe_account(a: &Account) -> String {
    format!("account \"{}\"", a.name)
}
fn describe_transaction(t: &Transaction) -> String {
    format!(
        "transaction \"{}\" of {} on {}",
        t.description, t.amount, t.date
    )
}
fn describe_budget(b: &Budget) -> String {
    format!("budget \"{}\"", b.name)
}
fn describe_recurring(r: &RecurringTransaction) -> String {
    format!("recurring transaction \"{}\"", r.description)
}
fn describe_goal(g: &SavingsGoal) -> String {
    format!("savings goal \"{}\"", g.name)
}
fn describe_contribution(c: &GoalContribution) -> String {
    format!("goal contribution of {} on {}", c.amount, c.date)
}
fn describe_rule(r: &BackupCategoryRule) -> String {
    format!("category rule \"{}\"", r.rule.pattern)
}
fn describe_cancelled(c: &CancelledSubscription) -> String {
    format!("cancelled subscription \"{}\"", c.description)
}

/// Read one account, deciding the legacy opening-balance question on the raw
/// JSON.
///
/// Backups written before migration 008 have no `starting_balance`; their
/// `balance` was the stored opening balance, the very column that migration
/// renamed. So an *absent* key means "use `balance`". An explicit
/// `starting_balance` — zero included — is the real opening balance, and
/// `balance` beside it is only the derived figure at export time. Treating an
/// explicit zero as missing would fold every transaction into the opening
/// balance and then count them all again.
pub fn parse_account(raw: &Value) -> Result<Account, serde_json::Error> {
    let mut raw = raw.clone();
    let legacy = matches!(raw.get("starting_balance"), None | Some(Value::Null));
    if legacy {
        if let Some(obj) = raw.as_object_mut() {
            obj.remove("starting_balance");
        }
    }
    let mut account: Account = serde_json::from_value(raw)?;
    if legacy {
        account.starting_balance = account.balance;
    }
    Ok(account)
}

fn unreadable(kind: Kind, index: usize, raw: &Value, e: serde_json::Error) -> BackupError {
    let name = ["name", "description", "pattern"]
        .iter()
        .find_map(|k| raw.get(*k).and_then(|v| v.as_str()))
        .map(|n| format!(" (\"{n}\")"))
        .unwrap_or_default();
    BackupError::InvalidBackup(format!(
        "The backup's {} number {}{name} could not be read ({e}). The file may be damaged; nothing was restored.",
        kind.singular(),
        index + 1
    ))
}

fn parse_list<T: DeserializeOwned>(kind: Kind, raw: &[Value]) -> Result<Vec<T>, BackupError> {
    raw.iter()
        .enumerate()
        .map(|(i, v)| serde_json::from_value(v.clone()).map_err(|e| unreadable(kind, i, v, e)))
        .collect()
}

/// The fields that make two copies of a record "the same".
///
/// Timestamps, the row version and an account's derived balance move on their
/// own without anyone changing the record, so they are left out.
fn content<T: Serialize>(record: &T) -> Result<Value, BackupError> {
    let mut value = serde_json::to_value(record)?;
    if let Some(obj) = value.as_object_mut() {
        for key in ["row_version", "balance", "created_at", "updated_at"] {
            obj.remove(key);
        }
    }
    Ok(value)
}

/// Drop exact repeats of an id; refuse two different records sharing one.
fn dedupe<T: Serialize>(
    items: Vec<T>,
    id: impl Fn(&T) -> &str,
    describe: impl Fn(&T) -> String,
) -> Result<Vec<T>, BackupError> {
    let mut seen: HashMap<String, Value> = HashMap::new();
    let mut kept = Vec::with_capacity(items.len());
    for item in items {
        let c = content(&item)?;
        match seen.get(id(&item)) {
            None => {
                seen.insert(id(&item).to_string(), c);
                kept.push(item);
            }
            Some(previous) if *previous == c => {}
            Some(_) => {
                return Err(BackupError::InvalidBackup(format!(
                    "The backup holds two different versions of the {} (id {}). The file may be damaged; nothing was restored.",
                    describe(&item),
                    id(&item)
                )))
            }
        }
    }
    Ok(kept)
}

/// Order records so each comes after the one it names as its parent.
///
/// Only parents within the same list constrain the order; a parent already in
/// the budget needs nothing. Returns the id of a record caught in a loop of
/// parents, which can never be inserted.
fn parents_first<T>(
    items: Vec<T>,
    id: impl Fn(&T) -> &str,
    parent: impl Fn(&T) -> Option<&str>,
) -> Result<Vec<T>, String> {
    let index: HashMap<&str, usize> = items.iter().enumerate().map(|(i, t)| (id(t), i)).collect();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); items.len()];
    let mut queue = VecDeque::new();
    for (i, item) in items.iter().enumerate() {
        match parent(item).and_then(|p| index.get(p)) {
            Some(&p) if p != i => children[p].push(i),
            Some(_) => {} // its own parent: never placed, reported below
            None => queue.push_back(i),
        }
    }
    let mut order = Vec::with_capacity(items.len());
    while let Some(i) = queue.pop_front() {
        order.push(i);
        queue.extend(children[i].iter().copied());
    }
    if order.len() < items.len() {
        let placed: HashSet<usize> = order.iter().copied().collect();
        let stuck = (0..items.len()).find(|i| !placed.contains(i)).unwrap_or(0);
        return Err(id(&items[stuck]).to_string());
    }
    let mut slots: Vec<Option<T>> = items.into_iter().map(Some).collect();
    Ok(order.into_iter().filter_map(|i| slots[i].take()).collect())
}

fn order_categories(items: Vec<Category>) -> Result<Vec<Category>, BackupError> {
    parents_first(items, |c| &c.id, |c| c.parent_id.as_deref()).map_err(|id| {
        BackupError::InvalidBackup(format!(
            "The backup's categories name each other as parents in a loop (one is id {id}). The file may be damaged; nothing was restored."
        ))
    })
}

/// Split parents go before their children. Both halves of a transfer carry no
/// foreign key to each other, and since the whole restore is one transaction
/// they land together or not at all.
fn order_transactions(items: Vec<Transaction>) -> Result<Vec<Transaction>, BackupError> {
    parents_first(items, |t| &t.id, |t| t.parent_transaction_id.as_deref()).map_err(|id| {
        BackupError::InvalidBackup(format!(
            "The backup's split transactions name each other as parents in a loop (one is id {id}). The file may be damaged; nothing was restored."
        ))
    })
}

impl Records {
    fn from_backup(data: &BackupData) -> Result<Self, BackupError> {
        let accounts = data
            .accounts
            .iter()
            .enumerate()
            .map(|(i, v)| parse_account(v).map_err(|e| unreadable(Kind::Accounts, i, v, e)))
            .collect::<Result<Vec<_>, _>>()?;

        let categories = dedupe(
            parse_list(Kind::Categories, &data.categories)?,
            |c: &Category| &c.id,
            describe_category,
        )?;
        let transactions = dedupe(
            parse_list(Kind::Transactions, &data.transactions)?,
            |t: &Transaction| &t.id,
            describe_transaction,
        )?;

        Ok(Records {
            categories: order_categories(categories)?,
            accounts: dedupe(accounts, |a| &a.id, describe_account)?,
            transactions: order_transactions(transactions)?,
            budgets: dedupe(
                parse_list(Kind::Budgets, &data.budgets)?,
                |b: &Budget| &b.id,
                describe_budget,
            )?,
            recurring: dedupe(
                parse_list(Kind::Recurring, &data.recurring)?,
                |r: &RecurringTransaction| &r.id,
                describe_recurring,
            )?,
            goals: dedupe(
                parse_list(Kind::Goals, &data.goals)?,
                |g: &SavingsGoal| &g.id,
                describe_goal,
            )?,
            goal_contributions: dedupe(
                parse_list(Kind::GoalContributions, &data.goal_contributions)?,
                |c: &GoalContribution| &c.id,
                describe_contribution,
            )?,
            category_rules: dedupe(
                parse_list(Kind::CategoryRules, &data.category_rules)?,
                |r: &BackupCategoryRule| &r.rule.id,
                describe_rule,
            )?,
            cancelled_subscriptions: dedupe(
                parse_list(Kind::CancelledSubscriptions, &data.cancelled_subscriptions)?,
                |c: &CancelledSubscription| &c.id,
                describe_cancelled,
            )?,
        })
    }
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

fn values<T: Serialize>(items: &[T]) -> Result<Vec<Value>, BackupError> {
    items
        .iter()
        .map(|i| serde_json::to_value(i).map_err(BackupError::from))
        .collect()
}

/// Read the whole budget as one consistent snapshot.
///
/// Every read happens under a single hold on the connection and inside one
/// read transaction, so a write cannot land between reading the accounts and
/// reading the transactions that point at them.
pub fn create_backup(db: &Database) -> Result<BackupData, BackupError> {
    let records = db.with_connection(|conn| {
        let tx = conn.unchecked_transaction()?;
        let records = Records {
            categories: repository::get_all_categories_including_inactive(&tx)?,
            accounts: repository::get_all_accounts_including_inactive(&tx)?,
            transactions: repository::get_all_transactions_including_children(&tx)?,
            budgets: repository::get_all_budgets_including_inactive(&tx)?,
            recurring: repository::get_all_recurring_including_inactive(&tx)?,
            goals: repository::get_all_goals_any_status(&tx)?,
            goal_contributions: repository::get_all_goal_contributions(&tx)?,
            category_rules: repository::get_all_category_rules_with_origin(&tx)?
                .into_iter()
                .map(|(rule, is_user_created)| BackupCategoryRule {
                    rule,
                    is_user_created,
                })
                .collect(),
            cancelled_subscriptions: repository::get_cancelled_subscriptions(&tx)?,
        };
        // Nothing was written; this only ends the read.
        tx.commit()?;
        Ok(records)
    })?;

    // Written parents first, so the file reads naturally too; restore does not
    // rely on it.
    let categories = order_categories(records.categories)?;
    let transactions = order_transactions(records.transactions)?;

    let metadata = BackupMetadata {
        version: BACKUP_VERSION.to_string(),
        created_at: Utc::now().to_rfc3339(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        account_count: records.accounts.len(),
        transaction_count: transactions.len(),
        category_count: categories.len(),
        budget_count: records.budgets.len(),
        recurring_count: records.recurring.len(),
        goal_count: records.goals.len(),
        goal_contribution_count: records.goal_contributions.len(),
        category_rule_count: records.category_rules.len(),
        cancelled_subscription_count: records.cancelled_subscriptions.len(),
        excluded: EXCLUDED_FROM_BACKUPS
            .iter()
            .map(|s| s.to_string())
            .collect(),
    };

    Ok(BackupData {
        metadata,
        accounts: values(&records.accounts)?,
        transactions: values(&transactions)?,
        categories: values(&categories)?,
        budgets: values(&records.budgets)?,
        recurring: values(&records.recurring)?,
        goals: values(&records.goals)?,
        goal_contributions: values(&records.goal_contributions)?,
        category_rules: values(&records.category_rules)?,
        cancelled_subscriptions: values(&records.cancelled_subscriptions)?,
    })
}

/// Write beside the target and then rename, so a failed export never leaves
/// a half-written file where an older, good backup used to be.
fn write_replacing(path: &Path, bytes: &[u8]) -> Result<(), BackupError> {
    let mut partial = path.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    fs::write(&partial, bytes)?;
    if let Err(e) = fs::rename(&partial, path) {
        let _ = fs::remove_file(&partial);
        return Err(e.into());
    }
    Ok(())
}

/// Export an unprotected backup, readable by anyone who has the file.
pub fn export_backup_to_file(db: &Database, path: &Path) -> Result<BackupMetadata, BackupError> {
    export_backup_to_file_with_password(db, path, None)
}

/// Export a backup, encrypted under `password` when one is given.
pub fn export_backup_to_file_with_password(
    db: &Database,
    path: &Path,
    password: Option<&str>,
) -> Result<BackupMetadata, BackupError> {
    // Checked before reading anything, so a too-short password costs nothing.
    if let Some(password) = password {
        backup_envelope::check_password(password)?;
    }
    let backup = create_backup(db)?;
    let json = serde_json::to_vec_pretty(&backup)?;
    let bytes = match password {
        None => json,
        Some(password) => serde_json::to_vec_pretty(&backup_envelope::seal(
            &json,
            password,
            &backup.metadata.created_at,
        )?)?,
    };
    write_replacing(path, &bytes)?;
    Ok(backup.metadata)
}

// ---------------------------------------------------------------------------
// Reading files
// ---------------------------------------------------------------------------

fn read_json(path: &Path) -> Result<Value, BackupError> {
    let content = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&content)?)
}

fn read_envelope(value: Value) -> Result<Envelope, BackupError> {
    serde_json::from_value(value).map_err(|e| EnvelopeError::Damaged(e.to_string()).into())
}

/// Read a backup file, decrypting it if it is protected.
pub fn read_backup_file(path: &Path, password: Option<&str>) -> Result<BackupData, BackupError> {
    let value = read_json(path)?;
    if backup_envelope::is_envelope(&value) {
        let envelope = read_envelope(value)?;
        let password = password.ok_or(EnvelopeError::PasswordRequired)?;
        let plain = backup_envelope::open(&envelope, password)?;
        return Ok(serde_json::from_slice(&plain)?);
    }
    Ok(serde_json::from_value(value)?)
}

/// Say whether a file is protected, and what it holds if it is not.
pub fn inspect_backup_file(path: &Path) -> Result<BackupFileInfo, BackupError> {
    let value = read_json(path)?;
    if backup_envelope::is_envelope(&value) {
        let envelope = read_envelope(value)?;
        return Ok(BackupFileInfo {
            encrypted: true,
            created_at: Some(envelope.created_at),
            metadata: None,
        });
    }
    let backup: BackupData = serde_json::from_value(value)?;
    Ok(BackupFileInfo {
        encrypted: false,
        created_at: Some(backup.metadata.created_at.clone()),
        metadata: Some(backup.metadata),
    })
}

/// The metadata of an unprotected backup. A protected one asks for its
/// password instead; use [`inspect_backup_file`] to tell them apart first.
pub fn get_backup_info(path: &Path) -> Result<BackupMetadata, BackupError> {
    match inspect_backup_file(path)?.metadata {
        Some(metadata) => Ok(metadata),
        None => Err(EnvelopeError::PasswordRequired.into()),
    }
}

// ---------------------------------------------------------------------------
// Restore
// ---------------------------------------------------------------------------

/// The budget as it stands, keyed by id, in the form records are compared.
struct Existing {
    categories: HashMap<String, Value>,
    system_categories: HashSet<String>,
    accounts: HashMap<String, Value>,
    transactions: HashMap<String, Value>,
    budgets: HashMap<String, Value>,
    recurring: HashMap<String, Value>,
    goals: HashMap<String, Value>,
    goal_contributions: HashMap<String, Value>,
    category_rules: HashMap<String, Value>,
    cancelled_subscriptions: HashMap<String, Value>,
}

fn by_id<T: Serialize>(
    items: Vec<T>,
    id: impl Fn(&T) -> &str,
) -> Result<HashMap<String, Value>, BackupError> {
    items
        .iter()
        .map(|t| Ok((id(t).to_string(), content(t)?)))
        .collect()
}

impl Existing {
    fn load(conn: &rusqlite::Connection) -> Result<Self, BackupError> {
        let categories = repository::get_all_categories_including_inactive(conn)?;
        let system_categories = categories
            .iter()
            .filter(|c| c.is_system)
            .map(|c| c.id.clone())
            .collect();
        let rules = repository::get_all_category_rules_with_origin(conn)?
            .into_iter()
            .map(|(rule, is_user_created)| BackupCategoryRule {
                rule,
                is_user_created,
            })
            .collect();
        Ok(Existing {
            categories: by_id(categories, |c| &c.id)?,
            system_categories,
            accounts: by_id(
                repository::get_all_accounts_including_inactive(conn)?,
                |a| &a.id,
            )?,
            transactions: by_id(
                repository::get_all_transactions_including_children(conn)?,
                |t| &t.id,
            )?,
            budgets: by_id(repository::get_all_budgets_including_inactive(conn)?, |b| {
                &b.id
            })?,
            recurring: by_id(
                repository::get_all_recurring_including_inactive(conn)?,
                |r| &r.id,
            )?,
            goals: by_id(repository::get_all_goals_any_status(conn)?, |g| &g.id)?,
            goal_contributions: by_id(repository::get_all_goal_contributions(conn)?, |c| &c.id)?,
            category_rules: by_id(rules, |r: &BackupCategoryRule| &r.rule.id)?,
            cancelled_subscriptions: by_id(repository::get_cancelled_subscriptions(conn)?, |c| {
                &c.id
            })?,
        })
    }

    /// Empty means nothing a person made: the built-in categories the app
    /// seeds on first start do not count.
    fn mode(&self) -> RestoreMode {
        let only_seeded = self
            .categories
            .keys()
            .all(|id| self.system_categories.contains(id));
        let nothing_else = self.accounts.is_empty()
            && self.transactions.is_empty()
            && self.budgets.is_empty()
            && self.recurring.is_empty()
            && self.goals.is_empty()
            && self.goal_contributions.is_empty()
            && self.category_rules.is_empty()
            && self.cancelled_subscriptions.is_empty();
        if only_seeded && nothing_else {
            RestoreMode::Empty
        } else {
            RestoreMode::Merge
        }
    }
}

fn known<'a, T>(
    existing: &'a HashMap<String, Value>,
    backup: &'a [T],
    id: impl Fn(&'a T) -> &'a str,
) -> HashSet<&'a str> {
    existing
        .keys()
        .map(String::as_str)
        .chain(backup.iter().map(id))
        .collect()
}

fn broken(record: String, what: &str, id: &str) -> BackupError {
    BackupError::Refused(format!(
        "The backup's {record} refers to {what} that is in neither the backup nor this budget (id {id}). Nothing was restored and your budget is unchanged. The backup may be incomplete or damaged; try another backup file."
    ))
}

/// Check every reference before anything is written.
///
/// The database would catch most of these on insert too, but only as a bare
/// constraint failure; checking first lets the refusal name the record.
fn validate(records: &Records, existing: &Existing) -> Result<(), BackupError> {
    let categories = known(&existing.categories, &records.categories, |c| c.id.as_str());
    let accounts = known(&existing.accounts, &records.accounts, |a| a.id.as_str());
    let transactions = known(&existing.transactions, &records.transactions, |t| {
        t.id.as_str()
    });
    let goals = known(&existing.goals, &records.goals, |g| g.id.as_str());

    let check =
        |set: &HashSet<&str>, reference: Option<&str>, record: &dyn Fn() -> String, what| {
            match reference {
                Some(id) if !set.contains(id) => Err(broken(record(), what, id)),
                _ => Ok(()),
            }
        };

    for c in &records.categories {
        check(
            &categories,
            c.parent_id.as_deref(),
            &|| describe_category(c),
            "a parent category",
        )?;
    }
    for t in &records.transactions {
        let d = || describe_transaction(t);
        check(&accounts, Some(&t.account_id), &d, "an account")?;
        check(
            &accounts,
            t.transfer_account_id.as_deref(),
            &d,
            "a transfer account",
        )?;
        check(&categories, t.category_id.as_deref(), &d, "a category")?;
        check(
            &transactions,
            t.parent_transaction_id.as_deref(),
            &d,
            "a split parent transaction",
        )?;
    }
    for b in &records.budgets {
        check(
            &categories,
            Some(&b.category_id),
            &|| describe_budget(b),
            "a category",
        )?;
    }
    for r in &records.recurring {
        let d = || describe_recurring(r);
        check(&accounts, Some(&r.account_id), &d, "an account")?;
        check(&categories, r.category_id.as_deref(), &d, "a category")?;
    }
    for g in &records.goals {
        check(
            &accounts,
            g.account_id.as_deref(),
            &|| describe_goal(g),
            "an account",
        )?;
    }
    for c in &records.goal_contributions {
        check(
            &goals,
            Some(&c.goal_id),
            &|| describe_contribution(c),
            "a savings goal",
        )?;
    }
    for r in &records.category_rules {
        check(
            &categories,
            Some(&r.rule.category_id),
            &|| describe_rule(r),
            "a category",
        )?;
    }
    Ok(())
}

/// Place one kind of record, counting what happened to each.
///
/// `replace` is asked only about a record whose id is already present with
/// different content, and says whether it overwrote it.
fn place<T: Serialize>(
    kind: Kind,
    items: &[T],
    existing: &HashMap<String, Value>,
    id: impl Fn(&T) -> &str,
    describe: impl Fn(&T) -> String,
    mut insert: impl FnMut(&T) -> Result<(), DatabaseError>,
    mut replace: impl FnMut(&T) -> Result<bool, DatabaseError>,
) -> Result<RestoreCounts, BackupError> {
    let mut counts = RestoreCounts {
        kind: kind.key(),
        label: kind.label(),
        singular: kind.singular(),
        in_backup: items.len(),
        added: 0,
        already_present: 0,
        kept_existing: 0,
        replaced: 0,
    };
    let failed = |item: &T, e: DatabaseError| {
        BackupError::Refused(format!(
            "The backup's {} could not be restored ({e}). Nothing was restored and your budget is unchanged.",
            describe(item)
        ))
    };
    for item in items {
        match existing.get(id(item)) {
            None => {
                insert(item).map_err(|e| failed(item, e))?;
                counts.added += 1;
            }
            Some(found) if *found == content(item)? => counts.already_present += 1,
            Some(_) => {
                if replace(item).map_err(|e| failed(item, e))? {
                    counts.replaced += 1;
                } else {
                    counts.kept_existing += 1;
                }
            }
        }
    }
    Ok(counts)
}

fn keep(_: &impl Sized) -> Result<bool, DatabaseError> {
    Ok(false)
}

fn restore_into(
    conn: &rusqlite::Connection,
    records: &Records,
    metadata: &BackupMetadata,
    dry_run: bool,
) -> Result<RestoreReport, BackupError> {
    // Dropping this without committing — on any early return below — rolls
    // every write back, so a refused restore leaves the budget untouched.
    let tx = conn.unchecked_transaction()?;
    let existing = Existing::load(&tx)?;
    let mode = existing.mode();
    validate(records, &existing)?;

    let mut kinds = Vec::new();
    kinds.push(place(
        Kind::Categories,
        &records.categories,
        &existing.categories,
        |c| &c.id,
        describe_category,
        |c| repository::create_category(&tx, c),
        |c| {
            if mode == RestoreMode::Empty && existing.system_categories.contains(&c.id) {
                repository::overwrite_category(&tx, c)?;
                Ok(true)
            } else {
                Ok(false)
            }
        },
    )?);
    kinds.push(place(
        Kind::Accounts,
        &records.accounts,
        &existing.accounts,
        |a| &a.id,
        describe_account,
        |a| repository::create_account(&tx, a),
        keep,
    )?);
    kinds.push(place(
        Kind::Transactions,
        &records.transactions,
        &existing.transactions,
        |t| &t.id,
        describe_transaction,
        |t| repository::create_transaction(&tx, t),
        keep,
    )?);
    kinds.push(place(
        Kind::Budgets,
        &records.budgets,
        &existing.budgets,
        |b| &b.id,
        describe_budget,
        |b| repository::create_budget(&tx, b),
        keep,
    )?);
    kinds.push(place(
        Kind::Recurring,
        &records.recurring,
        &existing.recurring,
        |r| &r.id,
        describe_recurring,
        |r| repository::create_recurring(&tx, r),
        keep,
    )?);
    kinds.push(place(
        Kind::Goals,
        &records.goals,
        &existing.goals,
        |g| &g.id,
        describe_goal,
        |g| repository::create_goal(&tx, g),
        keep,
    )?);
    kinds.push(place(
        Kind::GoalContributions,
        &records.goal_contributions,
        &existing.goal_contributions,
        |c| &c.id,
        describe_contribution,
        |c| repository::create_goal_contribution(&tx, c),
        keep,
    )?);
    kinds.push(place(
        Kind::CategoryRules,
        &records.category_rules,
        &existing.category_rules,
        |r| &r.rule.id,
        describe_rule,
        |r| repository::create_category_rule_with_origin(&tx, &r.rule, r.is_user_created),
        keep,
    )?);
    kinds.push(place(
        Kind::CancelledSubscriptions,
        &records.cancelled_subscriptions,
        &existing.cancelled_subscriptions,
        |c| &c.id,
        describe_cancelled,
        |c| repository::create_cancelled_subscription(&tx, c),
        keep,
    )?);

    if dry_run {
        tx.rollback()?;
    } else {
        tx.commit()?;
    }

    Ok(RestoreReport {
        mode,
        dry_run,
        backup: metadata.clone(),
        kinds,
    })
}

fn check_version(version: &str) -> Result<(), BackupError> {
    if READABLE_VERSIONS.contains(&version) {
        Ok(())
    } else {
        Err(BackupError::VersionMismatch {
            expected: READABLE_VERSIONS.join(" or "),
            got: version.to_string(),
        })
    }
}

/// Restore a parsed backup. With `dry_run`, everything is checked, written and
/// counted inside the transaction and then rolled back, so a preview reports
/// exactly what the real restore would do, refusals included.
pub fn restore_backup(
    db: &Database,
    data: &BackupData,
    dry_run: bool,
) -> Result<RestoreReport, BackupError> {
    check_version(&data.metadata.version)?;
    let records = Records::from_backup(data)?;
    db.with_connection(|conn| Ok(restore_into(conn, &records, &data.metadata, dry_run)))?
}

/// Restore an unprotected backup file.
pub fn import_backup_from_file(db: &Database, path: &Path) -> Result<RestoreReport, BackupError> {
    import_backup_from_file_with_password(db, path, None)
}

/// Restore a backup file, using `password` if it is protected.
pub fn import_backup_from_file_with_password(
    db: &Database,
    path: &Path,
    password: Option<&str>,
) -> Result<RestoreReport, BackupError> {
    let data = read_backup_file(path, password)?;
    restore_backup(db, &data, false)
}

/// Say what restoring a backup file would do, without changing anything.
pub fn preview_import_from_file(
    db: &Database,
    path: &Path,
    password: Option<&str>,
) -> Result<RestoreReport, BackupError> {
    let data = read_backup_file(path, password)?;
    restore_backup(db, &data, true)
}

pub fn get_default_backup_path() -> PathBuf {
    let timestamp = Utc::now().format("%Y%m%d_%H%M%S");
    let filename = format!("indibudget_backup_{}.json", timestamp);

    directories::UserDirs::new()
        .and_then(|dirs| dirs.document_dir().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
        .join(filename)
}
