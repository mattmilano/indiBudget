use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::State;

use crate::database::{self, repository, Database, DatabaseError, DbResult};
use crate::models::*;
use crate::services::{self, encryption::EncryptionService, importer, Categorizer};

/// Validate that a path is within allowed directories to prevent path traversal attacks.
/// Allowed: user's home directory and its subdirectories.
fn validate_path(path: &str) -> Result<PathBuf, String> {
    let path_buf = PathBuf::from(path);

    // Canonicalize to resolve any .. or symlinks
    let canonical = path_buf.canonicalize().map_err(|e| {
        format!("Invalid path: {}", e)
    })?;

    // Get home directory
    let home = dirs::home_dir().ok_or("Could not determine home directory")?;

    // Ensure path is within home directory
    if !canonical.starts_with(&home) {
        return Err("Path must be within user's home directory".to_string());
    }

    // Block access to sensitive directories
    let sensitive_dirs = [".ssh", ".gnupg", ".config/systemd", ".local/share/keyrings"];
    for sensitive in &sensitive_dirs {
        if canonical.starts_with(home.join(sensitive)) {
            return Err(format!("Access to {} is not allowed", sensitive));
        }
    }

    Ok(canonical)
}

/// Validate path for writing - parent must exist and be writable
fn validate_write_path(path: &str) -> Result<PathBuf, String> {
    let path_buf = PathBuf::from(path);

    // For new files, check the parent directory
    let parent = path_buf.parent().ok_or("Invalid path: no parent directory")?;

    // Parent must exist
    if !parent.exists() {
        return Err("Parent directory does not exist".to_string());
    }

    // Canonicalize parent to resolve any .. or symlinks
    let canonical_parent = parent.canonicalize().map_err(|e| {
        format!("Invalid path: {}", e)
    })?;

    // Get home directory
    let home = dirs::home_dir().ok_or("Could not determine home directory")?;

    // Ensure path is within home directory
    if !canonical_parent.starts_with(&home) {
        return Err("Path must be within user's home directory".to_string());
    }

    // Block access to sensitive directories
    let sensitive_dirs = [".ssh", ".gnupg", ".config/systemd", ".local/share/keyrings"];
    for sensitive in &sensitive_dirs {
        if canonical_parent.starts_with(home.join(sensitive)) {
            return Err(format!("Writing to {} is not allowed", sensitive));
        }
    }

    Ok(path_buf)
}

pub mod multiuser;
pub mod simplefin;

/// Where the budget is kept, if that is a risky place, and the warning has not
/// been dismissed.
#[tauri::command]
pub fn get_location_warning(state: State<AppState>) -> Option<String> {
    state.location_warning()
}

#[tauri::command]
pub fn dismiss_location_warning(state: State<AppState>) -> Result<(), String> {
    state.dismiss_location_warning()
}

/// Why the budget could not be opened at startup.
///
/// Sent to the window as `{ kind, message }`, so it can tell a deliberate
/// refusal — which deserves a page of its own explaining what to do — from
/// something that simply went wrong.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InitError {
    /// indiBudget will not open it: another window already has it open.
    Refused { message: String },
    /// Opening it failed.
    Failed { message: String },
}

impl std::fmt::Display for InitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InitError::Refused { message } | InitError::Failed { message } => f.write_str(message),
        }
    }
}

/// What the window should show once startup has run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Startup {
    /// The budget is encrypted and waiting for its password: show the unlock
    /// screen, not the app.
    pub locked: bool,
}

/// Why the budget is not open although startup has run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Locked {
    /// The settings say encryption is on but the file is plain — encryption
    /// turned on before indiBudget really encrypted anything. Unlocking
    /// encrypts it.
    needs_upgrade: bool,
}

/// The refusal for anything asked of a locked budget.
pub const LOCKED_SENTENCE: &str =
    "indiBudget is locked. Enter your encryption password to open the budget.";

/// The refusal for a wrong password. Says nothing about why, or which part of
/// the check failed.
pub const WRONG_PASSWORD_SENTENCE: &str = "That password is not right. Check it and try again.";

/// How long locking or converting waits for requests already under way to
/// finish with the database.
const SETTLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

pub struct AppState {
    pub db: Mutex<Option<std::sync::Arc<Database>>>,
    pub encryption: Mutex<Option<EncryptionService>>,
    /// Set while an encrypted budget waits for its password.
    locked: Mutex<Option<Locked>>,
    /// This window's claim on the budget while it is locked (see
    /// `database::claim`); an open budget holds its own.
    claim: Mutex<Option<std::fs::File>>,
    /// Where the budget is, decided once at startup so a test, or a change
    /// to the environment while running, cannot point a later step elsewhere.
    db_path: Mutex<Option<PathBuf>>,
    /// Edit holds and the news ring, shared with the hosting process when this
    /// machine is hosting. One set, always — see `multiuser::boundary_invoke`.
    pub shared: std::sync::Arc<crate::boundary::SharedState>,
    pub registry: std::sync::Arc<crate::boundary::registry::Registry>,
    pub multi_user: multiuser::MultiUser,
    /// Why the budget's folder is a risky place to keep it, when it is — see
    /// `database::location`. Shown as a warning the person can dismiss.
    location_risk: Mutex<Option<LocationWarning>>,
}

/// A risky place the budget was opened from, and the sentence about it.
#[derive(Debug, Clone)]
struct LocationWarning {
    /// Remembered on dismissal, so the warning comes back if the budget is
    /// later found somewhere else risky — but not every time the app opens.
    key: String,
    message: String,
}

/// The setting holding the dismissed warning's key.
const LOCATION_DISMISSED_KEY: &str = "location_warning_dismissed";

impl AppState {
    pub fn new() -> Self {
        Self {
            db: Mutex::new(None),
            encryption: Mutex::new(None),
            locked: Mutex::new(None),
            claim: Mutex::new(None),
            db_path: Mutex::new(None),
            shared: std::sync::Arc::new(crate::boundary::SharedState::new()),
            registry: std::sync::Arc::new(crate::boundary::commands::build_registry()),
            multi_user: multiuser::MultiUser::new(),
            location_risk: Mutex::new(None),
        }
    }

    /// The warning about where the budget is kept, unless it was dismissed.
    pub fn location_warning(&self) -> Option<String> {
        let warning = self
            .location_risk
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()?;
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner()).clone()?;
        let dismissed = db
            .with_connection(|conn| repository::get_setting(conn, LOCATION_DISMISSED_KEY))
            .ok()
            .flatten();
        (dismissed.as_deref() != Some(warning.key.as_str())).then_some(warning.message)
    }

    /// Stop showing the warning for this place.
    pub fn dismiss_location_warning(&self) -> Result<(), String> {
        let Some(warning) = self
            .location_risk
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        else {
            return Ok(());
        };
        let db = self.open_db()?;
        db.with_connection(|conn| repository::set_setting(conn, LOCATION_DISMISSED_KEY, &warning.key))
            .map_err(|e| e.to_string())
    }

    /// Open the budget — or, if it is encrypted, claim it and wait for the
    /// password.
    ///
    /// Before anything is opened, any encryption change that was cut short is
    /// put right (see `database::cipher`), and the settings are reconciled
    /// with the file as it actually is: the file, not the settings, says
    /// whether a password is needed.
    pub fn init_database(&self) -> Result<Startup, InitError> {
        // Already open, or already waiting: a reloaded window asks again, and
        // starting a second time would be refused by this window's own claim.
        if lock_of(&self.db).is_some() {
            return Ok(Startup { locked: false });
        }
        if lock_of(&self.locked).is_some() {
            return Ok(Startup { locked: true });
        }
        let failed = |message: String| InitError::Failed { message };

        let db_path = database::get_database_path();
        // Opened all the same — refusing would lock someone out of their own
        // budget over a risk — but the person is told, and can dismiss it.
        *self.location_risk.lock().unwrap_or_else(|p| p.into_inner()) =
            database::location::assess(&db_path).map(|risk| LocationWarning {
                key: format!("{}|{risk:?}", db_path.display()),
                message: database::location::warning(&db_path, &risk),
            });

        // Claimed before anything is read or repaired, so a second window
        // never touches the files at all.
        let claim = database::claim(&db_path).map_err(|e| match e {
            DatabaseError::AlreadyOpen => InitError::Refused { message: e.to_string() },
            other => failed(other.to_string()),
        })?;
        database::cipher::recover(&db_path).map_err(|e| {
            failed(format!(
                "indiBudget could not tidy up after an encryption change that was interrupted: {e}. \
                 Your budget has not been changed."
            ))
        })?;

        let data_dir = db_path.parent().unwrap_or(&db_path).to_path_buf();
        let mut encryption = EncryptionService::new(data_dir).map_err(|e| failed(e.to_string()))?;
        let kind = database::cipher::file_kind(&db_path).map_err(|e| failed(e.to_string()))?;
        *lock_of(&self.db_path) = Some(db_path.clone());

        let locked = match kind {
            database::cipher::FileKind::Encrypted => {
                if !encryption.has_any_key() {
                    return Err(failed(
                        "This budget is encrypted, but the file holding its encryption settings \
                         (encryption.json, beside the budget) is missing or damaged, so it cannot be \
                         unlocked. Put that file back, or restore a backup."
                            .into(),
                    ));
                }
                Some(Locked { needs_upgrade: false })
            }
            database::cipher::FileKind::Plain | database::cipher::FileKind::Missing => {
                match encryption.pending_kind() {
                    // Turning encryption off had swapped in the plain copy
                    // but not yet recorded it.
                    Some(services::encryption::PendingKind::Disable) => {
                        encryption.finish_disable().map_err(|e| failed(e.to_string()))?;
                        None
                    }
                    _ if encryption.is_enabled() => Some(Locked { needs_upgrade: true }),
                    // Turning encryption on stopped before the encrypted copy
                    // took the budget's place.
                    Some(_) => {
                        encryption.abandon_pending().map_err(|e| failed(e.to_string()))?;
                        None
                    }
                    None => None,
                }
            }
        };

        *lock_of(&self.encryption) = Some(encryption);
        if let Some(locked) = locked {
            *lock_of(&self.claim) = Some(claim);
            *lock_of(&self.locked) = Some(locked);
            return Ok(Startup { locked: true });
        }

        let db = Database::open_claimed(&db_path, None, claim).map_err(|e| failed(e.to_string()))?;
        let _ = database::cipher::discard_original(&db_path);
        *lock_of(&self.db) = Some(std::sync::Arc::new(db));
        Ok(Startup { locked: false })
    }

    /// Whether an encrypted budget is waiting for its password.
    pub fn is_locked(&self) -> bool {
        lock_of(&self.locked).is_some()
    }

    /// The sentence for a request that finds no open database.
    pub fn not_open_sentence(&self) -> String {
        if self.is_locked() {
            LOCKED_SENTENCE.to_string()
        } else {
            "Database not initialized".to_string()
        }
    }

    /// The open database, or the sentence saying why there is none.
    pub fn open_db(&self) -> Result<std::sync::Arc<Database>, String> {
        let guard = lock_of(&self.db);
        match guard.as_ref() {
            Some(db) => Ok(std::sync::Arc::clone(db)),
            None => Err(self.not_open_sentence()),
        }
    }

    fn path(&self) -> Result<PathBuf, String> {
        lock_of(&self.db_path)
            .clone()
            .ok_or_else(|| "indiBudget has not finished starting.".to_string())
    }

    pub fn encryption_status(&self) -> services::encryption::EncryptionStatus {
        let guard = lock_of(&self.encryption);
        let locked = *lock_of(&self.locked);
        services::encryption::EncryptionStatus {
            enabled: locked.is_some() || guard.as_ref().is_some_and(|e| e.is_enabled()),
            unlocked: guard.as_ref().is_some_and(|e| e.is_unlocked()),
            needs_upgrade: locked.is_some_and(|l| l.needs_upgrade),
        }
    }

    /// Open a locked budget with its password.
    ///
    /// Returns a sentence to show before carrying on, when there is something
    /// to say — that a budget from an earlier version has now really been
    /// encrypted, or could not be.
    pub fn unlock(&self, password: &str) -> Result<Option<String>, String> {
        let mut enc_guard = lock_of(&self.encryption);
        let encryption = enc_guard.as_mut().ok_or("indiBudget has not finished starting.")?;
        let mut db_guard = lock_of(&self.db);
        let Some(locked) = *lock_of(&self.locked) else {
            return if db_guard.is_some() {
                Ok(None)
            } else {
                Err("indiBudget has not finished starting.".into())
            };
        };
        let path = self.path()?;

        let keys = encryption.keys_for(password).map_err(|e| match e {
            services::encryption::EncryptionError::InvalidPassword => WRONG_PASSWORD_SENTENCE.to_string(),
            other => other.to_string(),
        })?;
        let claim = match lock_of(&self.claim).take() {
            Some(claim) => claim,
            None => database::claim(&path).map_err(|e| e.to_string())?,
        };
        let put_back = |claim: std::fs::File| *lock_of(&self.claim) = Some(claim);

        let mut notice = None;
        let db = if locked.needs_upgrade {
            // Encryption was "on" but the file never was encrypted. Open it
            // as it is, then encrypt it for real under the same key.
            let Some((slot, key)) = keys.into_iter().find(|(s, _)| *s == services::encryption::KeySlot::Current)
            else {
                put_back(claim);
                return Err(WRONG_PASSWORD_SENTENCE.into());
            };
            let db = match Database::open_claimed(&path, None, claim) {
                Ok(db) => db,
                Err(e) => {
                    if let Ok(claim) = database::claim(&path) {
                        put_back(claim);
                    }
                    return Err(format!("The budget could not be opened: {e}"));
                }
            };
            let to = key.clone();
            encryption.accept(slot, key).map_err(|e| e.to_string())?;
            let db = match database::cipher::convert(db, &path, None, Some(&to)) {
                Ok(db) => {
                    notice = Some(
                        "Your budget file is now encrypted. Earlier versions of indiBudget asked for \
                         this password but left the file itself unencrypted."
                            .to_string(),
                    );
                    db
                }
                Err(failed) => {
                    notice = Some(format!(
                        "Your budget is open, but it could not be encrypted: {} It is still stored \
                         unencrypted; indiBudget will try again the next time you unlock it.",
                        failed.error
                    ));
                    failed
                        .db
                        .ok_or("The budget could not be reopened. Restart indiBudget.")?
                }
            };
            db
        } else {
            let mut opened = None;
            for (slot, key) in keys {
                match database::cipher::key_opens(&path, &key) {
                    Ok(true) => {
                        opened = Some((slot, key));
                        break;
                    }
                    Ok(false) => continue,
                    Err(e) => {
                        put_back(claim);
                        return Err(format!("The budget could not be opened: {e}"));
                    }
                }
            }
            let Some((slot, key)) = opened else {
                put_back(claim);
                return Err(WRONG_PASSWORD_SENTENCE.into());
            };
            let db = match Database::open_claimed(&path, Some(&key), claim) {
                Ok(db) => db,
                Err(e) => {
                    if let Ok(claim) = database::claim(&path) {
                        put_back(claim);
                    }
                    return Err(format!("The budget could not be opened: {e}"));
                }
            };
            encryption.accept(slot, key).map_err(|e| e.to_string())?;
            db
        };

        let _ = database::cipher::discard_original(&path);
        *db_guard = Some(std::sync::Arc::new(db));
        *lock_of(&self.locked) = None;
        Ok(notice)
    }

    /// Lock an encrypted budget: stop sharing it, close it and forget the key.
    ///
    /// The window reloads afterwards, so nothing read from the budget survives
    /// in its memory either.
    pub fn lock_budget(&self) -> Result<(), String> {
        if self.is_locked() {
            return Ok(());
        }
        {
            let guard = lock_of(&self.encryption);
            let encryption = guard.as_ref().ok_or("indiBudget has not finished starting.")?;
            if !encryption.is_enabled() {
                return Err("Encryption is not turned on, so there is nothing to lock. Turn it on in Settings first.".into());
            }
        }
        // Other computers are disconnected first: they hold the database too.
        multiuser::stop_hosting_on(self);
        multiuser::disconnect_on(self);

        let path = self.path()?;
        let mut enc_guard = lock_of(&self.encryption);
        let mut db_guard = lock_of(&self.db);
        // Refused from here on, before the database has even closed.
        *lock_of(&self.locked) = Some(Locked { needs_upgrade: false });
        if let Some(encryption) = enc_guard.as_mut() {
            encryption.lock();
        }
        if let Some(db) = db_guard.take() {
            match settle(db) {
                Ok(db) => *lock_of(&self.claim) = db.close(),
                // Something is still finishing with it; it closes when that
                // does. Every new request is already refused.
                Err(db) => drop(db),
            }
        }
        let needs_upgrade = database::cipher::file_kind(&path)
            .map(|k| k != database::cipher::FileKind::Encrypted)
            .unwrap_or(false);
        *lock_of(&self.locked) = Some(Locked { needs_upgrade });
        Ok(())
    }

    /// Encrypt the open budget under a new password.
    pub fn enable_encryption(&self, password: &str) -> Result<(), String> {
        self.refuse_while_shared("turning encryption on")?;
        let path = self.path()?;
        let mut enc_guard = lock_of(&self.encryption);
        let encryption = enc_guard.as_mut().ok_or("indiBudget has not finished starting.")?;
        if encryption.is_enabled() {
            return Err("Encryption is already on.".into());
        }
        let key = encryption.begin_enable(password).map_err(|e| e.to_string())?;

        let mut db_guard = lock_of(&self.db);
        let db = match take_settled(&mut db_guard, &self.not_open_sentence()) {
            Ok(db) => db,
            Err(e) => {
                let _ = encryption.abandon_pending();
                return Err(e);
            }
        };
        match database::cipher::convert(db, &path, None, Some(&key)) {
            Ok(db) => {
                *db_guard = Some(std::sync::Arc::new(db));
                // Recorded only now the encrypted budget is in place and open.
                encryption.commit_pending(key).map_err(|e| e.to_string())?;
                let _ = database::cipher::discard_original(&path);
                Ok(())
            }
            Err(failed) => {
                let _ = encryption.abandon_pending();
                *db_guard = failed.db.map(std::sync::Arc::new);
                Err(format!(
                    "Encryption was not turned on: {} Your budget has not been changed.",
                    failed.error
                ))
            }
        }
    }

    /// Decrypt the budget back to a plain file.
    pub fn disable_encryption(&self, password: &str) -> Result<(), String> {
        self.refuse_while_shared("turning encryption off")?;
        let path = self.path()?;
        let mut enc_guard = lock_of(&self.encryption);
        let encryption = enc_guard.as_mut().ok_or("indiBudget has not finished starting.")?;
        if !encryption.is_enabled() {
            return Err("Encryption is already off.".into());
        }
        let mut db_guard = lock_of(&self.db);
        if db_guard.is_none() {
            return Err(self.not_open_sentence());
        }
        let key = encryption.begin_disable(password).map_err(|e| match e {
            services::encryption::EncryptionError::InvalidPassword => WRONG_PASSWORD_SENTENCE.to_string(),
            other => other.to_string(),
        })?;

        // A budget from before encryption was real is already plain.
        if database::cipher::file_kind(&path).map_err(|e| e.to_string())? != database::cipher::FileKind::Encrypted {
            return encryption.finish_disable().map_err(|e| e.to_string());
        }

        let db = match take_settled(&mut db_guard, &self.not_open_sentence()) {
            Ok(db) => db,
            Err(e) => {
                let _ = encryption.abandon_pending();
                return Err(e);
            }
        };
        match database::cipher::convert(db, &path, Some(&key), None) {
            Ok(db) => {
                *db_guard = Some(std::sync::Arc::new(db));
                encryption.finish_disable().map_err(|e| e.to_string())?;
                let _ = database::cipher::discard_original(&path);
                Ok(())
            }
            Err(failed) => {
                let _ = encryption.abandon_pending();
                *db_guard = failed.db.map(std::sync::Arc::new);
                Err(format!(
                    "Encryption was not turned off: {} Your budget is still encrypted.",
                    failed.error
                ))
            }
        }
    }

    /// Re-encrypt the budget under a new password.
    ///
    /// The new key is recorded as pending before the file is touched, and
    /// made current only after; unlocking tries both, so the budget opens
    /// whichever side of the change the computer stopped on.
    pub fn change_encryption_password(&self, old_password: &str, new_password: &str) -> Result<(), String> {
        let path = self.path()?;
        let mut enc_guard = lock_of(&self.encryption);
        let encryption = enc_guard.as_mut().ok_or("indiBudget has not finished starting.")?;
        if !encryption.is_enabled() {
            return Err("Encryption is not turned on.".into());
        }
        let db = self.open_db()?;
        let (_old_key, new_key) = encryption.begin_change(old_password, new_password).map_err(|e| match e {
            services::encryption::EncryptionError::InvalidPassword => {
                "The current password is not right. Check it and try again.".to_string()
            }
            other => other.to_string(),
        })?;
        let encrypted = database::cipher::file_kind(&path).map_err(|e| e.to_string())?
            == database::cipher::FileKind::Encrypted;
        if encrypted {
            if let Err(e) = db.with_connection(|conn| database::cipher::rekey(conn, &new_key)) {
                let _ = encryption.abandon_pending();
                return Err(format!(
                    "The password was not changed: {e} Your budget is still under the old password."
                ));
            }
        }
        encryption.commit_pending(new_key).map_err(|e| e.to_string())
    }

    /// Rewriting the whole file needs every other user of it gone.
    fn refuse_while_shared(&self, doing: &str) -> Result<(), String> {
        if multiuser::status_of(self).hosting {
            return Err(format!(
                "Stop hosting before {doing}: other computers are using this budget. You can host it again afterwards."
            ));
        }
        Ok(())
    }
}

fn lock_of<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Wait for every other holder of the database to let go of it, so it can be
/// closed. Requests already under way finish first; new ones cannot start
/// while the caller holds `AppState::db`. Hands the database back if they do
/// not finish in time.
fn settle(db: std::sync::Arc<Database>) -> Result<Database, std::sync::Arc<Database>> {
    let deadline = std::time::Instant::now() + SETTLE_TIMEOUT;
    let mut db = db;
    loop {
        match std::sync::Arc::try_unwrap(db) {
            Ok(db) => return Ok(db),
            Err(still_shared) if std::time::Instant::now() < deadline => {
                db = still_shared;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(still_shared) => return Err(still_shared),
        }
    }
}

/// Take the open database out of its slot for converting, or leave it there
/// and say why not.
fn take_settled(
    slot: &mut Option<std::sync::Arc<Database>>,
    not_open: &str,
) -> Result<Database, String> {
    let db = slot.take().ok_or_else(|| not_open.to_string())?;
    match settle(db) {
        Ok(db) => Ok(db),
        Err(db) => {
            *slot = Some(db);
            Err("indiBudget is still busy with the budget. Wait a moment and try again.".into())
        }
    }
}

/// Like `with_db`, for operations that already produce a sentence.
fn with_db_str<F, T>(state: &State<AppState>, f: F) -> Result<T, String>
where
    F: FnOnce(&Database) -> Result<T, String>,
{
    let guard = state
        .db
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let db = guard.as_ref().ok_or_else(|| state.not_open_sentence())?;
    let result = f(db.as_ref());
    // Host-only commands (imports, restores, settings) write outside the
    // boundary, so they checkpoint here; free after a read.
    db.checkpoint();
    result
}

fn with_db<F, T>(state: &State<AppState>, f: F) -> Result<T, String>
where
    F: FnOnce(&Database) -> DbResult<T>,
{
    // Recover from poison if a previous thread panicked while holding the lock
    let guard = state
        .db
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let db = guard.as_ref().ok_or_else(|| state.not_open_sentence())?;
    let result = f(db.as_ref()).map_err(|e| e.to_string());
    db.checkpoint();
    result
}

// Initialization
#[tauri::command]
pub fn init_app(state: State<AppState>) -> Result<Startup, InitError> {
    state.init_database()
}

#[tauri::command]
pub fn get_database_path() -> String {
    database::get_database_path().to_string_lossy().to_string()
}

/// One implementation, two entry points: the Tauri command below and the
/// boundary handler both call this, so a remote count cannot diverge from a
/// local one.
pub(crate) fn ops_transaction_count(db: &Database) -> DbResult<i32> {
    db.with_connection(|conn| {
        let count: i32 = conn
            .query_row("SELECT COUNT(*) FROM transactions", [], |row| row.get(0))
            .map_err(crate::database::DatabaseError::Sqlite)?;
        Ok(count)
    })
}

#[tauri::command]
pub fn get_transaction_count(state: State<AppState>) -> Result<i32, String> {
    with_db(&state, ops_transaction_count)
}

// Account Commands
#[tauri::command]
pub fn create_account(
    state: State<AppState>,
    request: CreateAccountRequest,
) -> Result<Account, String> {
    with_db(&state, |db| {
        let account = Account::from_request(request);

        db.with_connection(|conn| {
            repository::create_account(conn, &account)?;
            Ok(account)
        })
    })
}

#[tauri::command]
pub fn get_accounts(state: State<AppState>) -> Result<Vec<Account>, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::get_all_accounts(conn))
    })
}

#[tauri::command]
pub fn get_account(state: State<AppState>, id: String) -> Result<Account, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::get_account(conn, &id))
    })
}

#[tauri::command]
pub fn update_account(
    state: State<AppState>,
    request: UpdateAccountRequest,
) -> Result<Account, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| {
            let id = request.id.clone();
            let mut account = repository::get_account(conn, &id)?;
            request.apply_to(&mut account);
            repository::update_account(conn, &account)?;

            // Re-fetch to get computed balance
            repository::get_account(conn, &id)
        })
    })
}

#[tauri::command]
pub fn delete_account(state: State<AppState>, id: String) -> Result<(), String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::delete_account(conn, &id))
    })
}

// Transaction Commands
#[tauri::command]
pub fn create_transaction(
    state: State<AppState>,
    request: CreateTransactionRequest,
) -> Result<Transaction, String> {
    with_db(&state, |db| {
        let tx = Transaction::from_request(request);

        db.with_connection(|conn| {
            repository::create_transaction(conn, &tx)?;
            Ok(tx)
        })
    })
}

#[tauri::command]
pub fn get_transactions(
    state: State<AppState>,
    filter: TransactionFilter,
) -> Result<Vec<Transaction>, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::get_transactions(conn, &filter))
    })
}

#[tauri::command]
pub fn get_transaction(state: State<AppState>, id: String) -> Result<Transaction, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::get_transaction(conn, &id))
    })
}

#[tauri::command]
pub fn update_transaction(
    state: State<AppState>,
    request: UpdateTransactionRequest,
) -> Result<Transaction, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| {
            let id = request.id.clone();
            let mut tx = repository::get_transaction(conn, &id)?;
            request.apply_to(&mut tx);
            repository::update_transaction(conn, &tx)?;
            Ok(tx)
        })
    })
}

#[tauri::command]
pub fn delete_transaction(state: State<AppState>, id: String) -> Result<(), String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::delete_transaction_with_pair(conn, &id))
    })
}

/// Create a transfer between two accounts. This creates two linked transactions:
/// - An expense from the source account (outgoing)
/// - An income to the destination account (incoming)
/// Both transactions share the same transfer_pair_id so they stay in sync.
/// One implementation, two entry points: the Tauri command below and the
/// boundary handler both call this, so a transfer made from a laptop takes
/// exactly the same path as one made at the host.
pub(crate) fn ops_create_transfer(
    db: &Database,
    request: CreateTransferRequest,
) -> Result<TransferResult, String> {
    use uuid::Uuid;

    if request.from_account_id == request.to_account_id {
        return Err("Cannot transfer to the same account".to_string());
    }

    db.with_connection(|conn| {
            // Verify both accounts exist
            let from_account = repository::get_account(conn, &request.from_account_id)?;
            let to_account = repository::get_account(conn, &request.to_account_id)?;

            let transfer_pair_id = Uuid::new_v4().to_string();

            // Description format is important for balance computation
            // "Transfer to" prefix indicates outgoing (subtract from balance)
            // "Transfer from" prefix indicates incoming (add to balance)
            let from_desc = request.description.clone()
                .map(|d| format!("Transfer to {}: {}", to_account.name, d))
                .unwrap_or_else(|| format!("Transfer to {}", to_account.name));
            let to_desc = request.description.clone()
                .map(|d| format!("Transfer from {}: {}", from_account.name, d))
                .unwrap_or_else(|| format!("Transfer from {}", from_account.name));

            // Create outgoing transaction (expense from source)
            let mut from_tx = Transaction::new(
                request.from_account_id.clone(),
                TransactionType::Transfer,
                request.amount,
                request.date,
                from_desc,
            );
            from_tx.transfer_account_id = Some(request.to_account_id.clone());
            from_tx.transfer_pair_id = Some(transfer_pair_id.clone());
            from_tx.notes = request.notes.clone();

            // Create incoming transaction (income to destination)
            let mut to_tx = Transaction::new(
                request.to_account_id.clone(),
                TransactionType::Transfer,
                request.amount,
                request.date,
                to_desc,
            );
            to_tx.transfer_account_id = Some(request.from_account_id.clone());
            to_tx.transfer_pair_id = Some(transfer_pair_id.clone());
            to_tx.notes = request.notes;

            repository::create_transaction(conn, &from_tx)?;
            repository::create_transaction(conn, &to_tx)?;

            Ok(TransferResult {
                from_transaction_id: from_tx.id,
                to_transaction_id: to_tx.id,
                transfer_pair_id,
            })
        })
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_transfer(
    state: State<AppState>,
    request: CreateTransferRequest,
) -> Result<TransferResult, String> {
    with_db_str(&state, |db| ops_create_transfer(db, request))
}

// Category Commands
#[tauri::command]
pub fn get_categories(state: State<AppState>) -> Result<Vec<Category>, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::get_all_categories(conn))
    })
}

#[tauri::command]
pub fn create_category(
    state: State<AppState>,
    request: CreateCategoryRequest,
) -> Result<Category, String> {
    with_db(&state, |db| {
        let category = Category::from_request(request);

        db.with_connection(|conn| {
            repository::create_category(conn, &category)?;
            Ok(category)
        })
    })
}

#[tauri::command]
pub fn get_category(state: State<AppState>, id: String) -> Result<Category, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::get_category(conn, &id))
    })
}

#[tauri::command]
pub fn update_category(
    state: State<AppState>,
    request: UpdateCategoryRequest,
) -> Result<Category, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| {
            let id = request.id.clone();
            let mut category = repository::get_category(conn, &id)?;
            request.apply_to(&mut category);
            repository::update_category(conn, &category)?;
            Ok(category)
        })
    })
}

#[tauri::command]
pub fn delete_category(state: State<AppState>, id: String) -> Result<(), String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::delete_category(conn, &id))
    })
}

// Budget Commands
#[tauri::command]
pub fn create_budget(
    state: State<AppState>,
    request: CreateBudgetRequest,
) -> Result<Budget, String> {
    with_db(&state, |db| {
        let budget = Budget::from_request(request);

        db.with_connection(|conn| {
            repository::create_budget(conn, &budget)?;
            Ok(budget)
        })
    })
}

#[tauri::command]
pub fn get_budgets(state: State<AppState>) -> Result<Vec<Budget>, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::get_all_budgets(conn))
    })
}

#[tauri::command]
pub fn get_budget(state: State<AppState>, id: String) -> Result<Budget, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::get_budget(conn, &id))
    })
}

#[tauri::command]
pub fn update_budget(
    state: State<AppState>,
    request: UpdateBudgetRequest,
) -> Result<Budget, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| {
            let id = request.id.clone();
            let mut budget = repository::get_budget(conn, &id)?;
            request.apply_to(&mut budget);
            repository::update_budget(conn, &budget)?;
            Ok(budget)
        })
    })
}

#[tauri::command]
pub fn delete_budget(state: State<AppState>, id: String) -> Result<(), String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::delete_budget(conn, &id))
    })
}

/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_get_budget_status(
    db: &Database,
    as_of_date: Option<NaiveDate>,
) -> DbResult<Vec<BudgetStatus>> {
    let date = as_of_date.unwrap_or_else(|| chrono::Utc::now().date_naive());

        db.with_connection(|conn| {
            let budgets = repository::get_all_budgets(conn)?;
            let categories = repository::get_all_categories(conn)?;
            let transactions = repository::get_transactions(
                conn,
                &TransactionFilter {
                    account_ids: None,
                    category_ids: None,
                    transaction_types: None,
                    start_date: None,
                    end_date: None,
                    min_amount: None,
                    max_amount: None,
                    search_text: None,
                    status: None,
                },
            )?;

            let statuses: Vec<BudgetStatus> = budgets
                .iter()
                .map(|b| {
                    services::reports::calculate_budget_status(b, &transactions, &categories, date)
                })
                .collect();

            Ok(statuses)
        })
}

#[tauri::command]
pub fn get_budget_status(
    state: State<AppState>,
    as_of_date: Option<NaiveDate>,
) -> Result<Vec<BudgetStatus>, String> {
    with_db(&state, |db| ops_get_budget_status(db, as_of_date))
}

// Recurring Transaction Commands
#[tauri::command]
pub fn create_recurring(
    state: State<AppState>,
    request: CreateRecurringRequest,
) -> Result<RecurringTransaction, String> {
    with_db(&state, |db| {
        let recurring = RecurringTransaction::from_request(request);

        db.with_connection(|conn| {
            repository::create_recurring(conn, &recurring)?;
            Ok(recurring)
        })
    })
}

#[tauri::command]
pub fn get_recurring(state: State<AppState>) -> Result<Vec<RecurringTransaction>, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::get_all_recurring(conn))
    })
}

/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_get_upcoming_recurring(
    db: &Database,
    days: Option<i32>,
) -> DbResult<Vec<UpcomingRecurring>> {
    let days = days.unwrap_or(30);
    let today = chrono::Utc::now().date_naive();
    let end_date = today + chrono::Duration::days(days as i64);

        db.with_connection(|conn| {
            let recurring = repository::get_all_recurring(conn)?;
            let accounts = repository::get_all_accounts(conn)?;
            let categories = repository::get_all_categories(conn)?;

            let account_map: std::collections::HashMap<String, String> =
                accounts.into_iter().map(|a| (a.id, a.name)).collect();
            let category_map: std::collections::HashMap<String, String> =
                categories.into_iter().map(|c| (c.id, c.name)).collect();

            let mut upcoming: Vec<UpcomingRecurring> = recurring
                .into_iter()
                .filter(|r| r.next_occurrence <= end_date)
                .map(|r| {
                    let days_until = (r.next_occurrence - today).num_days();
                    let category_name = r
                        .category_id
                        .as_ref()
                        .and_then(|id| category_map.get(id).cloned());
                    let account_name = account_map.get(&r.account_id).cloned().unwrap_or_default();

                    UpcomingRecurring {
                        next_date: r.next_occurrence,
                        days_until,
                        category_name,
                        account_name,
                        recurring: r,
                    }
                })
                .collect();

            upcoming.sort_by_key(|u| u.next_date);
            Ok(upcoming)
        })
}

#[tauri::command]
pub fn get_upcoming_recurring(
    state: State<AppState>,
    days: Option<i32>,
) -> Result<Vec<UpcomingRecurring>, String> {
    with_db(&state, |db| ops_get_upcoming_recurring(db, days))
}

/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_detect_recurring_patterns(
    db: &Database,
) -> DbResult<Vec<services::recurring_detector::DetectedRecurring>> {

        db.with_connection(|conn| {
            // Get all transactions
            let transactions = repository::get_transactions(conn, &TransactionFilter::default())?;

            // Detect recurring patterns
            let mut detected =
                services::recurring_detector::detect_recurring_transactions(&transactions);

            // Get category rules and enhance patterns with suggestions
            let rules = repository::get_category_rules(conn)?;
            services::recurring_detector::enhance_with_category_suggestions(&mut detected, &rules);

            Ok(detected)
        })
}

#[tauri::command]
pub fn detect_recurring_patterns(
    state: State<AppState>,
) -> Result<Vec<services::recurring_detector::DetectedRecurring>, String> {
    with_db(&state, |db| ops_detect_recurring_patterns(db))
}

/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_create_recurring_from_detected(
    db: &Database,
    detected: services::recurring_detector::DetectedRecurring,
) -> DbResult<RecurringTransaction> {
    let today = chrono::Utc::now().date_naive();

        // Calculate next occurrence based on typical day of month or last occurrence
        let next_occurrence = if let Some(day) = detected.typical_day_of_month {
            // Use the typical day of month, in the current or next month
            let current_month_date = today.with_day(day.min(28)).unwrap_or(today);
            if current_month_date > today {
                current_month_date
            } else {
                // Move to next month
                if today.month() == 12 {
                    chrono::NaiveDate::from_ymd_opt(today.year() + 1, 1, day.min(28))
                } else {
                    chrono::NaiveDate::from_ymd_opt(today.year(), today.month() + 1, day.min(28))
                }
                .unwrap_or(today)
            }
        } else if let Some(&last_date) = detected.occurrence_dates.last() {
            // Calculate based on frequency from last occurrence
            match detected.frequency {
                RecurrenceFrequency::Weekly => last_date + chrono::Duration::days(7),
                RecurrenceFrequency::Biweekly => last_date + chrono::Duration::days(14),
                RecurrenceFrequency::Monthly => if last_date.month() == 12 {
                    chrono::NaiveDate::from_ymd_opt(last_date.year() + 1, 1, last_date.day())
                } else {
                    chrono::NaiveDate::from_ymd_opt(
                        last_date.year(),
                        last_date.month() + 1,
                        last_date.day(),
                    )
                }
                .unwrap_or(last_date + chrono::Duration::days(30)),
                RecurrenceFrequency::Quarterly => last_date + chrono::Duration::days(91),
                RecurrenceFrequency::Yearly => chrono::NaiveDate::from_ymd_opt(
                    last_date.year() + 1,
                    last_date.month(),
                    last_date.day(),
                )
                .unwrap_or(last_date + chrono::Duration::days(365)),
                _ => last_date + chrono::Duration::days(30),
            }
        } else {
            today
        };

        // Use first occurrence as start date
        let start_date = detected.occurrence_dates.first().copied().unwrap_or(today);

        let mut recurring = RecurringTransaction::new(
            detected.account_id,
            detected.transaction_type,
            detected.average_amount,
            detected.description,
            detected.frequency,
            start_date,
        );

        recurring.next_occurrence = next_occurrence;
        recurring.category_id = detected.category_id;
        recurring.payee = detected.payee;
        recurring.day_of_month = detected.typical_day_of_month.map(|d| d as i32);
        recurring.reminder_days = Some(3);

        db.with_connection(|conn| {
            repository::create_recurring(conn, &recurring)?;
            Ok(recurring)
        })
}

#[tauri::command]
pub fn create_recurring_from_detected(
    state: State<AppState>,
    detected: services::recurring_detector::DetectedRecurring,
) -> Result<RecurringTransaction, String> {
    with_db(&state, |db| ops_create_recurring_from_detected(db, detected))
}

/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_deactivate_recurring(
    db: &Database,
    id: String,
    reason: Option<String>,
) -> DbResult<CancelledSubscription> {

        db.with_connection(|conn| {
            // Get the recurring transaction first
            let recurring = repository::get_recurring_by_id(conn, &id)?;

            // Create a cancelled subscription record
            let cancelled = CancelledSubscription::from_recurring(&recurring, reason);
            repository::create_cancelled_subscription(conn, &cancelled)?;

            // Deactivate the recurring transaction
            repository::deactivate_recurring(conn, &id)?;

            Ok(cancelled)
        })
}

#[tauri::command]
pub fn deactivate_recurring(
    state: State<AppState>,
    id: String,
    reason: Option<String>,
) -> Result<CancelledSubscription, String> {
    with_db(&state, |db| ops_deactivate_recurring(db, id, reason))
}

/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_get_cancelled_subscriptions(
    db: &Database,
) -> DbResult<Vec<CancelledSubscription>> {

        db.with_connection(|conn| repository::get_cancelled_subscriptions(conn))
}

#[tauri::command]
pub fn get_cancelled_subscriptions(
    state: State<AppState>,
) -> Result<Vec<CancelledSubscription>, String> {
    with_db(&state, |db| ops_get_cancelled_subscriptions(db))
}

/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_get_savings_summary(
    db: &Database,
) -> DbResult<SavingsSummary> {

        db.with_connection(|conn| {
            let cancelled = repository::get_cancelled_subscriptions(conn)?;

            let total_yearly: Decimal = cancelled.iter().map(|c| c.estimated_yearly_savings).sum();

            let total_monthly = total_yearly / Decimal::from(12);

            Ok(SavingsSummary {
                total_yearly_savings: total_yearly,
                total_monthly_savings: total_monthly,
                cancelled_count: cancelled.len(),
                cancelled_subscriptions: cancelled,
            })
        })
}

#[tauri::command]
pub fn get_savings_summary(state: State<AppState>) -> Result<SavingsSummary, String> {
    with_db(&state, |db| ops_get_savings_summary(db))
}

#[tauri::command]
pub fn get_recurring_by_id(
    state: State<AppState>,
    id: String,
) -> Result<RecurringTransaction, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::get_recurring_by_id(conn, &id))
    })
}

#[tauri::command]
pub fn update_recurring(
    state: State<AppState>,
    request: UpdateRecurringRequest,
) -> Result<RecurringTransaction, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| {
            let id = request.id.clone();
            let mut recurring = repository::get_recurring_by_id(conn, &id)?;
            request.apply_to(&mut recurring);
            recurring.check().map_err(DatabaseError::InvalidData)?;
            repository::update_recurring(conn, &recurring)?;
            repository::get_recurring_by_id(conn, &id)
        })
    })
}

// Goals Commands
#[tauri::command]
pub fn create_goal(
    state: State<AppState>,
    request: CreateGoalRequest,
) -> Result<SavingsGoal, String> {
    with_db(&state, |db| {
        let goal = SavingsGoal::from_request(request);

        db.with_connection(|conn| {
            repository::create_goal(conn, &goal)?;
            Ok(goal)
        })
    })
}

#[tauri::command]
pub fn get_goals(state: State<AppState>) -> Result<Vec<SavingsGoal>, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::get_all_goals(conn))
    })
}

#[tauri::command]
pub fn get_goal(state: State<AppState>, id: String) -> Result<SavingsGoal, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::get_goal(conn, &id))
    })
}

#[tauri::command]
pub fn update_goal_progress(
    state: State<AppState>,
    id: String,
    amount: Decimal,
) -> Result<(), String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::update_goal_amount(conn, &id, amount))
    })
}

#[tauri::command]
pub fn update_goal(
    state: State<AppState>,
    request: UpdateGoalRequest,
) -> Result<SavingsGoal, String> {
    with_db(&state, |db| {
        db.with_connection(|conn| {
            let id = request.id.clone();
            let mut goal = repository::get_goal(conn, &id)?;
            request.apply_to(&mut goal);
            repository::update_goal(conn, &goal)?;
            Ok(goal)
        })
    })
}

#[tauri::command]
pub fn delete_goal(state: State<AppState>, id: String) -> Result<(), String> {
    with_db(&state, |db| {
        db.with_connection(|conn| repository::delete_goal(conn, &id))
    })
}

// Import Commands
#[tauri::command]
pub fn detect_import_columns(path: String) -> Result<Vec<String>, String> {
    let path = validate_path(&path)?;
    let format = importer::detect_file_format(&path).map_err(|e| e.to_string())?;

    match format {
        "csv" => importer::detect_csv_columns(&path).map_err(|e| e.to_string()),
        "excel" => {
            // For Excel, we'd need to read the first row as headers
            // For now, return empty to let preview handle it
            Ok(vec![
                "Date".to_string(),
                "Description".to_string(),
                "Amount".to_string(),
            ])
        }
        "ofx" | "qif" => {
            // OFX and QIF have fixed field structures - no column mapping needed
            // Return special marker columns to indicate this to the frontend
            Ok(vec!["__AUTO__".to_string()])
        }
        _ => Err(format!("Unsupported format: {}", format)),
    }
}

#[tauri::command]
pub fn preview_import(
    path: String,
    mapping: importer::ImportMapping,
) -> Result<Vec<importer::RawTransaction>, String> {
    let path = validate_path(&path)?;
    importer::preview_import(&path, &mapping).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn import_transactions(
    state: State<AppState>,
    path: String,
    account_id: String,
    mapping: importer::ImportMapping,
) -> Result<importer::ImportResult, String> {
    let path_buf = validate_path(&path)?;

    // Use import_file which handles all supported formats (CSV, Excel, OFX, QFX, QIF)
    let raw_transactions = importer::import_file(&path_buf, &mapping).map_err(|e| e.to_string())?;

    with_db(&state, |db| {
        db.with_connection(|conn| {
            let rules = repository::get_category_rules(conn)?;
            let categorizer = Categorizer::new(rules);

            let mut imported = Vec::new();
            let mut skipped = 0;
            let mut errors = Vec::new();

            // Parse every row first so we can disambiguate identical-looking
            // rows within this file before dedup (footgun F7). Errors are
            // reported, not silently dropped.
            let mut parsed: Vec<Transaction> = Vec::new();
            for raw in &raw_transactions {
                match importer::parse_transaction(raw, &account_id, &mapping.date_format) {
                    Ok(tx) => parsed.push(tx),
                    Err(e) => errors.push(format!("Row error: {}", e)),
                }
            }
            importer::disambiguate_import_ids(&mut parsed);

            for mut tx in parsed {
                if let Some(ref imported_id) = tx.imported_id {
                    if repository::check_duplicate_transaction(conn, imported_id)? {
                        skipped += 1;
                        continue;
                    }
                }

                if tx.category_id.is_none() {
                    tx.category_id = categorizer.categorize(&tx);
                }

                repository::create_transaction(conn, &tx)?;
                imported.push(tx);
            }

            Ok(importer::ImportResult {
                imported,
                skipped_duplicates: skipped,
                errors,
            })
        })
    })
}

// Report Commands
/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_get_spending_by_category(
    db: &Database,
    start_date: Option<NaiveDate>,
    end_date: Option<NaiveDate>,
) -> DbResult<Vec<services::reports::SpendingByCategory>> {

        db.with_connection(|conn| {
            let filter = TransactionFilter {
                account_ids: None,
                category_ids: None,
                transaction_types: Some(vec![TransactionType::Expense]),
                start_date,
                end_date,
                min_amount: None,
                max_amount: None,
                search_text: None,
                status: None,
            };

            let transactions = repository::get_transactions(conn, &filter)?;
            let categories = repository::get_all_categories(conn)?;

            Ok(services::reports::calculate_spending_by_category(
                &transactions,
                &categories,
            ))
        })
}

#[tauri::command]
pub fn get_spending_by_category(
    state: State<AppState>,
    start_date: Option<NaiveDate>,
    end_date: Option<NaiveDate>,
) -> Result<Vec<services::reports::SpendingByCategory>, String> {
    with_db(&state, |db| ops_get_spending_by_category(db, start_date, end_date))
}

/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_get_monthly_trends(
    db: &Database,
    months: Option<usize>,
) -> DbResult<Vec<services::reports::MonthlyTrend>> {
    let months = months.unwrap_or(12);

        db.with_connection(|conn| {
            let transactions = repository::get_transactions(
                conn,
                &TransactionFilter {
                    account_ids: None,
                    category_ids: None,
                    transaction_types: None,
                    start_date: None,
                    end_date: None,
                    min_amount: None,
                    max_amount: None,
                    search_text: None,
                    status: None,
                },
            )?;

            Ok(services::reports::calculate_monthly_trends(
                &transactions,
                months,
            ))
        })
}

#[tauri::command]
pub fn get_monthly_trends(
    state: State<AppState>,
    months: Option<usize>,
) -> Result<Vec<services::reports::MonthlyTrend>, String> {
    with_db(&state, |db| ops_get_monthly_trends(db, months))
}

/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_get_cash_flow_report(
    db: &Database,
    start_date: NaiveDate,
    end_date: NaiveDate,
) -> DbResult<services::reports::CashFlowReport> {

        db.with_connection(|conn| {
            let transactions = repository::get_transactions(
                conn,
                &TransactionFilter {
                    account_ids: None,
                    category_ids: None,
                    transaction_types: None,
                    start_date: Some(start_date),
                    end_date: Some(end_date),
                    min_amount: None,
                    max_amount: None,
                    search_text: None,
                    status: None,
                },
            )?;

            let categories = repository::get_all_categories(conn)?;
            let accounts = repository::get_all_accounts(conn)?;

            let starting_balance: Decimal = accounts.iter().map(|a| a.balance).sum();

            Ok(services::reports::calculate_cash_flow(
                &transactions,
                &categories,
                start_date,
                end_date,
                starting_balance,
            ))
        })
}

#[tauri::command]
pub fn get_cash_flow_report(
    state: State<AppState>,
    start_date: NaiveDate,
    end_date: NaiveDate,
) -> Result<services::reports::CashFlowReport, String> {
    with_db(&state, |db| ops_get_cash_flow_report(db, start_date, end_date))
}

// Calendar Commands
/// One implementation, two entry points.
pub(crate) fn ops_calendar_events(
    db: &Database,
    start_date: NaiveDate,
    end_date: NaiveDate,
) -> DbResult<Vec<CalendarEvent>> {
        db.with_connection(|conn| {
            let filter = TransactionFilter {
                account_ids: None,
                category_ids: None,
                transaction_types: None,
                start_date: Some(start_date),
                end_date: Some(end_date),
                min_amount: None,
                max_amount: None,
                search_text: None,
                status: None,
            };

            let transactions = repository::get_transactions(conn, &filter)?;
            let categories = repository::get_all_categories(conn)?;
            let accounts = repository::get_all_accounts(conn)?;

            let category_map: std::collections::HashMap<String, &Category> =
                categories.iter().map(|c| (c.id.clone(), c)).collect();
            let account_map: std::collections::HashMap<String, String> =
                accounts.into_iter().map(|a| (a.id, a.name)).collect();

            let mut events: Vec<CalendarEvent> = transactions
                .iter()
                .map(|tx| {
                    let category = tx.category_id.as_ref().and_then(|id| category_map.get(id));

                    CalendarEvent {
                        id: tx.id.clone(),
                        title: tx.description.clone(),
                        date: tx.date,
                        amount: tx.amount,
                        transaction_type: tx.transaction_type.clone(),
                        category_name: category.map(|c| c.name.clone()),
                        category_color: category.map(|c| c.color.clone()),
                        is_recurring: tx.recurring_id.is_some(),
                        account_name: account_map.get(&tx.account_id).cloned().unwrap_or_default(),
                        recurring_id: None,
                    }
                })
                .collect();

            let recurring = repository::get_all_recurring(conn)?;
            for r in &recurring {
                let mut next = r.next_occurrence;
                while next <= end_date {
                    if next >= start_date {
                        let category = r.category_id.as_ref().and_then(|id| category_map.get(id));

                        events.push(CalendarEvent {
                            id: format!("{}_{}", r.id, next),
                            title: format!("{} (scheduled)", r.description),
                            date: next,
                            amount: r.amount,
                            transaction_type: r.transaction_type.clone(),
                            category_name: category.map(|c| c.name.clone()),
                            category_color: category.map(|c| c.color.clone()),
                            is_recurring: true,
                            account_name: account_map
                                .get(&r.account_id)
                                .cloned()
                                .unwrap_or_default(),
                            recurring_id: Some(r.id.clone()),
                        });
                    }

                    match r.calculate_next_occurrence(next) {
                        Some(n) => next = n,
                        None => break,
                    }
                }
            }

            events.sort_by_key(|e| e.date);
            Ok(events)
        })
}

#[tauri::command]
pub fn get_calendar_events(
    state: State<AppState>,
    start_date: NaiveDate,
    end_date: NaiveDate,
) -> Result<Vec<CalendarEvent>, String> {
    with_db(&state, |db| ops_calendar_events(db, start_date, end_date))
}

// Auto-Categorize Command
/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_auto_categorize_transactions(
    db: &Database,
) -> DbResult<AutoCategorizeResult> {

        db.with_connection(|conn| {
            // Get all existing categories first - only use valid category IDs
            let categories = repository::get_all_categories(conn)?;
            let valid_category_ids: std::collections::HashSet<String> =
                categories.iter().map(|c| c.id.clone()).collect();
            let category_map: std::collections::HashMap<String, String> =
                categories.into_iter().map(|c| (c.id, c.name)).collect();

            // Get all rules (user-defined + default)
            let user_rules = repository::get_category_rules(conn)?;

            // Combine with default rules, user rules take priority
            // Filter out rules that reference non-existent categories
            let mut all_rules: Vec<_> = user_rules
                .into_iter()
                .filter(|r| valid_category_ids.contains(&r.category_id))
                .collect();
            all_rules.extend(
                services::categorizer::get_default_rules()
                    .into_iter()
                    .filter(|r| valid_category_ids.contains(&r.category_id)),
            );

            let categorizer = Categorizer::new(all_rules);

            // Get all uncategorized transactions
            let filter = TransactionFilter::default();
            let transactions = repository::get_transactions(conn, &filter)?;

            let mut categorized_count = 0;
            let mut category_breakdown: std::collections::HashMap<String, usize> =
                std::collections::HashMap::new();

            for tx in &transactions {
                if tx.category_id.is_none() {
                    if let Some(category_id) = categorizer.categorize(tx) {
                        // Double-check the category exists (shouldn't be needed but be safe)
                        if valid_category_ids.contains(&category_id) {
                            // Update the transaction with the category
                            let mut updated_tx = tx.clone();
                            updated_tx.category_id = Some(category_id.clone());

                            // Continue processing even if one update fails
                            if repository::update_transaction(conn, &updated_tx).is_ok() {
                                categorized_count += 1;
                                *category_breakdown.entry(category_id).or_insert(0) += 1;
                            }
                        }
                    }
                }
            }

            let breakdown: Vec<CategoryBreakdown> = category_breakdown
                .into_iter()
                .map(|(id, count)| CategoryBreakdown {
                    category_id: id.clone(),
                    category_name: category_map.get(&id).cloned().unwrap_or_default(),
                    count,
                })
                .collect();

            Ok(AutoCategorizeResult {
                total_categorized: categorized_count,
                breakdown,
            })
        })
}

#[tauri::command]
pub fn auto_categorize_transactions(
    state: State<AppState>,
) -> Result<AutoCategorizeResult, String> {
    with_db(&state, |db| ops_auto_categorize_transactions(db))
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AutoCategorizeResult {
    pub total_categorized: usize,
    pub breakdown: Vec<CategoryBreakdown>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CategoryBreakdown {
    pub category_id: String,
    pub category_name: String,
    pub count: usize,
}

// Batch Categorize Command - allows re-categorizing transactions by keyword
// Also saves the rule for future auto-categorization
/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_batch_categorize_transactions(
    db: &Database,
    keyword: String,
    category_id: String,
    match_uncategorized_only: bool,
    save_rule: Option<bool>,
) -> DbResult<BatchCategorizeResult> {

        db.with_connection(|conn| {
            // Verify the category exists
            let _category = repository::get_category(conn, &category_id)
                .map_err(|_| DatabaseError::Other("Category not found".into()))?;

            // Get all transactions
            let filter = TransactionFilter::default();
            let transactions = repository::get_transactions(conn, &filter)?;

            let keyword_lower = keyword.to_lowercase();
            let mut updated_count = 0;

            for tx in &transactions {
                // Skip if we only want uncategorized and this one has a category
                if match_uncategorized_only && tx.category_id.is_some() {
                    continue;
                }

                // Check if description or payee matches the keyword
                let description_matches = tx.description.to_lowercase().contains(&keyword_lower);
                let payee_matches = tx
                    .payee
                    .as_ref()
                    .map_or(false, |p| p.to_lowercase().contains(&keyword_lower));

                if description_matches || payee_matches {
                    let mut updated_tx = tx.clone();
                    updated_tx.category_id = Some(category_id.clone());

                    if repository::update_transaction(conn, &updated_tx).is_ok() {
                        updated_count += 1;
                    }
                }
            }

            // Save the rule for future auto-categorization if requested (default: true)
            let should_save_rule = save_rule.unwrap_or(true);
            let rule_saved = if should_save_rule && updated_count > 0 {
                repository::create_user_category_rule(conn, &keyword_lower, &category_id).is_ok()
            } else {
                false
            };

            Ok(BatchCategorizeResult {
                total_updated: updated_count,
                keyword: keyword.clone(),
                rule_saved,
            })
        })
}

#[tauri::command]
pub fn batch_categorize_transactions(
    state: State<AppState>,
    keyword: String,
    category_id: String,
    match_uncategorized_only: bool,
    save_rule: Option<bool>,
) -> Result<BatchCategorizeResult, String> {
    with_db(&state, |db| ops_batch_categorize_transactions(db, keyword, category_id, match_uncategorized_only, save_rule))
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BatchCategorizeResult {
    pub total_updated: usize,
    pub keyword: String,
    pub rule_saved: bool,
}

// Category Rules Commands
/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_create_category_rule(
    db: &Database,
    category_id: String,
    pattern: String,
    field: Option<String>,
) -> DbResult<CategoryRule> {

        let rule = CategoryRule::new(
            category_id,
            pattern,
            field.unwrap_or_else(|| "description".to_string()),
        );

        db.with_connection(|conn| {
            repository::create_category_rule(conn, &rule)?;
            Ok(rule)
        })
}

#[tauri::command]
pub fn create_category_rule(
    state: State<AppState>,
    category_id: String,
    pattern: String,
    field: Option<String>,
) -> Result<CategoryRule, String> {
    with_db(&state, |db| ops_create_category_rule(db, category_id, pattern, field))
}

/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_get_category_rules(
    db: &Database,
) -> DbResult<Vec<CategoryRule>> {

        db.with_connection(|conn| repository::get_category_rules(conn))
}

#[tauri::command]
pub fn get_category_rules(state: State<AppState>) -> Result<Vec<CategoryRule>, String> {
    with_db(&state, |db| ops_get_category_rules(db))
}

/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_get_user_category_rules(
    db: &Database,
) -> DbResult<Vec<UserCategoryRule>> {

        db.with_connection(|conn| {
            let rules = repository::get_user_category_rules(conn)?;
            let categories = repository::get_all_categories(conn)?;
            let category_map: std::collections::HashMap<String, String> =
                categories.into_iter().map(|c| (c.id, c.name)).collect();

            Ok(rules
                .into_iter()
                .map(|r| UserCategoryRule {
                    id: r.id,
                    pattern: r.pattern,
                    category_id: r.category_id.clone(),
                    category_name: category_map
                        .get(&r.category_id)
                        .cloned()
                        .unwrap_or_default(),
                    created_at: r.created_at.to_rfc3339(),
                })
                .collect())
        })
}

#[tauri::command]
pub fn get_user_category_rules(state: State<AppState>) -> Result<Vec<UserCategoryRule>, String> {
    with_db(&state, |db| ops_get_user_category_rules(db))
}

/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_delete_user_category_rule(
    db: &Database,
    rule_id: String,
) -> DbResult<bool> {

        db.with_connection(|conn| repository::delete_user_category_rule(conn, &rule_id))
}

#[tauri::command]
pub fn delete_user_category_rule(state: State<AppState>, rule_id: String) -> Result<bool, String> {
    with_db(&state, |db| ops_delete_user_category_rule(db, rule_id))
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct UserCategoryRule {
    pub id: String,
    pub pattern: String,
    pub category_id: String,
    pub category_name: String,
    pub created_at: String,
}

// Notification Commands
/// One implementation, two entry points — the Tauri command below and the
/// boundary handler both call this.
pub(crate) fn ops_get_bill_reminders(
    db: &Database,
    days_ahead: Option<i32>,
) -> DbResult<Vec<services::notifications::BillReminder>> {
    let days = days_ahead.unwrap_or(7);

        db.with_connection(|conn| {
            let recurring = repository::get_all_recurring(conn)?;
            let accounts = repository::get_all_accounts(conn)?;
            let categories = repository::get_all_categories(conn)?;

            let account_map: std::collections::HashMap<String, String> =
                accounts.into_iter().map(|a| (a.id, a.name)).collect();
            let category_map: std::collections::HashMap<String, String> =
                categories.into_iter().map(|c| (c.id, c.name)).collect();

            Ok(services::notifications::get_bill_reminders(
                &recurring,
                &account_map,
                &category_map,
                days,
            ))
        })
}

#[tauri::command]
pub fn get_bill_reminders(
    state: State<AppState>,
    days_ahead: Option<i32>,
) -> Result<Vec<services::notifications::BillReminder>, String> {
    with_db(&state, |db| ops_get_bill_reminders(db, days_ahead))
}

#[tauri::command]
pub fn send_bill_notification(
    app: tauri::AppHandle,
    title: String,
    body: String,
) -> Result<(), String> {
    use tauri_plugin_notification::NotificationExt;

    app.notification()
        .builder()
        .title(&title)
        .body(&body)
        .show()
        .map_err(|e| e.to_string())?;

    Ok(())
}

/// Raise a desktop notification for each bill coming due.
///
/// `only_new` is the scheduler asking: a bill is announced once per due date,
/// however often the check runs or the app is reopened. Pressing Check Now
/// leaves it off and shows everything in the window again, and what it shows
/// counts as announced, so the scheduler does not repeat it.
#[tauri::command]
pub fn check_and_send_notifications(
    state: State<AppState>,
    app: tauri::AppHandle,
    days_before: i32,
    show_amount: bool,
    only_new: Option<bool>,
) -> Result<usize, String> {
    use tauri_plugin_notification::NotificationExt;

    let reminders = with_db(&state, |db| ops_get_bill_reminders(db, Some(days_before)))?;
    let already = if only_new.unwrap_or(false) {
        with_db(&state, |db| db.with_connection(services::notifications::announced))?
    } else {
        Default::default()
    };

    let mut shown = Vec::new();
    for reminder in services::notifications::to_announce(&reminders, days_before, &already) {
        let title = services::notifications::format_notification_title(reminder);
        let body = services::notifications::format_notification_body(reminder, show_amount);

        if app
            .notification()
            .builder()
            .title(&title)
            .body(&body)
            .show()
            .is_ok()
        {
            shown.push(reminder);
        }
    }

    if !shown.is_empty() {
        with_db(&state, |db| {
            db.with_connection(|conn| {
                services::notifications::record_announced(conn, &shown, chrono::Utc::now().date_naive())
            })
        })?;
    }
    Ok(shown.len())
}

// Encryption Commands
//
// Each runs off the main thread: deriving a key from a password takes a
// noticeable fraction of a second by design, and turning encryption on or off
// rewrites the whole budget file.
#[tauri::command]
pub fn get_encryption_status(state: State<AppState>) -> services::encryption::EncryptionStatus {
    state.encryption_status()
}

#[tauri::command]
pub async fn enable_encryption(app: tauri::AppHandle, password: String) -> Result<(), String> {
    multiuser::off_main_thread(app, move |state| state.enable_encryption(&password)).await
}

#[tauri::command]
pub async fn disable_encryption(app: tauri::AppHandle, password: String) -> Result<(), String> {
    multiuser::off_main_thread(app, move |state| state.disable_encryption(&password)).await
}

/// Returns a sentence to show the person before carrying on, if any.
#[tauri::command]
pub async fn unlock_encryption(app: tauri::AppHandle, password: String) -> Result<Option<String>, String> {
    multiuser::off_main_thread(app, move |state| state.unlock(&password)).await
}

#[tauri::command]
pub async fn lock_encryption(app: tauri::AppHandle) -> Result<(), String> {
    multiuser::off_main_thread(app, |state| state.lock_budget()).await
}

#[tauri::command]
pub async fn change_encryption_password(
    app: tauri::AppHandle,
    old_password: String,
    new_password: String,
) -> Result<(), String> {
    multiuser::off_main_thread(app, move |state| {
        state.change_encryption_password(&old_password, &new_password)
    })
    .await
}

// Backup Commands
//
// `password` is optional: given, the file is encrypted with it; left out, the
// file is plain JSON that anyone holding it can read, which Settings says
// before the person exports.
#[tauri::command]
pub fn export_backup(
    state: State<AppState>,
    path: String,
    password: Option<String>,
) -> Result<services::backup::BackupMetadata, String> {
    let path_buf = validate_write_path(&path)?;

    with_db_str(&state, |db| {
        services::backup::export_backup_to_file_with_password(db, &path_buf, password.as_deref())
            .map_err(|e| e.to_string())
    })
}

/// Restore a backup file. Returns what was actually added and skipped.
#[tauri::command]
pub fn import_backup(
    state: State<AppState>,
    path: String,
    password: Option<String>,
) -> Result<services::backup::RestoreReport, String> {
    let path_buf = validate_path(&path)?;

    with_db_str(&state, |db| {
        services::backup::import_backup_from_file_with_password(db, &path_buf, password.as_deref())
            .map_err(|e| e.to_string())
    })
}

/// What restoring a backup file would do, so the person can confirm knowing
/// whether it will make an exact copy or add to what is already here.
/// Nothing is changed.
#[tauri::command]
pub fn preview_backup_import(
    state: State<AppState>,
    path: String,
    password: Option<String>,
) -> Result<services::backup::RestoreReport, String> {
    let path_buf = validate_path(&path)?;

    with_db_str(&state, |db| {
        services::backup::preview_import_from_file(db, &path_buf, password.as_deref())
            .map_err(|e| e.to_string())
    })
}

/// Whether a backup file is password-protected, and what an unprotected one
/// holds. Reads no password and changes nothing.
#[tauri::command]
pub fn get_backup_info(path: String) -> Result<services::backup::BackupFileInfo, String> {
    let path_buf = validate_path(&path)?;
    services::backup::inspect_backup_file(&path_buf).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_default_backup_path() -> String {
    services::backup::get_default_backup_path()
        .to_string_lossy()
        .to_string()
}

// App Settings Commands (secure storage for sensitive config like SimpleFIN)

/// Bank sync keeps its settings, and on a computer without a keychain its
/// access URL, in the same table. Those go through the SimpleFIN commands only,
/// so the window cannot read the credential back by asking for it by name.
fn refuse_bank_sync_key(key: &str) -> Result<(), String> {
    if key.starts_with(services::simplefin::SETTINGS_PREFIX) {
        return Err("Bank sync settings can only be changed from the Bank Sync section of Settings.".to_string());
    }
    Ok(())
}

#[tauri::command]
pub fn get_setting(state: State<AppState>, key: String) -> Result<Option<String>, String> {
    refuse_bank_sync_key(&key)?;
    with_db(&state, |db| {
        db.with_connection(|conn| repository::get_setting(conn, &key))
    })
}

#[tauri::command]
pub fn set_setting(state: State<AppState>, key: String, value: String) -> Result<(), String> {
    refuse_bank_sync_key(&key)?;
    with_db(&state, |db| {
        db.with_connection(|conn| repository::set_setting(conn, &key, &value))
    })
}

#[tauri::command]
pub fn delete_setting(state: State<AppState>, key: String) -> Result<(), String> {
    refuse_bank_sync_key(&key)?;
    with_db(&state, |db| {
        db.with_connection(|conn| repository::delete_setting(conn, &key))
    })
}
