//! Bank sync through SimpleFIN, done entirely on this computer.
//!
//! SimpleFIN hands out an *access URL* with a username and password written
//! into it. Whoever holds that URL can read every connected bank account, so
//! it is treated as the credential it is: it lives in the operating system's
//! keychain (see `net::credentials`), every request that uses it is made from
//! here, and it never travels to the window. The window sees only whether a
//! connection exists, where the secret is kept, and the results of a sync.
//!
//! On a computer with no keychain the URL is kept in this budget's database
//! under a key the window's settings commands refuse to touch, and Settings
//! says so, rather than leaving bank sync unusable there.
//!
//! Imports are matched by the bank's own transaction ID, which has a column of
//! its own (migration 014). A row the bank sends without an ID, or with a new
//! ID but text, amount and date matching a row entered some other way, is not
//! imported on a guess: it is held for review.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::str::FromStr;
use tauri_plugin_http::reqwest;
use uuid::Uuid;

use crate::database::{repository, DatabaseError, DbResult};
use crate::models::{Transaction, TransactionStatus, TransactionType};
use crate::net::credentials;

/// Non-secret preferences and bookkeeping, as JSON in `app_settings`.
pub const CONFIG_KEY: &str = "simplefin_config";

/// Where the access URL is kept when this computer has no keychain.
pub const FALLBACK_SECRET_KEY: &str = "simplefin_access_url";

/// Every setting whose name starts with this belongs to bank sync. The
/// window's general settings commands refuse them, so the database fallback
/// for the access URL cannot be read back through a side door.
pub const SETTINGS_PREFIX: &str = "simplefin_";

/// How bank-sync IDs are namespaced in `provider_transaction_id`, so another
/// provider added later cannot collide with SimpleFIN's IDs.
const PROVIDER_PREFIX: &str = "simplefin:";

/// How long a single request to SimpleFIN may take before it is given up.
const REQUEST_TIMEOUT_SECONDS: u64 = 60;

// --------------------------------------------------------------- settings

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SyncInterval {
    #[default]
    Manual,
    Daily,
    Weekly,
}

impl SyncInterval {
    fn period(self) -> Option<Duration> {
        match self {
            SyncInterval::Manual => None,
            SyncInterval::Daily => Some(Duration::hours(24)),
            SyncInterval::Weekly => Some(Duration::days(7)),
        }
    }
}

/// Where this budget's access URL is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CredentialStorage {
    Keychain,
    Database,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountMapping {
    pub simplefin_account_id: String,
    pub simplefin_account_name: String,
    pub simplefin_institution: String,
    /// `None` means "don't import this account".
    pub indibudget_account_id: Option<String>,
}

/// What is stored under [`CONFIG_KEY`]. Unknown fields are ignored, which is
/// how a config written before 1.1.1 — with `accessUrl` in it — still reads;
/// [`load_config`] moves that URL out before anything else sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub last_sync: Option<String>,
    pub auto_sync: bool,
    pub sync_interval: SyncInterval,
    pub account_mappings: Vec<AccountMapping>,
    /// Names this budget's keychain entry, so two budgets on one computer
    /// keep separate connections.
    pub credential_slot: Option<String>,
    /// Set while connected.
    pub credential_storage: Option<CredentialStorage>,
    /// The last sync's failure, in a sentence, until a sync succeeds.
    pub last_error: Option<String>,
    pub last_attempt: Option<String>,
}

impl Config {
    pub fn is_connected(&self) -> bool {
        self.credential_storage.is_some()
    }

    fn keychain_account(&self) -> Option<String> {
        self.credential_slot.as_ref().map(|slot| format!("simplefin-{slot}"))
    }

    /// Whether an automatic sync is due at `now`. A failed attempt does not
    /// count: only a successful sync moves `last_sync`.
    pub fn sync_due(&self, now: DateTime<Utc>) -> bool {
        if !self.auto_sync || !self.is_connected() {
            return false;
        }
        let Some(period) = self.sync_interval.period() else {
            return false;
        };
        match self.last_sync.as_deref().and_then(|s| DateTime::parse_from_rfc3339(s).ok()) {
            None => true,
            Some(last) => now - last.with_timezone(&Utc) >= period,
        }
    }
}

fn save_config(conn: &Connection, config: &Config) -> DbResult<()> {
    let raw = serde_json::to_string(config).map_err(|e| DatabaseError::Other(e.to_string()))?;
    repository::set_setting(conn, CONFIG_KEY, &raw)
}

/// This budget's bank-sync settings, moving an access URL left in them by an
/// older version into the keychain first.
pub fn load_config(conn: &Connection) -> DbResult<Config> {
    let Some(raw) = repository::get_setting(conn, CONFIG_KEY)? else {
        return Ok(Config::default());
    };
    let value: serde_json::Value = serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null);
    let mut config: Config = serde_json::from_value(value.clone()).unwrap_or_default();

    let legacy_url = value
        .get("accessUrl")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let has_legacy_field = value.get("accessUrl").is_some();

    if let Some(url) = legacy_url {
        store_credential(conn, &mut config, &url)?;
    }
    if has_legacy_field {
        // Rewritten without the URL whether or not it held one, so the old
        // field never lingers in the settings table.
        save_config(conn, &config)?;
    }
    Ok(config)
}

// ------------------------------------------------------------- credential

/// Keep the access URL, in the keychain if this computer has one.
pub fn store_credential(conn: &Connection, config: &mut Config, access_url: &str) -> DbResult<()> {
    if config.credential_slot.is_none() {
        config.credential_slot = Some(Uuid::new_v4().to_string());
    }
    let account = config.keychain_account().expect("slot was just set");
    if credentials::store(&account, access_url) {
        repository::delete_setting(conn, FALLBACK_SECRET_KEY)?;
        config.credential_storage = Some(CredentialStorage::Keychain);
    } else {
        repository::set_setting(conn, FALLBACK_SECRET_KEY, access_url)?;
        config.credential_storage = Some(CredentialStorage::Database);
    }
    save_config(conn, config)
}

/// The access URL, if this budget has one on this computer.
///
/// One kept in the database because there was no keychain moves into the
/// keychain as soon as one turns up.
pub fn load_credential(conn: &Connection, config: &mut Config) -> DbResult<Option<String>> {
    if let Some(account) = config.keychain_account() {
        if let Some(url) = credentials::load(&account) {
            return Ok(Some(url));
        }
    }
    let Some(url) = repository::get_setting(conn, FALLBACK_SECRET_KEY)? else {
        return Ok(None);
    };
    if config.credential_storage != Some(CredentialStorage::Database) {
        // Found where it should not be; record the truth before trying to move it.
        config.credential_storage = Some(CredentialStorage::Database);
        save_config(conn, config)?;
    }
    store_credential(conn, config, &url)?;
    Ok(Some(url))
}

/// Remove the access URL from everywhere it could be, and the connection's
/// pending reviews with it. Imported transactions stay.
pub fn disconnect(conn: &Connection) -> DbResult<Config> {
    let mut config = load_config(conn)?;
    if let Some(account) = config.keychain_account() {
        credentials::forget(&account);
    }
    repository::delete_setting(conn, FALLBACK_SECRET_KEY)?;
    conn.execute("DELETE FROM import_review WHERE state = 'pending'", [])?;
    config.credential_storage = None;
    config.credential_slot = None;
    config.last_error = None;
    config.account_mappings.clear();
    save_config(conn, &config)?;
    Ok(config)
}

// ------------------------------------------------------------------ status

/// Everything the window may know about this budget's connection.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub connected: bool,
    pub credential_storage: Option<CredentialStorage>,
    pub last_sync: Option<String>,
    pub last_error: Option<String>,
    pub auto_sync: bool,
    pub sync_interval: SyncInterval,
    pub account_mappings: Vec<AccountMapping>,
    pub pending_reviews: i64,
}

pub fn status(conn: &Connection) -> DbResult<Status> {
    let config = load_config(conn)?;
    let pending_reviews: i64 = conn.query_row(
        "SELECT COUNT(*) FROM import_review WHERE state = 'pending'",
        [],
        |r| r.get(0),
    )?;
    Ok(Status {
        connected: config.is_connected(),
        credential_storage: config.credential_storage,
        last_sync: config.last_sync,
        last_error: config.last_error,
        auto_sync: config.auto_sync,
        sync_interval: config.sync_interval,
        account_mappings: config.account_mappings,
        pending_reviews,
    })
}

/// Save the person's choices. Mappings may only name SimpleFIN accounts the
/// connection already knows about, and indiBudget accounts that exist.
pub fn save_preferences(
    conn: &Connection,
    auto_sync: bool,
    sync_interval: SyncInterval,
    mappings: &[AccountMapping],
) -> DbResult<Config> {
    let mut config = load_config(conn)?;
    config.auto_sync = auto_sync;
    config.sync_interval = sync_interval;
    for chosen in mappings {
        let Some(known) = config
            .account_mappings
            .iter_mut()
            .find(|m| m.simplefin_account_id == chosen.simplefin_account_id)
        else {
            continue;
        };
        if let Some(id) = &chosen.indibudget_account_id {
            if repository::get_account(conn, id).is_err() {
                return Err(DatabaseError::Other(format!(
                    "The account chosen for {} no longer exists. Choose another account and save again.",
                    known.simplefin_account_name
                )));
            }
        }
        known.indibudget_account_id = chosen.indibudget_account_id.clone();
    }
    save_config(conn, &config)?;
    Ok(config)
}

/// Bring the list of SimpleFIN accounts up to date, keeping each existing
/// account's chosen indiBudget account.
pub fn merge_accounts(config: &mut Config, accounts: &[SfAccount]) {
    let previous = std::mem::take(&mut config.account_mappings);
    config.account_mappings = accounts
        .iter()
        .map(|a| AccountMapping {
            simplefin_account_id: a.id.clone(),
            simplefin_account_name: a.name.clone(),
            simplefin_institution: a
                .org
                .as_ref()
                .and_then(|o| o.name.clone().or_else(|| o.domain.clone()))
                .unwrap_or_else(|| "Unknown".to_string()),
            indibudget_account_id: previous
                .iter()
                .find(|m| m.simplefin_account_id == a.id)
                .and_then(|m| m.indibudget_account_id.clone()),
        })
        .collect();
}

/// Keep the accounts SimpleFIN just listed, and answer the new status.
pub fn remember_accounts(conn: &Connection, accounts: &[SfAccount]) -> DbResult<Status> {
    let mut config = load_config(conn)?;
    merge_accounts(&mut config, accounts);
    save_config(conn, &config)?;
    status(conn)
}

// --------------------------------------------------------------- protocol

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SfResponse {
    #[serde(default)]
    pub errors: Vec<String>,
    #[serde(default)]
    pub accounts: Vec<SfAccount>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SfOrg {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub domain: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SfAccount {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub balance: String,
    #[serde(default)]
    pub org: Option<SfOrg>,
    #[serde(default)]
    pub transactions: Vec<SfTransaction>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SfTransaction {
    /// The protocol requires one, but an empty or missing ID is handled as
    /// "no ID" rather than failing the whole sync.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub posted: i64,
    pub amount: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub payee: Option<String>,
    #[serde(default)]
    pub memo: Option<String>,
    #[serde(default)]
    pub pending: bool,
}

/// An account as Settings shows it for mapping.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSummary {
    pub id: String,
    pub name: String,
    pub institution: String,
    pub currency: String,
    pub balance: String,
}

impl From<&SfAccount> for AccountSummary {
    fn from(a: &SfAccount) -> Self {
        AccountSummary {
            id: a.id.clone(),
            name: a.name.clone(),
            institution: a
                .org
                .as_ref()
                .and_then(|o| o.name.clone())
                .unwrap_or_else(|| "Unknown".to_string()),
            currency: a.currency.clone(),
            balance: a.balance.clone(),
        }
    }
}

/// Which servers requests may go to. Only SimpleFIN's own, over HTTPS — the
/// same reach the window had before these requests moved here. Tests point it
/// at a server on this machine instead.
#[derive(Debug, Clone, Copy, Default)]
pub struct Reach {
    pub allow_local_http: bool,
}

fn check_reach(url: &reqwest::Url, reach: Reach) -> Result<(), String> {
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let simplefin = host == "simplefin.org" || host.ends_with(".simplefin.org");
    let local = host == "127.0.0.1" || host == "localhost";
    match url.scheme() {
        "https" if simplefin => Ok(()),
        "http" if reach.allow_local_http && local => Ok(()),
        _ => Err(
            "That is not a SimpleFIN address. Copy the setup token from your SimpleFIN Bridge account and paste it again."
                .to_string(),
        ),
    }
}

/// An access URL taken apart: where to send requests, and the credentials to
/// send with them.
#[derive(Clone)]
pub struct Access {
    base: reqwest::Url,
    username: String,
    password: Option<String>,
}

impl std::fmt::Debug for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the credentials, even into a log.
        f.debug_struct("Access").field("base", &self.base.as_str()).finish_non_exhaustive()
    }
}

pub fn parse_access_url(raw: &str, reach: Reach) -> Result<Access, String> {
    let invalid = || {
        "That SimpleFIN access URL is not valid. Connect again with a new setup token from your SimpleFIN Bridge account."
            .to_string()
    };
    let mut url = reqwest::Url::parse(raw.trim()).map_err(|_| invalid())?;
    check_reach(&url, reach)?;
    let username = percent_decode(url.username());
    if username.is_empty() {
        return Err(invalid());
    }
    let password = url.password().map(percent_decode);
    url.set_username("").map_err(|_| invalid())?;
    url.set_password(None).map_err(|_| invalid())?;
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(Access { base: url, username, password })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What the person pasted: a setup token to claim, or an access URL from an
/// older connection.
#[derive(Debug)]
pub enum Pasted {
    ClaimUrl(reqwest::Url),
    AccessUrl(String),
}

pub fn read_pasted(raw: &str, reach: Reach) -> Result<Pasted, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("Paste the setup token from your SimpleFIN Bridge account first.".to_string());
    }
    if raw.contains("://") {
        parse_access_url(raw, reach)?;
        return Ok(Pasted::AccessUrl(raw.to_string()));
    }
    use base64::Engine;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(raw)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(raw))
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or_else(|| {
            "That doesn't look like a SimpleFIN setup token. Copy it again from your SimpleFIN Bridge account and paste the whole thing."
                .to_string()
        })?;
    let url = reqwest::Url::parse(decoded.trim()).map_err(|_| {
        "That doesn't look like a SimpleFIN setup token. Copy it again from your SimpleFIN Bridge account and paste the whole thing."
            .to_string()
    })?;
    check_reach(&url, reach)?;
    Ok(Pasted::ClaimUrl(url))
}

pub fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECONDS))
        // A redirect could carry the credentials somewhere else.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("indiBudget could not prepare a connection to SimpleFIN: {e}"))
}

fn network_error(e: reqwest::Error) -> String {
    if e.is_timeout() {
        "SimpleFIN took too long to answer. Try again later.".to_string()
    } else {
        "indiBudget could not reach SimpleFIN. Check this computer's internet connection and try again."
            .to_string()
    }
}

/// Exchange a one-time setup token's claim URL for the access URL.
pub async fn claim(client: &reqwest::Client, claim_url: reqwest::Url, reach: Reach) -> Result<String, String> {
    let response = client
        .post(claim_url)
        .header(reqwest::header::CONTENT_LENGTH, "0")
        .send()
        .await
        .map_err(network_error)?;
    let status = response.status();
    if status == reqwest::StatusCode::FORBIDDEN {
        return Err(
            "That setup token has already been used or has expired. Create a new one in your SimpleFIN Bridge account."
                .to_string(),
        );
    }
    if !status.is_success() {
        return Err(format!(
            "SimpleFIN refused the setup token ({status}). Create a new one in your SimpleFIN Bridge account."
        ));
    }
    let body = response.text().await.map_err(network_error)?;
    let access_url = body.trim().to_string();
    parse_access_url(&access_url, reach)?;
    Ok(access_url)
}

/// Ask SimpleFIN for the accounts, with their transactions unless
/// `balances_only`.
pub async fn fetch_accounts(
    client: &reqwest::Client,
    access: &Access,
    balances_only: bool,
) -> Result<SfResponse, String> {
    let mut url = access
        .base
        .join("accounts")
        .map_err(|_| "That SimpleFIN access URL is not valid.".to_string())?;
    if balances_only {
        url.query_pairs_mut().append_pair("balances-only", "1");
    }
    let response = client
        .get(url)
        .basic_auth(&access.username, access.password.as_deref())
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(network_error)?;
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(
            "SimpleFIN no longer accepts this connection. Disconnect, then connect again with a new setup token."
                .to_string(),
        );
    }
    if status == reqwest::StatusCode::PAYMENT_REQUIRED {
        return Err("SimpleFIN says the subscription needs attention. Check your SimpleFIN Bridge account.".to_string());
    }
    if !status.is_success() {
        return Err(format!("SimpleFIN could not answer just now ({status}). Try again later."));
    }
    let body = response.text().await.map_err(network_error)?;
    serde_json::from_str(&body)
        .map_err(|_| "SimpleFIN sent an answer indiBudget could not read. Try again later.".to_string())
}

// ------------------------------------------------------------------ import

/// A row held back for a person to decide on.
#[derive(Debug, Clone, Serialize)]
pub struct ReviewItem {
    pub id: String,
    pub account_id: String,
    pub transaction_type: TransactionType,
    pub amount: String,
    pub date: NaiveDate,
    pub description: String,
    pub payee: Option<String>,
    pub has_provider_id: bool,
    /// The existing row it resembles, so the person can compare.
    pub matched_transaction_id: Option<String>,
    pub matched_description: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    /// An automatic sync that found nothing due, or another sync running.
    pub skipped: bool,
    pub accounts_found: usize,
    pub imported: usize,
    pub skipped_duplicates: usize,
    pub skipped_pending: usize,
    /// Held for review this time or still waiting from an earlier sync.
    pub needs_review: Vec<ReviewItem>,
    pub errors: Vec<String>,
    #[serde(skip)]
    pub imported_ids: Vec<String>,
}

/// An incoming row, ready to compare and insert.
struct Incoming {
    account_id: String,
    provider_id: Option<String>,
    transaction_type: TransactionType,
    amount: Decimal,
    date: NaiveDate,
    description: String,
    payee: Option<String>,
    notes: Option<String>,
}

impl Incoming {
    fn from_sf(account_id: &str, tx: &SfTransaction) -> Result<Self, String> {
        let signed = Decimal::from_str(tx.amount.trim()).map_err(|_| {
            format!("SimpleFIN sent an amount indiBudget could not read for \"{}\".", tx.description)
        })?;
        let date = DateTime::<Utc>::from_timestamp(tx.posted, 0)
            .ok_or_else(|| format!("SimpleFIN sent a date indiBudget could not read for \"{}\".", tx.description))?
            .date_naive();
        Ok(Incoming {
            account_id: account_id.to_string(),
            provider_id: tx
                .id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| format!("{PROVIDER_PREFIX}{s}")),
            transaction_type: if signed.is_sign_negative() {
                TransactionType::Expense
            } else {
                TransactionType::Income
            },
            amount: signed.abs(),
            date,
            description: tx.description.trim().to_string(),
            payee: tx.payee.clone().filter(|p| !p.trim().is_empty()),
            notes: Some(match tx.memo.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
                Some(memo) => format!("[SimpleFIN] {memo}"),
                None => "[SimpleFIN Import]".to_string(),
            }),
        })
    }

    /// What a review is remembered by: the bank's ID when there is one,
    /// otherwise a digest of what the row says.
    fn fingerprint(&self) -> String {
        if let Some(id) = &self.provider_id {
            return id.clone();
        }
        let mut hash = Sha256::new();
        hash.update(self.date.to_string());
        hash.update(b"\0");
        hash.update(self.transaction_type.as_str());
        hash.update(b"\0");
        hash.update(self.amount.normalize().to_string());
        hash.update(b"\0");
        hash.update(self.description.to_lowercase());
        hash.update(b"\0");
        hash.update(self.payee.as_deref().unwrap_or_default().to_lowercase());
        format!("text:{}", hex::encode(hash.finalize()))
    }

    fn to_transaction(&self) -> Transaction {
        let mut tx = Transaction::new(
            self.account_id.clone(),
            self.transaction_type.clone(),
            self.amount,
            self.date,
            self.description.clone(),
        );
        tx.payee = self.payee.clone();
        tx.notes = self.notes.clone();
        tx.status = TransactionStatus::Cleared;
        tx.provider_transaction_id = self.provider_id.clone();
        tx
    }
}

fn provider_id_exists(conn: &Connection, account_id: &str, provider_id: &str) -> DbResult<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM transactions WHERE account_id = ?1 AND provider_transaction_id = ?2",
            params![account_id, provider_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// An existing row the incoming one could be: same account, date, direction,
/// amount and description, and — when the incoming row has a bank ID — no bank
/// ID of its own. A row with a different bank ID is a different transaction,
/// however alike they look.
fn find_lookalike(conn: &Connection, incoming: &Incoming) -> DbResult<Option<(String, String)>> {
    let mut sql = String::from(
        "SELECT id, amount, description FROM transactions
         WHERE account_id = ?1 AND date = ?2 AND transaction_type = ?3
           AND parent_transaction_id IS NULL",
    );
    if incoming.provider_id.is_some() {
        sql.push_str(" AND provider_transaction_id IS NULL");
    }
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        params![
            incoming.account_id,
            incoming.date.format("%Y-%m-%d").to_string(),
            incoming.transaction_type.as_str()
        ],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
    )?;
    let wanted = incoming.description.to_lowercase();
    for row in rows {
        let (id, amount, description) = row?;
        let same_amount = Decimal::from_str(&amount).map(|a| a == incoming.amount).unwrap_or(false);
        if same_amount && description.trim().to_lowercase() == wanted {
            return Ok(Some((id, description)));
        }
    }
    Ok(None)
}

fn review_state(conn: &Connection, account_id: &str, fingerprint: &str) -> DbResult<Option<(String, String)>> {
    Ok(conn
        .query_row(
            "SELECT id, state FROM import_review WHERE account_id = ?1 AND fingerprint = ?2",
            params![account_id, fingerprint],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

fn hold_for_review(conn: &Connection, incoming: &Incoming, matched: Option<&(String, String)>) -> DbResult<ReviewItem> {
    let id = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO import_review (id, account_id, provider_transaction_id, fingerprint, transaction_type,
         amount, date, description, payee, notes, matched_transaction_id, state, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'pending', ?12)",
        params![
            id,
            incoming.account_id,
            incoming.provider_id,
            incoming.fingerprint(),
            incoming.transaction_type.as_str(),
            incoming.amount.to_string(),
            incoming.date.format("%Y-%m-%d").to_string(),
            incoming.description,
            incoming.payee,
            incoming.notes,
            matched.map(|m| m.0.clone()),
            Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(ReviewItem {
        id,
        account_id: incoming.account_id.clone(),
        transaction_type: incoming.transaction_type.clone(),
        amount: incoming.amount.to_string(),
        date: incoming.date,
        description: incoming.description.clone(),
        payee: incoming.payee.clone(),
        has_provider_id: incoming.provider_id.is_some(),
        matched_transaction_id: matched.map(|m| m.0.clone()),
        matched_description: matched.map(|m| m.1.clone()),
    })
}

/// Import one answer from SimpleFIN into the mapped accounts.
///
/// All of it happens in one SQLite transaction, together with moving
/// `last_sync` on: either the whole batch lands and the sync counts, or none
/// of it does and the next sync tries the same batch again.
pub fn import_batch(conn: &Connection, response: &SfResponse, now: DateTime<Utc>) -> DbResult<SyncReport> {
    let tx = conn.unchecked_transaction()?;
    let mut config = load_config(&tx)?;
    let categorizer = crate::services::Categorizer::new(repository::get_category_rules(&tx)?);

    let mut report = SyncReport {
        accounts_found: response.accounts.len(),
        errors: response.errors.clone(),
        ..Default::default()
    };
    if !response.accounts.is_empty() {
        merge_accounts(&mut config, &response.accounts);
    }

    for sf_account in &response.accounts {
        let Some(account_id) = config
            .account_mappings
            .iter()
            .find(|m| m.simplefin_account_id == sf_account.id)
            .and_then(|m| m.indibudget_account_id.clone())
        else {
            continue;
        };
        if repository::get_account(&tx, &account_id).is_err() {
            report.errors.push(format!(
                "The account chosen for {} no longer exists, so its transactions were not imported. Choose another account in the account mapping.",
                sf_account.name
            ));
            continue;
        }

        for sf_tx in &sf_account.transactions {
            if sf_tx.pending || sf_tx.posted == 0 {
                report.skipped_pending += 1;
                continue;
            }
            let incoming = match Incoming::from_sf(&account_id, sf_tx) {
                Ok(incoming) => incoming,
                Err(sentence) => {
                    report.errors.push(sentence);
                    continue;
                }
            };

            if let Some(pid) = &incoming.provider_id {
                if provider_id_exists(&tx, &account_id, pid)? {
                    report.skipped_duplicates += 1;
                    continue;
                }
            }

            if let Some(matched) = find_lookalike(&tx, &incoming)? {
                match review_state(&tx, &account_id, &incoming.fingerprint())? {
                    // Already decided: imported or dismissed.
                    Some((_, state)) if state != "pending" => report.skipped_duplicates += 1,
                    // Still waiting from an earlier sync; listed below.
                    Some(_) => {}
                    None => {
                        hold_for_review(&tx, &incoming, Some(&matched))?;
                    }
                }
                continue;
            }

            let mut row = incoming.to_transaction();
            row.category_id = categorizer.categorize(&row);
            repository::create_transaction(&tx, &row)?;
            report.imported += 1;
            report.imported_ids.push(row.id);
        }
    }

    report.needs_review = pending_reviews(&tx)?;
    config.last_sync = Some(now.to_rfc3339());
    config.last_attempt = Some(now.to_rfc3339());
    config.last_error = None;
    save_config(&tx, &config)?;
    tx.commit()?;
    Ok(report)
}

/// Note a failed sync without moving `last_sync`, so the next one is still due.
pub fn record_failure(conn: &Connection, sentence: &str, now: DateTime<Utc>) -> DbResult<()> {
    let mut config = load_config(conn)?;
    config.last_error = Some(sentence.to_string());
    config.last_attempt = Some(now.to_rfc3339());
    save_config(conn, &config)
}

pub fn pending_reviews(conn: &Connection) -> DbResult<Vec<ReviewItem>> {
    let mut stmt = conn.prepare(
        "SELECT r.id, r.account_id, r.transaction_type, r.amount, r.date, r.description, r.payee,
                r.provider_transaction_id, r.matched_transaction_id, t.description
         FROM import_review r
         LEFT JOIN transactions t ON t.id = r.matched_transaction_id
         WHERE r.state = 'pending'
         ORDER BY r.date DESC, r.created_at",
    )?;
    let rows = stmt.query_map([], |r| {
        let date: String = r.get(4)?;
        Ok(ReviewItem {
            id: r.get(0)?,
            account_id: r.get(1)?,
            transaction_type: TransactionType::from_str(r.get::<_, String>(2)?.as_str()),
            amount: r.get(3)?,
            date: NaiveDate::parse_from_str(&date, "%Y-%m-%d").unwrap_or_default(),
            description: r.get(5)?,
            payee: r.get(6)?,
            has_provider_id: r.get::<_, Option<String>>(7)?.is_some(),
            matched_transaction_id: r.get(8)?,
            matched_description: r.get(9)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// A person's decision on a held row: import it after all, or leave it out.
/// Either way it is remembered, so later syncs do not ask again. Answers the
/// new transaction's ID when one was made.
pub fn resolve_review(conn: &Connection, review_id: &str, import: bool) -> DbResult<Option<String>> {
    let tx = conn.unchecked_transaction()?;
    let row = tx
        .query_row(
            "SELECT account_id, provider_transaction_id, transaction_type, amount, date, description, payee, notes
             FROM import_review WHERE id = ?1 AND state = 'pending'",
            [review_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| {
            DatabaseError::Other("That transaction has already been dealt with. Refresh the list.".to_string())
        })?;
    let (account_id, provider_id, kind, amount, date, description, payee, notes) = row;

    let mut created = None;
    if import {
        let already = match &provider_id {
            Some(pid) => provider_id_exists(&tx, &account_id, pid)?,
            None => false,
        };
        if !already {
            let mut new_tx = Transaction::new(
                account_id,
                TransactionType::from_str(&kind),
                Decimal::from_str(&amount).map_err(|e| DatabaseError::InvalidData(e.to_string()))?,
                NaiveDate::parse_from_str(&date, "%Y-%m-%d")
                    .map_err(|e| DatabaseError::InvalidData(e.to_string()))?,
                description,
            );
            new_tx.payee = payee;
            new_tx.notes = notes;
            new_tx.provider_transaction_id = provider_id;
            let categorizer = crate::services::Categorizer::new(repository::get_category_rules(&tx)?);
            new_tx.category_id = categorizer.categorize(&new_tx);
            repository::create_transaction(&tx, &new_tx)?;
            created = Some(new_tx.id);
        }
    }
    tx.execute(
        "UPDATE import_review SET state = ?1 WHERE id = ?2",
        params![if import { "imported" } else { "dismissed" }, review_id],
    )?;
    tx.commit()?;
    Ok(created)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    fn local() -> Reach {
        Reach { allow_local_http: true }
    }

    #[test]
    fn access_urls_are_taken_apart_without_losing_the_password() {
        let access = parse_access_url("https://user:p%40ss@beta-bridge.simplefin.org/simplefin", Reach::default())
            .unwrap();
        assert_eq!(access.username, "user");
        assert_eq!(access.password.as_deref(), Some("p@ss"));
        assert_eq!(access.base.as_str(), "https://beta-bridge.simplefin.org/simplefin/");
        assert!(!format!("{access:?}").contains("p@ss"), "debug output must not show the password");
    }

    #[test]
    fn only_simplefin_over_https_is_reachable() {
        for bad in [
            "http://user:pass@beta-bridge.simplefin.org/simplefin",
            "https://user:pass@simplefin.org.evil.example/simplefin",
            "https://user:pass@example.com/simplefin",
            "https://beta-bridge.simplefin.org/simplefin",
        ] {
            assert!(parse_access_url(bad, Reach::default()).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn a_setup_token_decodes_to_its_claim_url() {
        use base64::Engine;
        let token = base64::engine::general_purpose::STANDARD
            .encode("https://beta-bridge.simplefin.org/simplefin/claim/abc");
        match read_pasted(&token, Reach::default()).unwrap() {
            Pasted::ClaimUrl(url) => assert_eq!(url.path(), "/simplefin/claim/abc"),
            other => panic!("expected a claim URL, got {other:?}"),
        }
        let elsewhere = base64::engine::general_purpose::STANDARD.encode("https://example.com/claim/abc");
        assert!(read_pasted(&elsewhere, Reach::default()).is_err());
        assert!(read_pasted("not a token!", Reach::default()).is_err());
    }

    /// A one-request HTTP server on this machine, answering with `status` and
    /// `body`, that hands back the request it received.
    fn serve_once(status: &str, body: &str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
        let status = status.to_string();
        let body = body.to_string();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            let mut content_length = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    content_length = v.trim().parse().unwrap_or(0);
                }
                request.push_str(&line);
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            let mut rest = vec![0; content_length];
            reader.read_exact(&mut rest).unwrap();
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            request
        });
        (address, handle)
    }

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        tauri::async_runtime::block_on(f)
    }

    #[test]
    fn claiming_posts_to_the_claim_url_and_returns_the_access_url() {
        let (address, server) = serve_once("200 OK", "http://user:secret@127.0.0.1:9/simplefin");
        let claim_url = reqwest::Url::parse(&format!("http://{address}/simplefin/claim/xyz")).unwrap();
        let access = block_on(claim(&client().unwrap(), claim_url, local())).unwrap();
        assert_eq!(access, "http://user:secret@127.0.0.1:9/simplefin");
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /simplefin/claim/xyz "), "{request}");
    }

    #[test]
    fn a_used_setup_token_is_explained() {
        let (address, _server) = serve_once("403 Forbidden", "");
        let claim_url = reqwest::Url::parse(&format!("http://{address}/claim/used")).unwrap();
        let err = block_on(claim(&client().unwrap(), claim_url, local())).unwrap_err();
        assert!(err.contains("already been used"), "{err}");
    }

    #[test]
    fn accounts_are_fetched_with_basic_auth_from_the_access_url() {
        let body = r#"{"errors":[],"accounts":[{"id":"ACT-1","name":"Checking","currency":"USD","balance":"10.00","org":{"name":"Bank"},"transactions":[]}]}"#;
        let (address, server) = serve_once("200 OK", body);
        let access = parse_access_url(&format!("http://alice:s3cret@{address}/simplefin"), local()).unwrap();
        let response = block_on(fetch_accounts(&client().unwrap(), &access, true)).unwrap();
        assert_eq!(response.accounts.len(), 1);
        let request = server.join().unwrap();
        assert!(request.starts_with("GET /simplefin/accounts?balances-only=1 "), "{request}");
        use base64::Engine;
        let expected = base64::engine::general_purpose::STANDARD.encode("alice:s3cret");
        assert!(request.contains(&format!("authorization: Basic {expected}")), "{request}");
    }

    #[test]
    fn a_revoked_connection_is_explained() {
        let (address, _server) = serve_once("403 Forbidden", "");
        let access = parse_access_url(&format!("http://alice:x@{address}/simplefin"), local()).unwrap();
        let err = block_on(fetch_accounts(&client().unwrap(), &access, false)).unwrap_err();
        assert!(err.contains("no longer accepts"), "{err}");
    }

    #[test]
    fn an_unreachable_server_is_a_sentence_not_a_panic() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let access = parse_access_url(&format!("http://alice:x@127.0.0.1:{port}/simplefin"), local()).unwrap();
        let err = block_on(fetch_accounts(&client().unwrap(), &access, false)).unwrap_err();
        assert!(err.contains("could not reach SimpleFIN"), "{err}");
    }

    #[test]
    fn sync_is_due_by_interval_and_never_when_manual() {
        let now = Utc::now();
        let mut config = Config {
            auto_sync: true,
            sync_interval: SyncInterval::Daily,
            credential_storage: Some(CredentialStorage::Keychain),
            ..Default::default()
        };
        assert!(config.sync_due(now), "never synced");
        config.last_sync = Some((now - Duration::hours(23)).to_rfc3339());
        assert!(!config.sync_due(now));
        config.last_sync = Some((now - Duration::hours(25)).to_rfc3339());
        assert!(config.sync_due(now));
        config.sync_interval = SyncInterval::Weekly;
        assert!(!config.sync_due(now));
        config.last_sync = Some((now - Duration::days(8)).to_rfc3339());
        assert!(config.sync_due(now));
        config.sync_interval = SyncInterval::Manual;
        assert!(!config.sync_due(now));
        config.sync_interval = SyncInterval::Daily;
        config.auto_sync = false;
        assert!(!config.sync_due(now));
        config.auto_sync = true;
        config.credential_storage = None;
        assert!(!config.sync_due(now), "not connected");
    }
}
