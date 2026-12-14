//! Bank sync: matching by the bank's own IDs, holding look-alikes for review,
//! all-or-nothing batches, and the access URL's journey into the keychain.
//!
//! The keychain here is the in-memory stand-in, so these never touch the
//! keychain of whoever runs them. SimpleFIN itself is not contacted: batches
//! are built as the JSON SimpleFIN sends. The HTTP side is covered by the unit
//! tests in `services::simplefin`, against a server on this machine.

mod common;

use chrono::{Duration, Utc};
use common::*;
use indibudget_lib::database::{migrations, repository, Database};
use indibudget_lib::models::*;
use indibudget_lib::net::credentials;
use indibudget_lib::services::simplefin::{self, AccountMapping, CredentialStorage, SfResponse, SyncInterval};

const ACCESS_URL: &str = "https://user:secret@beta-bridge.simplefin.org/simplefin";

fn posted(on: &str) -> i64 {
    date(on).and_hms_opt(12, 0, 0).unwrap().and_utc().timestamp()
}

/// One SimpleFIN account, `SF-1`, carrying these transactions.
fn batch(transactions: &[(Option<&str>, &str, &str, &str)]) -> SfResponse {
    let txs: Vec<serde_json::Value> = transactions
        .iter()
        .map(|(id, amount, description, on)| {
            let mut tx = serde_json::json!({
                "posted": posted(on),
                "amount": amount,
                "description": description,
            });
            if let Some(id) = id {
                tx["id"] = serde_json::json!(id);
            }
            tx
        })
        .collect();
    serde_json::from_value(serde_json::json!({
        "errors": [],
        "accounts": [{
            "id": "SF-1",
            "name": "Everyday Checking",
            "currency": "USD",
            "balance": "100.00",
            "org": { "name": "Test Bank" },
            "transactions": txs,
        }]
    }))
    .unwrap()
}

/// A connected budget with `SF-1` mapped to a new Checking account.
fn connected() -> (Database, String) {
    credentials::use_memory_store_for_tests();
    let db = db();
    let account = new_account(&db, "Checking", AccountType::Checking, "0.00");
    db.with_connection(|conn| {
        let mut config = simplefin::load_config(conn)?;
        simplefin::store_credential(conn, &mut config, ACCESS_URL)?;
        simplefin::remember_accounts(conn, &batch(&[]).accounts)?;
        simplefin::save_preferences(
            conn,
            true,
            SyncInterval::Daily,
            &[AccountMapping {
                simplefin_account_id: "SF-1".into(),
                simplefin_account_name: "Everyday Checking".into(),
                simplefin_institution: "Test Bank".into(),
                indibudget_account_id: Some(account.clone()),
            }],
        )?;
        Ok(())
    })
    .unwrap();
    (db, account)
}

fn import(db: &Database, response: &SfResponse) -> simplefin::SyncReport {
    db.with_connection(|conn| simplefin::import_batch(conn, response, Utc::now()))
        .expect("import should succeed")
}

#[test]
fn identical_purchases_with_distinct_ids_are_all_kept_and_never_doubled() {
    let (db, account) = connected();
    let response = batch(&[
        (Some("TX-1"), "-4.50", "COFFEE ROASTERS", "2026-12-01"),
        (Some("TX-2"), "-4.50", "COFFEE ROASTERS", "2026-12-01"),
        (Some("TX-3"), "4.50", "COFFEE ROASTERS", "2026-12-01"),
    ]);

    let first = import(&db, &response);
    assert_eq!(first.imported, 3, "{first:?}");
    assert!(first.needs_review.is_empty());

    let second = import(&db, &response);
    assert_eq!(second.imported, 0);
    assert_eq!(second.skipped_duplicates, 3);

    let rows = all_transactions(&db);
    assert_eq!(rows.len(), 3, "three rows after both runs");
    let mut ids: Vec<_> = rows.iter().filter_map(|t| t.provider_transaction_id.clone()).collect();
    ids.sort();
    assert_eq!(ids, ["simplefin:TX-1", "simplefin:TX-2", "simplefin:TX-3"]);
    assert_eq!(rows.iter().filter(|t| t.transaction_type == TransactionType::Income).count(), 1);
    assert_eq!(get_balance(&db, &account), dec("-4.50"));
}

#[test]
fn the_same_bank_id_in_two_accounts_is_two_transactions() {
    let (db, _) = connected();
    let savings = new_account(&db, "Savings", AccountType::Savings, "0.00");
    let other = Transaction {
        provider_transaction_id: Some("simplefin:TX-1".into()),
        ..Transaction::new(savings, TransactionType::Expense, dec("1.00"), date("2026-12-01"), "X".into())
    };
    db.with_connection(|conn| repository::create_transaction(conn, &other)).unwrap();

    let report = import(&db, &batch(&[(Some("TX-1"), "-1.00", "X", "2026-12-01")]));
    assert_eq!(report.imported, 1, "uniqueness is per account");
}

#[test]
fn a_new_id_resembling_a_hand_entered_row_is_held_for_review() {
    let (db, account) = connected();
    add_expense(&db, &account, "40.00", "2026-12-02", "Grocer", None);
    let response = batch(&[(Some("TX-9"), "-40.00", "GROCER", "2026-12-02")]);

    let report = import(&db, &response);
    assert_eq!(report.imported, 0);
    assert_eq!(report.needs_review.len(), 1);
    let held = &report.needs_review[0];
    assert!(held.has_provider_id);
    assert_eq!(held.matched_description.as_deref(), Some("Grocer"));
    assert_eq!(all_transactions(&db).len(), 1, "nothing imported silently");

    // Asked again, it is still the one review, not two.
    let again = import(&db, &response);
    assert_eq!(again.needs_review.len(), 1);
    assert_eq!(again.needs_review[0].id, held.id);

    // Imported after all: the next sync recognises it by its ID.
    db.with_connection(|conn| simplefin::resolve_review(conn, &held.id, true)).unwrap();
    assert_eq!(all_transactions(&db).len(), 2);
    let after = import(&db, &response);
    assert_eq!(after.skipped_duplicates, 1);
    assert!(after.needs_review.is_empty());
    assert_eq!(all_transactions(&db).len(), 2);
}

#[test]
fn a_row_without_an_id_matching_an_existing_row_is_flagged_not_dropped() {
    let (db, _) = connected();
    let first = import(&db, &batch(&[(Some("TX-1"), "-12.00", "Cinema", "2026-12-03")]));
    assert_eq!(first.imported, 1);

    let response = batch(&[
        (None, "-12.00", "cinema", "2026-12-03"),
        (None, "-7.00", "Parking", "2026-12-03"),
    ]);
    let report = import(&db, &response);
    assert_eq!(report.imported, 1, "the unmatched row without an ID is imported");
    assert_eq!(report.needs_review.len(), 1);
    assert!(!report.needs_review[0].has_provider_id);

    // Dismissed, it is not asked about again — and the Parking row, having no
    // ID and now matching itself, is held rather than doubled.
    let held = report.needs_review[0].id.clone();
    db.with_connection(|conn| simplefin::resolve_review(conn, &held, false)).unwrap();
    let again = import(&db, &response);
    assert_eq!(again.imported, 0);
    assert_eq!(again.needs_review.len(), 1);
    assert_eq!(again.needs_review[0].description, "Parking");
    assert_eq!(all_transactions(&db).len(), 2);
}

#[test]
fn a_batch_is_all_or_nothing_and_a_failure_keeps_the_sync_due() {
    let (db, _) = connected();
    db.with_connection(|conn| {
        conn.execute_batch(
            "CREATE TRIGGER refuse_boom BEFORE INSERT ON transactions
             WHEN NEW.description = 'BOOM' BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )?;
        Ok(())
    })
    .unwrap();

    let response = batch(&[
        (Some("TX-1"), "-1.00", "Fine", "2026-12-04"),
        (Some("TX-2"), "-2.00", "BOOM", "2026-12-04"),
    ]);
    let result = db.with_connection(|conn| simplefin::import_batch(conn, &response, Utc::now()));
    assert!(result.is_err());
    assert!(all_transactions(&db).is_empty(), "the first row must roll back with the second");

    let config = db.with_connection(simplefin::load_config).unwrap();
    assert_eq!(config.last_sync, None, "a failed sync must not count as a sync");
    assert!(config.sync_due(Utc::now()));
}

#[test]
fn pending_and_unmapped_transactions_are_left_alone() {
    let (db, _) = connected();
    let mut response = batch(&[(Some("TX-1"), "-1.00", "Fine", "2026-12-04")]);
    response.accounts[0].transactions[0].pending = true;
    let mut unmapped = batch(&[(Some("TX-5"), "-1.00", "Elsewhere", "2026-12-04")]).accounts.remove(0);
    unmapped.id = "SF-2".into();
    response.accounts.push(unmapped);

    let report = import(&db, &response);
    assert_eq!(report.imported, 0);
    assert_eq!(report.skipped_pending, 1);
    assert!(all_transactions(&db).is_empty());
    // The new account is offered for mapping, the old mapping kept.
    let config = db.with_connection(simplefin::load_config).unwrap();
    assert_eq!(config.account_mappings.len(), 2);
    assert!(config.account_mappings[0].indibudget_account_id.is_some());
    assert!(config.account_mappings[1].indibudget_account_id.is_none());
}

#[test]
fn a_successful_sync_moves_last_sync_and_clears_the_error() {
    let (db, _) = connected();
    db.with_connection(|conn| simplefin::record_failure(conn, "Offline.", Utc::now())).unwrap();
    let status = db.with_connection(simplefin::status).unwrap();
    assert_eq!(status.last_error.as_deref(), Some("Offline."));
    assert_eq!(status.last_sync, None);

    import(&db, &batch(&[]));
    let config = db.with_connection(simplefin::load_config).unwrap();
    assert!(config.last_error.is_none());
    assert!(!config.sync_due(Utc::now()));
    assert!(config.sync_due(Utc::now() + Duration::hours(25)));
}

#[test]
fn an_access_url_left_in_the_settings_moves_to_the_keychain() {
    credentials::use_memory_store_for_tests();
    let db = db();
    let legacy = serde_json::json!({
        "accessUrl": ACCESS_URL,
        "lastSync": "2026-12-01T09:00:00Z",
        "autoSync": true,
        "syncInterval": "weekly",
        "accountMappings": [],
    });
    db.with_connection(|conn| repository::set_setting(conn, simplefin::CONFIG_KEY, &legacy.to_string()))
        .unwrap();

    let status = db.with_connection(simplefin::status).unwrap();
    assert!(status.connected);
    assert_eq!(status.credential_storage, Some(CredentialStorage::Keychain));
    assert_eq!(status.sync_interval, SyncInterval::Weekly);
    assert_eq!(status.last_sync.as_deref(), Some("2026-12-01T09:00:00Z"));

    let raw = db
        .with_connection(|conn| repository::get_setting(conn, simplefin::CONFIG_KEY))
        .unwrap()
        .unwrap();
    assert!(!raw.contains("accessUrl") && !raw.contains("secret"), "{raw}");
    let fallback = db
        .with_connection(|conn| repository::get_setting(conn, simplefin::FALLBACK_SECRET_KEY))
        .unwrap();
    assert_eq!(fallback, None, "with a keychain, the database keeps no copy");

    let mut config = db.with_connection(simplefin::load_config).unwrap();
    let url = db.with_connection(|conn| simplefin::load_credential(conn, &mut config)).unwrap();
    assert_eq!(url.as_deref(), Some(ACCESS_URL));
}

#[test]
fn disconnecting_removes_the_credential_everywhere() {
    let (db, _) = connected();
    let config = db.with_connection(simplefin::load_config).unwrap();
    let slot = config.credential_slot.clone().unwrap();
    assert_eq!(credentials::load(&format!("simplefin-{slot}")).as_deref(), Some(ACCESS_URL));
    // A stray database copy, as left by a computer that had no keychain.
    db.with_connection(|conn| repository::set_setting(conn, simplefin::FALLBACK_SECRET_KEY, ACCESS_URL))
        .unwrap();

    let after = db.with_connection(simplefin::disconnect).unwrap();
    assert!(!after.is_connected());
    assert_eq!(credentials::load(&format!("simplefin-{slot}")), None);
    let fallback = db
        .with_connection(|conn| repository::get_setting(conn, simplefin::FALLBACK_SECRET_KEY))
        .unwrap();
    assert_eq!(fallback, None);
    let mut config = db.with_connection(simplefin::load_config).unwrap();
    assert_eq!(db.with_connection(|conn| simplefin::load_credential(conn, &mut config)).unwrap(), None);
}

#[test]
fn migration_014_gives_old_imports_their_ids_from_the_notes() {
    let db = db();
    let account = new_account(&db, "Checking", AccountType::Checking, "0.00");
    // Undo 014 so it can be applied over rows written the old way.
    db.with_connection(|conn| {
        conn.execute_batch(
            "DROP INDEX idx_transactions_provider_id;
             DROP TABLE import_review;
             ALTER TABLE transactions DROP COLUMN provider_transaction_id;
             DELETE FROM schema_version WHERE version = 14;",
        )?;
        Ok(())
    })
    .unwrap();
    let old = |notes: &str, description: &str| {
        let id = uuid::Uuid::new_v4().to_string();
        db.with_connection(|conn| {
            conn.execute(
                "INSERT INTO transactions (id, account_id, transaction_type, amount, date, description, notes,
                 status, created_at, updated_at)
                 VALUES (?1, ?2, 'expense', '4.50', '2026-12-01', ?3, ?4, 'cleared', ?5, ?5)",
                rusqlite::params![id, account, description, notes, Utc::now().to_rfc3339()],
            )?;
            Ok(())
        })
        .unwrap();
    };
    old("[SimpleFIN] latte [ID:simplefin:TX-1]", "a");
    old("[ID:simplefin:TX-2]", "b");
    old("[ID:simplefin:TX-2]", "c"); // the same marker twice must not stop the upgrade
    old("hand entered", "d");

    db.with_connection(|conn| migrations::run_all(conn)).expect("014 applies");

    let mut ids: Vec<_> = all_transactions(&db)
        .into_iter()
        .filter_map(|t| t.provider_transaction_id)
        .collect();
    ids.sort();
    assert_eq!(ids, ["simplefin:TX-1", "simplefin:TX-2"]);
}

#[test]
fn backups_without_the_new_field_still_read() {
    let account = Transaction::new("a".into(), TransactionType::Expense, dec("1"), date("2026-12-01"), "x".into());
    let mut json = serde_json::to_value(&account).unwrap();
    json.as_object_mut().unwrap().remove("provider_transaction_id");
    let back: Transaction = serde_json::from_value(json).unwrap();
    assert_eq!(back.provider_transaction_id, None);
}
