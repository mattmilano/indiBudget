//! Tier 2 — Backup / restore round-trip (handoff Section 4 #7, review P0 #2).
//!
//! export → fresh DB → import must reproduce every record exactly: ids,
//! references, balances, split totals and counts. A restore is one transaction:
//! a refused restore leaves the destination exactly as it was. Restoring the
//! same backup twice adds nothing the second time and says so.
//!
//! The fixtures under `tests/fixtures/backup/` are hand-written files, so the
//! old formats and orderings are tested as they really appear on disk rather
//! than as today's exporter would write them.

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use common::*;
use indibudget_lib::database::{repository, Database};
use indibudget_lib::models::*;
use indibudget_lib::services::backup::{
    export_backup_to_file, export_backup_to_file_with_password, get_backup_info,
    import_backup_from_file, import_backup_from_file_with_password, inspect_backup_file,
    preview_import_from_file, RestoreMode, RestoreReport,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_file(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("indibudget_backup_{nanos}_{n}"));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir.join(name)
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/backup")
        .join(name)
}

/// Every row of every table, as text. Two equal dumps mean the database did
/// not change at all — stronger than comparing counts.
fn dump(db: &Database) -> BTreeMap<String, Vec<Vec<String>>> {
    db.with_connection(|conn| {
        let mut stmt =
            conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?;
        let tables: Vec<String> = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let mut out = BTreeMap::new();
        for table in tables {
            let mut stmt = conn.prepare(&format!("SELECT * FROM \"{table}\" ORDER BY rowid"))?;
            let width = stmt.column_count();
            let rows = stmt
                .query_map([], |row| {
                    (0..width)
                        .map(|i| row.get_ref(i).map(|v| format!("{v:?}")))
                        .collect::<Result<Vec<_>, _>>()
                })?
                .collect::<Result<Vec<_>, _>>()?;
            out.insert(table, rows);
        }
        Ok(out)
    })
    .expect("dump")
}

/// The rows of one table sorted by id, leaving out the given columns.
fn rows_of(db: &Database, table: &str, skip: &[&str]) -> Vec<Vec<(String, String)>> {
    db.with_connection(|conn| {
        let mut stmt = conn.prepare(&format!("SELECT * FROM \"{table}\" ORDER BY id"))?;
        let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
        let rows = stmt
            .query_map([], |row| {
                let mut cells = Vec::new();
                for (i, name) in names.iter().enumerate() {
                    if !skip.contains(&name.as_str()) {
                        cells.push((name.clone(), format!("{:?}", row.get_ref(i)?)));
                    }
                }
                Ok(cells)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })
    .expect("rows")
}

fn all_accounts(db: &Database) -> Vec<Account> {
    db.with_connection(|conn| repository::get_all_accounts_including_inactive(conn))
        .expect("accounts")
}

fn every_transaction(db: &Database) -> Vec<Transaction> {
    db.with_connection(|conn| repository::get_all_transactions_including_children(conn))
        .expect("transactions")
}

fn tx_by_id(db: &Database, id: &str) -> Transaction {
    db.with_connection(|conn| repository::get_transaction(conn, id))
        .expect("transaction")
}

fn assert_nothing_added(report: &RestoreReport) {
    assert_eq!(
        report.total_added(),
        0,
        "nothing should be added: {report:#?}"
    );
}

#[test]
fn export_then_import_into_fresh_db_reproduces_data() {
    // Seed a source DB through the real repositories.
    let src = db();
    let groceries = new_category(&src, "Groceries", CategoryType::Expense, "#00aa00");
    let checking = new_account(&src, "Checking", AccountType::Checking, "1500.00");
    let savings = new_account(&src, "Savings", AccountType::Savings, "8000.00");
    add_expense(
        &src,
        &checking,
        "85.40",
        "2026-06-03",
        "Market",
        Some(&groceries),
    );
    add_income(&src, &checking, "3000.00", "2026-06-01", "Salary", None);
    add_transfer(
        &src,
        &checking,
        &savings,
        "500.00",
        "2026-06-02",
        "To savings",
    );

    let src_txns = all_transactions(&src);
    let src_accounts = all_accounts(&src);

    // Export to a file.
    let path = temp_file("backup.json");
    let meta = export_backup_to_file(&src, &path).expect("export");
    assert_eq!(meta.account_count, 2);
    assert_eq!(meta.transaction_count, src_txns.len());
    assert!(
        !meta.excluded.is_empty(),
        "the file says what it leaves out"
    );

    // Import into a brand-new DB.
    let dst = db();
    let report = import_backup_from_file(&dst, &path).expect("import");
    assert_eq!(report.mode, RestoreMode::Empty);
    assert!(!report.dry_run);
    assert_eq!(report.counts("accounts").added, 2);
    assert_eq!(report.counts("transactions").added, src_txns.len());

    // Accounts reproduced exactly (by id + balance).
    let dst_accounts = all_accounts(&dst);
    assert_eq!(
        dst_accounts.len(),
        src_accounts.len(),
        "account count preserved"
    );
    for src_acc in &src_accounts {
        let found = dst_accounts
            .iter()
            .find(|a| a.id == src_acc.id)
            .unwrap_or_else(|| panic!("account {} missing after restore", src_acc.name));
        assert_eq!(
            found.balance, src_acc.balance,
            "balance preserved for {}",
            src_acc.name
        );
        assert_eq!(found.account_type, src_acc.account_type);
    }
    assert_eq!(get_balance(&dst, &checking), dec("3914.60"));
    assert_eq!(get_balance(&dst, &savings), dec("8500.00"));

    // Transactions reproduced exactly (by id, amount, type, references).
    let dst_txns = all_transactions(&dst);
    assert_eq!(
        dst_txns.len(),
        src_txns.len(),
        "transaction count preserved"
    );
    for src_tx in &src_txns {
        let found = dst_txns
            .iter()
            .find(|t| t.id == src_tx.id)
            .expect("transaction missing after restore");
        assert_eq!(found.amount, src_tx.amount);
        assert_eq!(found.transaction_type, src_tx.transaction_type);
        assert_eq!(found.date, src_tx.date);
        assert_eq!(found.category_id, src_tx.category_id);
        assert_eq!(found.transfer_pair_id, src_tx.transfer_pair_id);
        assert_eq!(found.transfer_account_id, src_tx.transfer_account_id);
    }
}

#[test]
fn version_mismatch_backup_is_rejected() {
    // Hand-craft a backup file with a bogus version; import must fail cleanly.
    let path = temp_file("bad_version.json");
    let bogus = r#"{
        "metadata": {
            "version": "9.9",
            "created_at": "2026-06-01T00:00:00Z",
            "app_version": "1.0.0",
            "account_count": 0,
            "transaction_count": 0,
            "category_count": 0
        },
        "accounts": [], "transactions": [], "categories": [],
        "budgets": [], "recurring": [], "goals": [], "category_rules": []
    }"#;
    std::fs::write(&path, bogus).expect("write bogus backup");

    // get_backup_info should still read metadata.
    let info = get_backup_info(&path).expect("read metadata");
    assert_eq!(info.version, "9.9");

    // Import must be rejected (no partial restore).
    let dst = db();
    let before = dump(&dst);
    let err =
        import_backup_from_file(&dst, &path).expect_err("version-mismatch backup must be rejected");
    assert!(err.to_string().contains("Update indiBudget"), "{err}");
    assert_eq!(dump(&dst), before, "no rows imported on rejected backup");
}

/// Backups written before records carried `row_version` have no such field.
/// They must restore exactly as before, each row starting again at version 1.
#[test]
fn a_backup_from_before_row_versions_still_restores() {
    let src = db();
    let groceries = new_category(&src, "Groceries", CategoryType::Expense, "#00aa00");
    let checking = new_account(&src, "Checking", AccountType::Checking, "1500.00");
    add_expense(
        &src,
        &checking,
        "85.40",
        "2026-06-03",
        "Market",
        Some(&groceries),
    );

    let path = temp_file("backup.json");
    export_backup_to_file(&src, &path).expect("export");

    // Strip the field from every record, as an older version would have
    // written it.
    let mut raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let mut stripped = 0;
    for section in [
        "accounts",
        "transactions",
        "categories",
        "budgets",
        "recurring",
        "goals",
    ] {
        for record in raw[section].as_array_mut().unwrap() {
            if record
                .as_object_mut()
                .unwrap()
                .remove("row_version")
                .is_some()
            {
                stripped += 1;
            }
        }
    }
    assert!(
        stripped > 0,
        "the export should have carried row_version to strip"
    );
    std::fs::write(&path, serde_json::to_string(&raw).unwrap()).unwrap();

    let dst = db();
    import_backup_from_file(&dst, &path).expect("an older backup should still import");

    let restored = dst
        .with_connection(|conn| repository::get_account(conn, &checking))
        .expect("account restored");
    assert_eq!(restored.balance, dec("1414.60"));
    assert!(restored.row_version >= 1);
    assert_eq!(all_transactions(&dst).len(), 1);
}

/// (a) A 1.0 backup whose account has an explicit $0 opening balance and a
/// $100 income must restore to $100, not $200. The same file's second account
/// predates stored opening balances (no `starting_balance` key at all), so its
/// `balance` is the opening balance: $500 less a $20 fee is $480.
#[test]
fn legacy_v1_explicit_zero_opening_balance_is_kept_as_zero() {
    let dst = db();
    let report = import_backup_from_file(&dst, &fixture("legacy_v1_explicit_zero_opening.json"))
        .expect("a 1.0 backup still restores");

    assert_eq!(report.backup.version, "1.0");
    assert_eq!(report.counts("accounts").added, 2);
    assert_eq!(report.counts("transactions").added, 2);

    let everyday = dst
        .with_connection(|conn| repository::get_account(conn, "acc-zero-opening"))
        .unwrap();
    assert_eq!(everyday.starting_balance, dec("0"));
    assert_eq!(everyday.balance, dec("100.00"), "$0 opening + $100 income");

    let old = dst
        .with_connection(|conn| repository::get_account(conn, "acc-pre-008"))
        .unwrap();
    assert_eq!(old.starting_balance, dec("500.00"));
    assert_eq!(old.balance, dec("480.00"));

    // The salary still points at the built-in category it was filed under.
    assert_eq!(
        tx_by_id(&dst, "tx-salary").category_id.as_deref(),
        Some("cat_income_salary")
    );
}

/// (b) Split children listed before their parent, and a child category before
/// its parent category, must still restore — parents go in first.
#[test]
fn split_children_listed_before_their_parent_restore() {
    let dst = db();
    let report = import_backup_from_file(&dst, &fixture("split_children_first.json"))
        .expect("child-first ordering must restore");
    assert_eq!(report.counts("transactions").added, 3);
    assert_eq!(report.counts("categories").added, 2);

    let parent = tx_by_id(&dst, "tx-split-parent");
    assert!(parent.is_split);
    let children: Vec<Transaction> = every_transaction(&dst)
        .into_iter()
        .filter(|t| t.parent_transaction_id.as_deref() == Some("tx-split-parent"))
        .collect();
    assert_eq!(children.len(), 2);
    let child_total: rust_decimal::Decimal = children.iter().map(|t| t.amount).sum();
    assert_eq!(
        child_total, parent.amount,
        "split children add up to the parent"
    );

    // The parent is not counted on top of its children.
    assert_eq!(get_balance(&dst, "acc-card"), dec("930.00"));

    let cleaning = dst
        .with_connection(|conn| repository::get_category(conn, "cat-cleaning"))
        .unwrap();
    assert_eq!(cleaning.parent_id.as_deref(), Some("cat-household"));
}

/// (c) Closed accounts, switched-off categories and recurring items, finished
/// goals with their contributions, cancelled subscriptions and user rules are
/// all part of the budget, and other records point at them. A round trip into
/// an empty budget is an exact copy.
#[test]
fn inactive_records_and_their_dependants_round_trip_exactly() {
    let src = db();
    let hobby = new_category(&src, "Hobbies", CategoryType::Expense, "#aa00aa");
    let closed = new_account(&src, "Old card", AccountType::CreditCard, "250.00");
    let open = new_account(&src, "Checking", AccountType::Checking, "1000.00");
    add_expense(&src, &closed, "40.00", "2026-03-01", "Paint", Some(&hobby));
    add_income(&src, &closed, "15.00", "2026-03-02", "Refund", None);
    add_transfer(&src, &open, &closed, "100.00", "2026-03-03", "Pay off card");

    src.with_connection(|conn| {
        // A renamed built-in category: the backup's copy should win in an
        // empty budget.
        let mut groceries = repository::get_category(conn, "cat_expense_groceries")?;
        groceries.name = "Food shop".into();
        repository::update_category(conn, &groceries)?;

        let mut rec = RecurringTransaction::new(
            closed.clone(),
            TransactionType::Expense,
            dec("9.99"),
            "Streaming".into(),
            RecurrenceFrequency::Monthly,
            date("2026-01-01"),
        );
        rec.category_id = Some(hobby.clone());
        repository::create_recurring(conn, &rec)?;
        repository::create_cancelled_subscription(
            conn,
            &CancelledSubscription::from_recurring(&rec, Some("Too dear".into())),
        )?;
        repository::deactivate_recurring(conn, &rec.id)?;

        let mut goal = SavingsGoal::new("Easel".into(), GoalType::Purchase, dec("300"));
        goal.account_id = Some(closed.clone());
        repository::create_goal(conn, &goal)?;
        repository::create_goal_contribution(
            conn,
            &GoalContribution::new(goal.id.clone(), dec("120"), date("2026-02-01")),
        )?;
        repository::delete_goal(conn, &goal.id)?;

        let budget = Budget::new(
            "Hobby money".into(),
            hobby.clone(),
            dec("50"),
            BudgetPeriod::Monthly,
            date("2026-01-01"),
        );
        repository::create_budget(conn, &budget)?;
        repository::delete_budget(conn, &budget.id)?;

        repository::create_user_category_rule(conn, "art shop", &hobby)?;

        // Close the account and switch the category off last: both still have
        // records pointing at them.
        repository::delete_account(conn, &closed)?;
        repository::delete_category(conn, &hobby)?;
        Ok(())
    })
    .expect("seed");

    let path = temp_file("backup.json");
    let meta = export_backup_to_file(&src, &path).expect("export");
    assert_eq!(meta.account_count, 2, "the closed account is exported");
    assert_eq!(meta.goal_contribution_count, 1);
    assert_eq!(meta.cancelled_subscription_count, 1);

    let dst = db();
    let report = import_backup_from_file(&dst, &path).expect("import");
    assert_eq!(report.mode, RestoreMode::Empty);
    assert_eq!(report.counts("categories").replaced, 1, "{report:#?}");

    // Balances of both accounts, including the closed one.
    assert_eq!(
        get_balance(&dst, &closed),
        dec("325.00"),
        "250 - 40 + 15 + 100"
    );
    assert_eq!(get_balance(&dst, &open), dec("900.00"));

    // Table by table, row by row. The row version starts again at 1 and the
    // authorship stamps stay empty, as for any row written outside the
    // sharing boundary; built-in categories are seeded with their own
    // timestamps on each computer.
    let bookkeeping = ["row_version", "created_by", "updated_by"];
    for table in [
        "accounts",
        "transactions",
        "budgets",
        "recurring_transactions",
        "savings_goals",
        "goal_contributions",
        "category_rules",
        "cancelled_subscriptions",
    ] {
        assert_eq!(
            rows_of(&dst, table, &bookkeeping),
            rows_of(&src, table, &bookkeeping),
            "{table} differs after restore"
        );
    }
    let mut category_skip = bookkeeping.to_vec();
    category_skip.extend(["created_at", "updated_at"]);
    assert_eq!(
        rows_of(&dst, "categories", &category_skip),
        rows_of(&src, "categories", &category_skip)
    );

    let user_rules = dst
        .with_connection(|conn| repository::get_user_category_rules(conn))
        .unwrap();
    assert_eq!(
        user_rules.len(),
        1,
        "a person's rule is still theirs to delete"
    );
}

/// (d) A reference to a record that exists nowhere refuses the whole restore,
/// naming the record, and leaves the destination exactly as it was — even
/// though a valid account and transaction came before it in the file.
#[test]
fn a_broken_reference_refuses_the_restore_and_changes_nothing() {
    let dst = db();
    let mine = new_account(&dst, "Mine", AccountType::Checking, "10.00");
    add_expense(&dst, &mine, "1.00", "2026-06-01", "Gum", None);

    let before = dump(&dst);
    let path = fixture("broken_reference.json");

    let err = preview_import_from_file(&dst, &path, None).expect_err("preview must refuse");
    assert!(err.to_string().contains("Orphaned coffee"), "{err}");
    assert_eq!(dump(&dst), before);

    let err = import_backup_from_file(&dst, &path).expect_err("restore must refuse");
    let sentence = err.to_string();
    assert!(
        sentence.contains("Orphaned coffee"),
        "names the record: {sentence}"
    );
    assert!(
        sentence.contains("acc-missing"),
        "names the missing id: {sentence}"
    );
    assert!(sentence.contains("unchanged"), "{sentence}");
    assert_eq!(
        dump(&dst),
        before,
        "the destination must be byte-for-byte unchanged"
    );
}

/// (e) The same backup restored twice: the second run adds nothing, and
/// reports every record as already present.
#[test]
fn restoring_the_same_backup_twice_adds_nothing_the_second_time() {
    let dst = db();
    let path = fixture("split_children_first.json");
    let first = import_backup_from_file(&dst, &path).expect("first restore");
    assert_eq!(first.counts("transactions").added, 3);
    let after_first = dump(&dst);

    let second = import_backup_from_file(&dst, &path).expect("second restore");
    assert_eq!(second.mode, RestoreMode::Merge);
    assert_nothing_added(&second);
    for kind in &second.kinds {
        assert_eq!(
            kind.already_present, kind.in_backup,
            "{} reported as skipped",
            kind.label
        );
        assert_eq!(kind.kept_existing, 0, "{}", kind.label);
    }
    assert_eq!(dump(&dst), after_first, "a repeat restore changes nothing");

    // The same holds for a full export of a richer budget.
    let src = db();
    let a = new_account(&src, "A", AccountType::Checking, "0");
    let b = new_account(&src, "B", AccountType::Savings, "0");
    add_income(&src, &a, "100.00", "2026-06-01", "Pay", None);
    add_transfer(&src, &a, &b, "25.00", "2026-06-02", "Save");
    let full = temp_file("full.json");
    export_backup_to_file(&src, &full).unwrap();
    let dst = db();
    import_backup_from_file(&dst, &full).unwrap();
    let snapshot = dump(&dst);
    assert_nothing_added(&import_backup_from_file(&dst, &full).unwrap());
    assert_eq!(dump(&dst), snapshot);
}

/// (f) Restoring into a budget that already has data adds only what it lacks,
/// and never changes what is there — even a record the backup holds an older
/// copy of.
#[test]
fn merging_into_a_populated_budget_adds_only_new_records() {
    // Build a backup from a source budget.
    let src = db();
    let checking = new_account(&src, "Checking", AccountType::Checking, "100.00");
    let coffee = add_expense(&src, &checking, "4.50", "2026-06-01", "Coffee", None);
    add_income(&src, &checking, "50.00", "2026-06-02", "Gift", None);
    let path = temp_file("backup.json");
    export_backup_to_file(&src, &path).unwrap();

    // The destination already has its own account, has had this backup
    // restored once, and since then someone corrected the coffee.
    let dst = db();
    let own = new_account(&dst, "Wallet", AccountType::Cash, "20.00");
    add_expense(&dst, &own, "3.00", "2026-06-03", "Bus", None);
    let preview = preview_import_from_file(&dst, &path, None).unwrap();
    assert_eq!(
        preview.mode,
        RestoreMode::Merge,
        "the budget has data of its own"
    );
    assert!(preview.dry_run);
    assert_eq!(preview.counts("transactions").added, 2);
    assert_eq!(all_transactions(&dst).len(), 1, "a preview changes nothing");

    import_backup_from_file(&dst, &path).unwrap();
    dst.with_connection(|conn| {
        let mut tx = repository::get_transaction(conn, &coffee)?;
        tx.amount = dec("5.40");
        repository::update_transaction(conn, &tx)
    })
    .unwrap();

    // Rename a built-in category here; a merge must not undo it.
    dst.with_connection(|conn| {
        let mut c = repository::get_category(conn, "cat_expense_groceries")?;
        c.name = "Food".into();
        repository::update_category(conn, &c)
    })
    .unwrap();

    // A newer record in the source that the destination does not have yet.
    add_expense(&src, &checking, "12.00", "2026-06-04", "Lunch", None);
    export_backup_to_file(&src, &path).unwrap();

    let report = import_backup_from_file(&dst, &path).unwrap();
    assert_eq!(report.mode, RestoreMode::Merge);
    let txs = report.counts("transactions");
    assert_eq!(
        (txs.added, txs.already_present, txs.kept_existing),
        (1, 1, 1),
        "{report:#?}"
    );
    assert_eq!(report.counts("accounts").already_present, 1);
    assert_eq!(
        report.counts("categories").replaced,
        0,
        "merge never overwrites"
    );

    assert_eq!(
        tx_by_id(&dst, &coffee).amount,
        dec("5.40"),
        "the newer edit is kept"
    );
    let groceries = dst
        .with_connection(|conn| repository::get_category(conn, "cat_expense_groceries"))
        .unwrap();
    assert_eq!(groceries.name, "Food");
    assert_eq!(
        get_balance(&dst, &own),
        dec("17.00"),
        "the budget's own account is untouched"
    );
    assert_eq!(
        get_balance(&dst, &checking),
        dec("132.60"),
        "100 - 5.40 + 50 - 12"
    );
    assert_eq!(all_transactions(&dst).len(), 4);
}

/// (g) A password-protected backup round-trips; a wrong password or a changed
/// file is refused in words and changes nothing.
#[test]
fn encrypted_backups_round_trip_and_refuse_wrong_passwords_and_tampering() {
    let src = db();
    let checking = new_account(&src, "Checking", AccountType::Checking, "100.00");
    add_expense(
        &src,
        &checking,
        "42.00",
        "2026-06-01",
        "Very private pharmacy",
        None,
    );

    let path = temp_file("protected.json");
    let err = export_backup_to_file_with_password(&src, &path, Some("short"))
        .expect_err("too short a password");
    assert!(err.to_string().contains("at least 8"), "{err}");
    assert!(!path.exists(), "nothing written for a refused export");

    export_backup_to_file_with_password(&src, &path, Some("correct horse battery"))
        .expect("encrypted export");
    let on_disk = std::fs::read_to_string(&path).unwrap();
    assert!(
        !on_disk.contains("Very private pharmacy"),
        "the contents are not readable"
    );
    assert!(
        on_disk.contains("indibudget-encrypted-backup"),
        "the file says what it is"
    );

    let info = inspect_backup_file(&path).unwrap();
    assert!(info.encrypted);
    assert!(
        info.metadata.is_none(),
        "even the counts stay inside the encryption"
    );

    let dst = db();
    let before = dump(&dst);

    let err = import_backup_from_file(&dst, &path).expect_err("a password is needed");
    assert!(
        err.to_string().contains("protected with a password"),
        "{err}"
    );

    let err = import_backup_from_file_with_password(&dst, &path, Some("wrong horse battery"))
        .expect_err("wrong password");
    assert!(err.to_string().contains("password is wrong"), "{err}");
    assert_eq!(dump(&dst), before);

    // Flip one character of the ciphertext.
    let mut envelope: serde_json::Value = serde_json::from_str(&on_disk).unwrap();
    let mut ciphertext = envelope["ciphertext"].as_str().unwrap().to_string();
    let middle = ciphertext.len() / 2;
    let flipped = if &ciphertext[middle..middle + 1] == "A" {
        "B"
    } else {
        "A"
    };
    ciphertext.replace_range(middle..middle + 1, flipped);
    envelope["ciphertext"] = ciphertext.into();
    let tampered = temp_file("tampered.json");
    std::fs::write(&tampered, serde_json::to_string(&envelope).unwrap()).unwrap();
    let err = import_backup_from_file_with_password(&dst, &tampered, Some("correct horse battery"))
        .expect_err("a changed file is refused");
    assert!(err.to_string().contains("changed or damaged"), "{err}");
    assert_eq!(dump(&dst), before);

    let report = import_backup_from_file_with_password(&dst, &path, Some("correct horse battery"))
        .expect("right password");
    assert_eq!(report.counts("transactions").added, 1);
    assert_eq!(get_balance(&dst, &checking), dec("58.00"));
}

/// The sample budget shipped in `sample-data/` is the first backup most people
/// restore, to look around before entering their own. It is a 1.0-format file,
/// so it also guards the older format against the stricter reference checks.
#[test]
fn the_shipped_sample_budget_restores_into_a_fresh_budget() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../sample-data/demo-backup.json");
    let dst = Database::in_memory().unwrap();
    let report = import_backup_from_file(&dst, &path).expect("the sample budget must restore");
    assert!(!report.dry_run);

    // Counted from the file itself, so the test cannot drift from the data.
    let file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let in_file = |kind: &str| file[kind].as_array().unwrap().len();
    assert_eq!(all_accounts(&dst).len(), in_file("accounts"));
    assert_eq!(every_transaction(&dst).len(), in_file("transactions"));
    assert_eq!(
        file["metadata"]["transaction_count"].as_u64().unwrap() as usize,
        in_file("transactions"),
        "the sample file's own count is out of date"
    );
}
