//! Encryption protects the budget file itself, and every way of stopping
//! partway through changing it leaves a budget that opens.
//!
//! Drives a populated budget on disk through the real `AppState`: turning
//! encryption on, restarting, a wrong password, unlocking, changing the
//! password, locking and turning encryption off — then each state the files
//! can be left in when the computer stops in the middle of a change.
//!
//! A known synthetic transaction is written throughout, and the database file,
//! its write-ahead log and its shared-memory file are searched for its bytes:
//! they must be found while encryption is off (which proves the search can see
//! them) and never while it is on.
//!
//! Kept in its own file so it runs in its own process: it sets
//! `INDIBUDGET_DATA_DIR`, and environment variables are process-wide. The tests
//! in this file take turns for the same reason.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use indibudget_lib::boundary::{BoundaryError, Response};
use indibudget_lib::commands::multiuser::{self, invoke_on};
use indibudget_lib::commands::{AppState, InitError, LOCKED_SENTENCE, WRONG_PASSWORD_SENTENCE};
use indibudget_lib::database::cipher::{self, FileKind};
use indibudget_lib::database::{repository, Database};
use indibudget_lib::models::AccountType;
use indibudget_lib::services::encryption::EncryptionService;
use serde_json::{json, Value};

const NEEDLE: &str = "ZEBRA-SYNTHETIC-4471";
const GOOD: &str = "Corr3ctHorse";
const GOOD2: &str = "B4tteryStaple";

static ENV: Mutex<()> = Mutex::new(());

/// A scratch budget folder, with `INDIBUDGET_DATA_DIR` pointed at it.
struct Scratch {
    dir: PathBuf,
    _env: std::sync::MutexGuard<'static, ()>,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let env = ENV.lock().unwrap_or_else(|p| p.into_inner());
        let dir = std::env::temp_dir().join(format!("indibudget-at-rest-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("INDIBUDGET_DATA_DIR", &dir);
        Scratch { dir, _env: env }
    }

    fn db_path(&self) -> PathBuf {
        self.dir.join("indibudget.db")
    }

    fn file(&self, suffix: &str) -> PathBuf {
        cipher::beside(&self.db_path(), suffix)
    }

    /// Which of the database, `-wal` and `-shm` hold the needle's bytes.
    fn files_holding_needle(&self) -> Vec<String> {
        ["", "-wal", "-shm"]
            .iter()
            .filter(|suffix| {
                std::fs::read(self.file(suffix))
                    .map(|bytes| bytes.windows(NEEDLE.len()).any(|w| w == NEEDLE.as_bytes()))
                    .unwrap_or(false)
            })
            .map(|suffix| format!("indibudget.db{suffix}"))
            .collect()
    }

    fn config(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.dir.join("encryption.json")).unwrap()).unwrap()
    }

    fn write_config(&self, config: &Value) {
        std::fs::write(self.dir.join("encryption.json"), serde_json::to_string_pretty(config).unwrap()).unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Start indiBudget, as the window does.
fn start() -> (AppState, bool) {
    let state = AppState::new();
    let startup = state.init_database().expect("startup");
    (state, startup.locked)
}

fn start_unlocked() -> AppState {
    let (state, locked) = start();
    assert!(!locked, "expected the budget to open without a password");
    state
}

fn start_locked() -> AppState {
    let (state, locked) = start();
    assert!(locked, "expected the budget to wait for its password");
    state
}

fn db(state: &AppState) -> std::sync::Arc<Database> {
    state.open_db().expect("the budget is open")
}

/// A budget with an account, a few dozen ordinary transactions and the needle.
fn populate(state: &AppState) {
    let db = db(state);
    let account = common::new_account(&db, "Everyday", AccountType::Checking, "1000.00");
    for i in 0..40 {
        common::add_expense(&db, &account, "12.50", "2026-11-01", &format!("Groceries {i}"), None);
    }
    common::add_expense(&db, &account, "44.71", "2026-11-02", NEEDLE, None);
    db.checkpoint();
}

fn transaction_count(state: &AppState) -> usize {
    common::all_transactions(&db(state)).len()
}

fn needle_rows(state: &AppState) -> usize {
    common::all_transactions(&db(state))
        .iter()
        .filter(|t| t.description.contains(NEEDLE))
        .count()
}

fn assert_refused_as_locked(state: &AppState) {
    match invoke_on(state, "get_accounts".into(), json!(null)).expect("answered") {
        Response::Err {
            error: BoundaryError::Locked,
            sentence,
        } => assert_eq!(sentence, LOCKED_SENTENCE),
        other => panic!("a locked budget answered: {other:?}"),
    }
    assert_eq!(state.open_db().err().as_deref(), Some(LOCKED_SENTENCE));
}

fn assert_no_leftovers(scratch: &Scratch) {
    for suffix in [cipher::CONVERTING, cipher::ORIGINAL] {
        assert!(!scratch.file(suffix).exists(), "{suffix} was left behind");
    }
}

#[test]
fn a_populated_budget_through_its_whole_encrypted_life() {
    let scratch = Scratch::new("life");

    // Off: the search can see the needle, so its silence later means something.
    let state = start_unlocked();
    populate(&state);
    assert!(!scratch.files_holding_needle().is_empty(), "the test cannot see the needle at all");
    let before = transaction_count(&state);

    // On.
    state.enable_encryption(GOOD).expect("encryption turns on");
    assert_eq!(cipher::file_kind(&scratch.db_path()).unwrap(), FileKind::Encrypted);
    assert_eq!(scratch.files_holding_needle(), Vec::<String>::new());
    assert_no_leftovers(&scratch);
    assert_eq!(transaction_count(&state), before);
    assert_eq!(needle_rows(&state), 1);
    let config = scratch.config();
    assert_eq!(config["enabled"], json!(true));
    assert!(config.get("pending").is_none(), "{config}");
    let status = state.encryption_status();
    assert!(status.enabled && status.unlocked && !status.needs_upgrade);

    // A further write while unlocked lands in the write-ahead log, which must
    // be encrypted too.
    {
        let db = db(&state);
        let account = db.with_connection(repository::get_all_accounts).unwrap()[0].id.clone();
        common::add_expense(&db, &account, "1.00", "2026-11-03", &format!("{NEEDLE} again"), None);
    }
    let wal = std::fs::metadata(scratch.file("-wal")).map(|m| m.len()).unwrap_or(0);
    assert!(wal > 0, "the write should be sitting in the write-ahead log");
    assert_eq!(scratch.files_holding_needle(), Vec::<String>::new());

    // Ordinary screens still work through the one door.
    assert!(invoke_on(&state, "get_accounts".into(), json!(null)).unwrap().is_ok());

    // Restart: locked, and everything refused in words.
    drop(state);
    assert_eq!(scratch.files_holding_needle(), Vec::<String>::new());
    let state = start_locked();
    let status = state.encryption_status();
    assert!(status.enabled && !status.unlocked && !status.needs_upgrade);
    assert_refused_as_locked(&state);

    // Wrong password: a plain sentence, and still locked.
    assert_eq!(state.unlock("Wr0ngPassword").unwrap_err(), WRONG_PASSWORD_SENTENCE);
    assert_refused_as_locked(&state);

    // Right password.
    assert_eq!(state.unlock(GOOD).unwrap(), None);
    assert_eq!(transaction_count(&state), before + 1);
    assert_eq!(needle_rows(&state), 2);

    // Change the password; the old one stops working after a restart.
    assert!(state.change_encryption_password("Wr0ngPassword", GOOD2).is_err());
    state.change_encryption_password(GOOD, GOOD2).expect("password changes");
    assert_eq!(scratch.files_holding_needle(), Vec::<String>::new());
    assert_eq!(transaction_count(&state), before + 1);
    drop(state);
    let state = start_locked();
    assert_eq!(state.unlock(GOOD).unwrap_err(), WRONG_PASSWORD_SENTENCE);
    state.unlock(GOOD2).expect("the new password opens it");
    assert_eq!(transaction_count(&state), before + 1);

    // Lock: closed, the key forgotten, everything refused — and the budget
    // still claimed by this window, so another cannot open it meanwhile.
    state.lock_budget().expect("locks");
    assert_refused_as_locked(&state);
    assert!(!state.encryption_status().unlocked);
    assert!(!scratch.file("-wal").exists(), "closing should have emptied the write-ahead log");
    assert_eq!(scratch.files_holding_needle(), Vec::<String>::new());
    let second_window = AppState::new();
    assert!(matches!(second_window.init_database(), Err(InitError::Refused { .. })));
    drop(second_window);
    state.unlock(GOOD2).expect("unlocks again");
    assert_eq!(needle_rows(&state), 2);

    // Off: a wrong password changes nothing; the right one leaves a plain file.
    assert_eq!(state.disable_encryption("Wr0ngPassword").unwrap_err(), WRONG_PASSWORD_SENTENCE);
    assert_eq!(cipher::file_kind(&scratch.db_path()).unwrap(), FileKind::Encrypted);
    assert!(scratch.config().get("pending").is_none());
    state.disable_encryption(GOOD2).expect("encryption turns off");
    assert_eq!(cipher::file_kind(&scratch.db_path()).unwrap(), FileKind::Plain);
    assert_no_leftovers(&scratch);
    assert!(!scratch.files_holding_needle().is_empty(), "the plain file should show the needle again");
    assert_eq!(scratch.config()["enabled"], json!(false));
    drop(state);

    let state = start_unlocked();
    assert_eq!(transaction_count(&state), before + 1);
    assert!(!state.encryption_status().enabled);
}

#[test]
fn locking_stops_hosting_and_converting_waits_for_hosting_to_stop() {
    let scratch = Scratch::new("hosting");
    let state = start_unlocked();
    populate(&state);

    let port = 41000 + (std::process::id() % 2000) as u16;
    if multiuser::start_hosting_on(&state, Some(port)).is_err() {
        // No network to listen on here; the rest is covered elsewhere.
        return;
    }
    let refused = state.enable_encryption(GOOD).unwrap_err();
    assert!(refused.contains("Stop hosting"), "{refused}");
    assert_eq!(cipher::file_kind(&scratch.db_path()).unwrap(), FileKind::Plain);
    assert!(!state.encryption_status().enabled);

    multiuser::stop_hosting_on(&state);
    state.enable_encryption(GOOD).unwrap();
    multiuser::start_hosting_on(&state, Some(port)).expect("hosts again");

    state.lock_budget().expect("locks while hosting");
    assert!(!multiuser::status_of(&state).hosting, "locking must stop hosting");
    assert_refused_as_locked(&state);
    state.unlock(GOOD).unwrap();
    assert_eq!(needle_rows(&state), 1);
}

/// A plain budget with the needle in it, closed.
fn plain_budget(scratch: &Scratch) -> usize {
    let state = start_unlocked();
    populate(&state);
    let count = transaction_count(&state);
    drop(state);
    assert_eq!(cipher::file_kind(&scratch.db_path()).unwrap(), FileKind::Plain);
    count
}

/// An encrypted budget with the needle in it, closed. Returns its plain
/// original's bytes as well, from before it was encrypted.
fn encrypted_budget(scratch: &Scratch) -> (usize, Vec<u8>) {
    let count = plain_budget(scratch);
    let plain = std::fs::read(scratch.db_path()).unwrap();
    let state = start_unlocked();
    state.enable_encryption(GOOD).unwrap();
    drop(state);
    (count, plain)
}

#[test]
fn stopped_while_writing_the_encrypted_copy() {
    let scratch = Scratch::new("partial-copy");
    let count = plain_budget(&scratch);
    // The new key had been recorded, and half a copy written.
    EncryptionService::new(scratch.dir.clone()).unwrap().begin_enable(GOOD).unwrap();
    std::fs::write(scratch.file(cipher::CONVERTING), b"half a copy").unwrap();
    std::fs::write(scratch.file(&format!("{}-journal", cipher::CONVERTING)), b"x").unwrap();

    let state = start_unlocked();
    assert!(!scratch.file(cipher::CONVERTING).exists());
    assert!(!scratch.file(&format!("{}-journal", cipher::CONVERTING)).exists());
    assert_eq!(transaction_count(&state), count);
    assert!(scratch.config().get("pending").is_none(), "the abandoned key should be forgotten");
    assert!(!state.encryption_status().enabled);
}

#[test]
fn stopped_after_setting_the_original_aside_but_before_the_copy_took_its_place() {
    let scratch = Scratch::new("between-renames");
    let (count, plain) = encrypted_budget(&scratch);

    // Rebuild the moment between renames: the checked copy still under its
    // temporary name, the original set aside, the new key only pending.
    std::fs::rename(scratch.db_path(), scratch.file(cipher::CONVERTING)).unwrap();
    std::fs::write(scratch.file(cipher::ORIGINAL), &plain).unwrap();
    let mut config = scratch.config();
    config["pending"] = json!({
        "kind": "enable",
        "salt": config["salt"].take(),
        "verification_hash": config["verification_hash"].take(),
    });
    config["enabled"] = json!(false);
    scratch.write_config(&config);

    let state = start_locked();
    assert_eq!(cipher::file_kind(&scratch.db_path()).unwrap(), FileKind::Encrypted);
    assert!(scratch.file(cipher::ORIGINAL).exists(), "kept until the budget has opened");
    assert_eq!(state.unlock(GOOD).unwrap(), None);
    assert_no_leftovers(&scratch);
    assert_eq!(transaction_count(&state), count);
    assert_eq!(scratch.config()["enabled"], json!(true));
    assert!(scratch.config().get("pending").is_none());
    assert_eq!(scratch.files_holding_needle(), Vec::<String>::new());
}

#[test]
fn stopped_after_the_swap_but_before_the_setting_was_saved() {
    let scratch = Scratch::new("after-swap");
    let (count, plain) = encrypted_budget(&scratch);
    std::fs::write(scratch.file(cipher::ORIGINAL), &plain).unwrap();
    let mut config = scratch.config();
    config["pending"] = json!({
        "kind": "enable",
        "salt": config["salt"].take(),
        "verification_hash": config["verification_hash"].take(),
    });
    config["enabled"] = json!(false);
    scratch.write_config(&config);

    let state = start_locked();
    assert_eq!(state.unlock("Wr0ngPassword").unwrap_err(), WRONG_PASSWORD_SENTENCE);
    assert!(scratch.file(cipher::ORIGINAL).exists(), "a wrong password removes nothing");
    state.unlock(GOOD).unwrap();
    assert_no_leftovers(&scratch);
    assert_eq!(transaction_count(&state), count);
    assert_eq!(scratch.config()["enabled"], json!(true));
}

#[test]
fn the_budget_file_missing_with_only_the_original_left() {
    let scratch = Scratch::new("only-original");
    let count = plain_budget(&scratch);
    EncryptionService::new(scratch.dir.clone()).unwrap().begin_enable(GOOD).unwrap();
    std::fs::rename(scratch.db_path(), scratch.file(cipher::ORIGINAL)).unwrap();

    let state = start_unlocked();
    assert_no_leftovers(&scratch);
    assert_eq!(transaction_count(&state), count);
    assert!(!state.encryption_status().enabled);
}

#[test]
fn stopped_while_turning_encryption_off_after_the_swap() {
    let scratch = Scratch::new("disable-swap");
    let (count, plain) = encrypted_budget(&scratch);
    // The plain copy in place, the encrypted original set aside, the setting
    // still on with turning off pending.
    std::fs::rename(scratch.db_path(), scratch.file(cipher::ORIGINAL)).unwrap();
    std::fs::write(scratch.db_path(), &plain).unwrap();
    let mut config = scratch.config();
    config["pending"] = json!({ "kind": "disable" });
    scratch.write_config(&config);

    let state = start_unlocked();
    assert_no_leftovers(&scratch);
    assert_eq!(transaction_count(&state), count);
    assert_eq!(scratch.config()["enabled"], json!(false));
}

#[test]
fn stopped_while_turning_encryption_off_before_the_swap() {
    let scratch = Scratch::new("disable-copy");
    let (count, _) = encrypted_budget(&scratch);
    let mut config = scratch.config();
    config["pending"] = json!({ "kind": "disable" });
    scratch.write_config(&config);
    std::fs::write(scratch.file(cipher::CONVERTING), b"half a plain copy").unwrap();

    let state = start_locked();
    state.unlock(GOOD).unwrap();
    assert_no_leftovers(&scratch);
    assert_eq!(transaction_count(&state), count);
    assert_eq!(scratch.config()["enabled"], json!(true));
    assert!(scratch.config().get("pending").is_none());
    assert_eq!(cipher::file_kind(&scratch.db_path()).unwrap(), FileKind::Encrypted);
}

#[test]
fn stopped_while_changing_the_password_before_the_file_was_rekeyed() {
    let scratch = Scratch::new("change-before");
    let (count, _) = encrypted_budget(&scratch);
    // The new key recorded as pending; the file still under the old one.
    EncryptionService::new(scratch.dir.clone()).unwrap().begin_change(GOOD, GOOD2).unwrap();

    let state = start_locked();
    assert_eq!(state.unlock(GOOD2).unwrap_err(), WRONG_PASSWORD_SENTENCE);
    state.unlock(GOOD).expect("the old password still opens it");
    assert_eq!(transaction_count(&state), count);
    assert!(scratch.config().get("pending").is_none(), "the unused new key is forgotten");
}

#[test]
fn stopped_while_changing_the_password_after_the_file_was_rekeyed() {
    let scratch = Scratch::new("change-after");
    let (count, _) = encrypted_budget(&scratch);
    let old_config = scratch.config();
    {
        let state = start_locked();
        state.unlock(GOOD).unwrap();
        state.change_encryption_password(GOOD, GOOD2).unwrap();
    }
    // The file under the new key, but the settings as they were just before
    // the new key was confirmed: the old one current, the new one pending.
    let new_config = scratch.config();
    let mut config = old_config;
    config["pending"] = json!({
        "kind": "change_password",
        "salt": new_config["salt"],
        "verification_hash": new_config["verification_hash"],
    });
    scratch.write_config(&config);

    let state = start_locked();
    assert_eq!(state.unlock(GOOD).unwrap_err(), WRONG_PASSWORD_SENTENCE);
    state.unlock(GOOD2).expect("the new password opens it");
    assert_eq!(transaction_count(&state), count);
    assert_eq!(scratch.config()["salt"], new_config["salt"]);
    assert!(scratch.config().get("pending").is_none());
}

/// Encryption "turned on" in a version that only saved a password check and
/// never encrypted the file.
#[test]
fn a_budget_from_before_encryption_was_real_is_encrypted_at_its_next_unlock() {
    let scratch = Scratch::new("legacy");
    let count = plain_budget(&scratch);
    {
        let mut svc = EncryptionService::new(scratch.dir.clone()).unwrap();
        let key = svc.begin_enable(GOOD).unwrap();
        svc.commit_pending(key).unwrap();
    }
    assert!(!scratch.files_holding_needle().is_empty());

    let state = start_locked();
    let status = state.encryption_status();
    assert!(status.enabled && !status.unlocked && status.needs_upgrade);
    assert_refused_as_locked(&state);
    assert_eq!(state.unlock("Wr0ngPassword").unwrap_err(), WRONG_PASSWORD_SENTENCE);

    let notice = state.unlock(GOOD).unwrap().expect("a word about what changed");
    assert!(notice.contains("now encrypted"), "{notice}");
    assert_eq!(cipher::file_kind(&scratch.db_path()).unwrap(), FileKind::Encrypted);
    assert_eq!(scratch.files_holding_needle(), Vec::<String>::new());
    assert_no_leftovers(&scratch);
    assert_eq!(transaction_count(&state), count);
    drop(state);

    let state = start_locked();
    assert!(!state.encryption_status().needs_upgrade);
    assert_eq!(state.unlock(GOOD).unwrap(), None);
    assert_eq!(transaction_count(&state), count);
}

#[test]
fn an_encrypted_budget_without_its_settings_says_what_is_missing() {
    let scratch = Scratch::new("no-config");
    encrypted_budget(&scratch);
    std::fs::remove_file(scratch.dir.join("encryption.json")).unwrap();

    let state = AppState::new();
    match state.init_database() {
        Err(InitError::Failed { message }) => assert!(message.contains("encryption.json"), "{message}"),
        other => panic!("expected a failure naming the settings file, got {other:?}"),
    }
    assert!(Path::new(&scratch.db_path()).exists(), "the budget must be left alone");
}
