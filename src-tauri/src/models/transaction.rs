use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransactionType {
    Income,
    Expense,
    Transfer,
}

impl TransactionType {
    pub fn as_str(&self) -> &'static str {
        match self {
            TransactionType::Income => "income",
            TransactionType::Expense => "expense",
            TransactionType::Transfer => "transfer",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "income" => TransactionType::Income,
            "expense" => TransactionType::Expense,
            "transfer" => TransactionType::Transfer,
            _ => TransactionType::Expense,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransactionStatus {
    Pending,
    Cleared,
    Reconciled,
    Void,
}

impl TransactionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            TransactionStatus::Pending => "pending",
            TransactionStatus::Cleared => "cleared",
            TransactionStatus::Reconciled => "reconciled",
            TransactionStatus::Void => "void",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "pending" => TransactionStatus::Pending,
            "cleared" => TransactionStatus::Cleared,
            "reconciled" => TransactionStatus::Reconciled,
            "void" => TransactionStatus::Void,
            _ => TransactionStatus::Pending,
        }
    }
}

/// Which way a transfer moves money for the account its row belongs to.
///
/// Stored with the row (migration 013) rather than read from the description.
/// The description is the person's to edit, and an edited one used to make a
/// transfer stop moving any money at all.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    /// Money leaves this account.
    Out,
    /// Money arrives in this account.
    In,
}

impl TransferDirection {
    pub fn as_str(&self) -> &'static str {
        match self {
            TransferDirection::Out => "out",
            TransferDirection::In => "in",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "out" => Some(TransferDirection::Out),
            "in" => Some(TransferDirection::In),
            _ => None,
        }
    }

    /// The direction a row written before migration 013 implied by its
    /// description, which the app itself wrote as "Transfer to …" or
    /// "Transfer from …". Only for rows that carry no stored direction:
    /// restoring an old backup, and the migration's own backfill.
    pub fn from_legacy_description(description: &str) -> Option<Self> {
        if description.starts_with("Transfer from") {
            Some(TransferDirection::In)
        } else if description.starts_with("Transfer to") {
            Some(TransferDirection::Out)
        } else {
            None
        }
    }
}

// ------------------------------------------------------------------------
// The posted-amount rule.
//
// Every figure in the app — balances, budgets, every report, the calendar and
// the Transactions summary — answers one question about each row: does it
// count, and which way? It is answered here and nowhere else, so that a
// balance and a report built from the same rows can never disagree.
//
// A row counts ("is posted") when it is not a split parent and is not void.
// A split parent's money is carried by its parts, so counting both would count
// it twice; a void row is kept for the record but moved no money. Of the rows
// that count, income adds and expenses subtract; a transfer moves a balance in
// its stored direction but is neither income nor expense, since the money
// stayed in the household.
// ------------------------------------------------------------------------

/// The posted rule as a SQL condition on the `transactions` table, for
/// queries that filter in the database. Must say exactly what
/// [`counts_as_posted`] says.
pub const POSTED_SQL: &str = "(is_split = 0 AND status <> 'void')";

/// The posted rule over a row's raw fields.
pub fn counts_as_posted(is_split: bool, status: &str) -> bool {
    !is_split && status != TransactionStatus::Void.as_str()
}

/// How a posted row moves an account balance, from its raw fields. Zero for a
/// row that does not count, and for a transfer with no known direction.
pub fn posted_balance_effect(
    transaction_type: &str,
    is_split: bool,
    status: &str,
    direction: Option<TransferDirection>,
    amount: Decimal,
) -> Decimal {
    if !counts_as_posted(is_split, status) {
        return Decimal::ZERO;
    }
    match transaction_type {
        "income" => amount,
        "expense" => -amount,
        "transfer" => match direction {
            Some(TransferDirection::In) => amount,
            Some(TransferDirection::Out) => -amount,
            None => Decimal::ZERO,
        },
        _ => Decimal::ZERO,
    }
}

/// What a row contributes to income and expense figures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Income(Decimal),
    Expense(Decimal),
    /// A transfer, or a row that does not count.
    Neither,
}

impl Transaction {
    /// Whether this row counts towards any total. See the posted rule above.
    pub fn is_posted(&self) -> bool {
        counts_as_posted(self.is_split, self.status.as_str())
    }

    /// How this row moves its own account's balance.
    pub fn balance_effect(&self) -> Decimal {
        posted_balance_effect(
            self.transaction_type.as_str(),
            self.is_split,
            self.status.as_str(),
            self.transfer_direction,
            self.amount,
        )
    }

    /// What this row adds to income or to expenses.
    pub fn flow(&self) -> Flow {
        if !self.is_posted() {
            return Flow::Neither;
        }
        match self.transaction_type {
            TransactionType::Income => Flow::Income(self.amount),
            TransactionType::Expense => Flow::Expense(self.amount),
            TransactionType::Transfer => Flow::Neither,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transaction {
    pub id: String,
    pub account_id: String,
    pub transaction_type: TransactionType,
    pub amount: Decimal,
    pub date: NaiveDate,
    pub description: String,
    pub category_id: Option<String>,
    pub payee: Option<String>,
    pub notes: Option<String>,
    pub status: TransactionStatus,
    pub is_split: bool,
    pub parent_transaction_id: Option<String>,
    pub recurring_id: Option<String>,
    pub transfer_account_id: Option<String>,
    /// Links the two sides of a transfer together. Both transactions share
    /// the same transfer_pair_id so deleting/editing one can update the other.
    pub transfer_pair_id: Option<String>,
    pub imported_id: Option<String>,
    /// The bank's own ID for this transaction, set by bank sync and unique
    /// within the account. Defaulted so backups written before it existed
    /// still restore.
    #[serde(default)]
    pub provider_transaction_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Which version of the row this is, read from the database and moved on
    /// only by its AFTER UPDATE trigger — never written by the app. A screen
    /// sends it back with a save so a change made by someone else in the
    /// meantime is refused rather than silently overwritten.
    #[serde(default = "super::first_row_version")]
    pub row_version: i64,
    /// Set on each side of a transfer: whether money leaves or arrives in
    /// this row's account. Defaulted so backups written before it existed
    /// still load; such a row is given its direction when it is written.
    #[serde(default)]
    pub transfer_direction: Option<TransferDirection>,
}

impl Transaction {
    pub fn new(
        account_id: String,
        transaction_type: TransactionType,
        amount: Decimal,
        date: NaiveDate,
        description: String,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4().to_string(),
            account_id,
            transaction_type,
            amount,
            date,
            description,
            category_id: None,
            payee: None,
            notes: None,
            status: TransactionStatus::Cleared,
            is_split: false,
            parent_transaction_id: None,
            recurring_id: None,
            transfer_account_id: None,
            transfer_pair_id: None,
            imported_id: None,
            provider_transaction_id: None,
            created_at: now,
            updated_at: now,
            row_version: super::first_row_version(),
            transfer_direction: None,
        }
    }
}

impl Transaction {
    /// Shared by the local Tauri command and the boundary handler.
    pub fn from_request(request: CreateTransactionRequest) -> Self {
        let mut tx = Transaction::new(
            request.account_id,
            request.transaction_type,
            request.amount,
            request.date,
            request.description,
        );
        tx.category_id = request.category_id;
        tx.payee = request.payee;
        tx.notes = request.notes;
        tx.status = request.status.unwrap_or(TransactionStatus::Cleared);
        tx.transfer_account_id = request.transfer_account_id;
        tx.parent_transaction_id = request.parent_transaction_id;
        tx.transfer_direction = request.transfer_direction;
        tx
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTransactionRequest {
    pub account_id: String,
    pub transaction_type: TransactionType,
    pub amount: Decimal,
    pub date: NaiveDate,
    pub description: String,
    pub category_id: Option<String>,
    pub payee: Option<String>,
    pub notes: Option<String>,
    pub status: Option<TransactionStatus>,
    pub transfer_account_id: Option<String>,
    pub parent_transaction_id: Option<String>,
    /// For a single transfer row entered by hand. Paired transfers made with
    /// `create_transfer` are given theirs there.
    #[serde(default)]
    pub transfer_direction: Option<TransferDirection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateTransactionRequest {
    pub id: String,
    pub account_id: Option<String>,
    pub transaction_type: Option<TransactionType>,
    pub amount: Option<Decimal>,
    pub date: Option<NaiveDate>,
    pub description: Option<String>,
    pub category_id: Option<String>,
    pub payee: Option<String>,
    pub notes: Option<String>,
    pub status: Option<TransactionStatus>,
    pub is_split: Option<bool>,
}

impl UpdateTransactionRequest {
    /// Shared by the local Tauri command and the boundary handler.
    pub fn apply_to(self, tx: &mut Transaction) {
        if let Some(account_id) = self.account_id {
            tx.account_id = account_id;
        }
        if let Some(transaction_type) = self.transaction_type {
            tx.transaction_type = transaction_type;
        }
        if let Some(amount) = self.amount {
            tx.amount = amount;
        }
        if let Some(date) = self.date {
            tx.date = date;
        }
        if let Some(description) = self.description {
            tx.description = description;
        }
        if let Some(category_id) = self.category_id {
            tx.category_id = Some(category_id);
        }
        if let Some(payee) = self.payee {
            tx.payee = Some(payee);
        }
        if let Some(notes) = self.notes {
            tx.notes = Some(notes);
        }
        if let Some(status) = self.status {
            tx.status = status;
        }
        // `is_split` is deliberately not applied. A parent marked unsplit
        // while its parts remain would count its money twice; splitting and
        // unsplitting go through `split_transaction` and `remove_split`, which
        // change the flag and the parts together. The field stays so that an
        // older client sending it is not refused.
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitTransaction {
    pub amount: Decimal,
    pub category_id: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TransactionFilter {
    pub account_ids: Option<Vec<String>>,
    pub category_ids: Option<Vec<String>>,
    pub transaction_types: Option<Vec<TransactionType>>,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub min_amount: Option<Decimal>,
    pub max_amount: Option<Decimal>,
    pub search_text: Option<String>,
    pub status: Option<Vec<TransactionStatus>>,
    /// Only rows with no category. Defaulted so older callers are unchanged.
    #[serde(default)]
    pub uncategorized: Option<bool>,
    /// Let `search_text` match the notes too, as the Transactions search box
    /// does. Off by default, matching description and payee only — which is
    /// also what batch categorising matches, so its preview stays honest.
    #[serde(default)]
    pub search_notes: Option<bool>,
}

/// The most rows one page may hold.
///
/// Everything sent to another computer travels in one frame of at most
/// 8 MiB. A page this size stays far under that even with long descriptions
/// and notes, whatever the size of the budget behind it.
pub const MAX_PAGE_ROWS: usize = 500;

/// Which slice of the filtered rows to send.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PageRequest {
    pub offset: usize,
    pub limit: usize,
}

/// Income, expenses and their difference under the posted rule.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PostedTotals {
    pub income: Decimal,
    pub expenses: Decimal,
    pub net: Decimal,
}

impl PostedTotals {
    pub fn add(&mut self, flow: Flow) {
        match flow {
            Flow::Income(amount) => self.income += amount,
            Flow::Expense(amount) => self.expenses += amount,
            Flow::Neither => return,
        }
        self.net = self.income - self.expenses;
    }
}

/// One page of the Transactions list, with figures for every matching row
/// rather than only the ones on this page.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransactionPage {
    pub rows: Vec<Transaction>,
    /// How many rows match the filter, across all pages.
    pub total_count: usize,
    /// How many of those have no category, for the Auto-Categorise button.
    pub uncategorized_count: usize,
    /// Over all matching rows, under the posted rule.
    pub totals: PostedTotals,
    pub offset: usize,
    pub limit: usize,
}

/// A split being made, or remade: the parent and the parts to replace any
/// it already has. Every part takes the parent's account, type, date, payee
/// and status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitRequest {
    pub parent_transaction_id: String,
    pub parts: Vec<SplitPartRequest>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitPartRequest {
    pub amount: Decimal,
    #[serde(default)]
    pub category_id: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

/// The parent as it now stands, and its parts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitResult {
    pub parent: Transaction,
    pub parts: Vec<Transaction>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub id: String,
    pub title: String,
    pub date: NaiveDate,
    pub amount: Decimal,
    pub transaction_type: TransactionType,
    pub category_name: Option<String>,
    pub category_color: Option<String>,
    pub is_recurring: bool,
    pub account_name: String,
    /// Set on a *scheduled* entry — one not yet posted — naming the recurring
    /// transaction it comes from, so the calendar can open it for editing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurring_id: Option<String>,
}

/// Request to create a transfer between two accounts.
/// Creates two linked transactions (expense from source, income to destination).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTransferRequest {
    pub from_account_id: String,
    pub to_account_id: String,
    pub amount: Decimal,
    pub date: NaiveDate,
    pub description: Option<String>,
    pub notes: Option<String>,
}

/// Response from creating a transfer, returns both transaction IDs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferResult {
    pub from_transaction_id: String,
    pub to_transaction_id: String,
    pub transfer_pair_id: String,
}
