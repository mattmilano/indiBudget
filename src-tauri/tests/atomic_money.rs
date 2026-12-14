//! Changes that are several writes underneath, landing whole or not at all.
//!
//! A transfer is two rows, a split is a parent and its parts, and a guarded
//! save is a check and a write. Each used to be separate steps, so a failure
//! or a second person in between could leave money counted wrongly. A failed
//! write is simulated with a trigger that refuses one particular row — the
//! database's own refusal, arriving mid-way exactly as a real one would.

use indibudget_lib::boundary::commands::build_registry;
use indibudget_lib::boundary::registry::{dispatch, BoundaryCtx};
use indibudget_lib::boundary::{Actor, BoundaryError, Request, Response, SharedState};
use indibudget_lib::database::{migrations, repository, Database};
use rust_decimal::Decimal;
use serde_json::{json, Value};
use std::str::FromStr;
use std::sync::Barrier;

struct Budget {
    db: Database,
    shared: SharedState,
}

impl Budget {
    fn new() -> Self {
        Budget { db: Database::in_memory().unwrap(), shared: SharedState::new() }
    }

    fn respond(&self, command: &str, args: Value) -> Response {
        let registry = build_registry();
        let actor = Actor::local_owner();
        let ctx = BoundaryCtx::new(&self.db, &actor, &self.shared);
        dispatch(&registry, &ctx, Request::new(command, args))
    }

    fn ask(&self, command: &str, args: Value) -> Result<Value, String> {
        match self.respond(command, args) {
            Response::Ok { value } => Ok(value),
            Response::Err { sentence, .. } => Err(sentence),
        }
    }

    fn call(&self, command: &str, args: Value) -> Value {
        self.ask(command, args).unwrap_or_else(|e| panic!("{command} refused: {e}"))
    }

    fn account(&self, name: &str, opening: &str) -> String {
        self.call(
            "create_account",
            json!({ "request": { "name": name, "account_type": "checking", "balance": opening } }),
        )["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn balance(&self, account: &str) -> Decimal {
        d(self.call("get_account", json!({ "id": account }))["balance"].as_str().unwrap())
    }

    fn rows(&self) -> i64 {
        self.db
            .with_connection(|c| Ok(c.query_row("SELECT COUNT(*) FROM transactions", [], |r| r.get(0))?))
            .unwrap()
    }

    /// Make the database refuse any row matching `when`, as a disk or
    /// constraint failure part-way through a change would.
    fn refuse_rows_where(&self, when: &str) {
        self.db
            .with_connection(|c| {
                c.execute_batch(&format!(
                    "CREATE TRIGGER simulated_failure BEFORE INSERT ON transactions
                     WHEN {when}
                     BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;"
                ))?;
                Ok(())
            })
            .unwrap();
    }

    fn stop_refusing(&self) {
        self.db
            .with_connection(|c| Ok(c.execute_batch("DROP TRIGGER simulated_failure")?))
            .unwrap();
    }
}

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

// -------------------------------------------------------------- transfers

fn transfer(budget: &Budget, from: &str, to: &str, amount: &str) -> Result<Value, String> {
    budget.ask(
        "create_transfer",
        json!({ "request": { "from_account_id": from, "to_account_id": to,
                "amount": amount, "date": "2026-11-05", "description": "Rent pot" } }),
    )
}

#[test]
fn a_transfer_whose_second_side_fails_leaves_nothing_behind() {
    let budget = Budget::new();
    let checking = budget.account("Checking", "500.00");
    let savings = budget.account("Savings", "0.00");

    // The outgoing side is written first; refuse the incoming one.
    budget.refuse_rows_where("NEW.transfer_direction = 'in'");
    let err = transfer(&budget, &checking, &savings, "120.00").unwrap_err();
    assert!(err.contains("nothing was changed"), "{err}");

    assert_eq!(budget.rows(), 0, "the outgoing side must have been rolled back");
    assert_eq!(budget.balance(&checking), d("500.00"));
    assert_eq!(budget.balance(&savings), d("0.00"));

    // And the same transfer goes through once nothing is in the way.
    budget.stop_refusing();
    transfer(&budget, &checking, &savings, "120.00").unwrap();
    assert_eq!(budget.balance(&checking), d("380.00"));
    assert_eq!(budget.balance(&savings), d("120.00"));
}

#[test]
fn editing_a_transfers_description_leaves_both_balances_alone() {
    let budget = Budget::new();
    let checking = budget.account("Checking", "500.00");
    let savings = budget.account("Savings", "0.00");
    let result = transfer(&budget, &checking, &savings, "120.00").unwrap();

    for id in [&result["from_transaction_id"], &result["to_transaction_id"]] {
        let row = budget.call("get_transaction", json!({ "id": id }));
        budget.call(
            "update_transaction",
            json!({ "request": { "id": id, "description": "Moved some money about" },
                    "expected_row_version": row["row_version"] }),
        );
    }

    assert_eq!(budget.balance(&checking), d("380.00"));
    assert_eq!(budget.balance(&savings), d("120.00"));
}

#[test]
fn changing_one_side_of_a_transfer_keeps_the_other_in_step() {
    let budget = Budget::new();
    let checking = budget.account("Checking", "500.00");
    let savings = budget.account("Savings", "0.00");
    let result = transfer(&budget, &checking, &savings, "120.00").unwrap();
    let from = budget.call("get_transaction", json!({ "id": result["from_transaction_id"] }));
    budget.call(
        "update_transaction",
        json!({ "request": { "id": from["id"], "amount": "150.00" },
                "expected_row_version": from["row_version"] }),
    );
    // Money neither appears nor vanishes between the two sides.
    assert_eq!(budget.balance(&checking), d("350.00"));
    assert_eq!(budget.balance(&savings), d("150.00"));
}

// ----------------------------------------------------------------- splits

fn purchase(budget: &Budget, account: &str, amount: &str) -> Value {
    budget.call(
        "create_transaction",
        json!({ "request": { "account_id": account, "transaction_type": "expense",
                "amount": amount, "date": "2026-11-10", "description": "Big shop" } }),
    )
}

fn split(budget: &Budget, parent: &Value, amounts: &[&str]) -> Result<Value, String> {
    let parts: Vec<Value> = amounts.iter().map(|a| json!({ "amount": a })).collect();
    budget.ask(
        "split_transaction",
        json!({ "request": { "parent_transaction_id": parent["id"], "parts": parts },
                "expected_row_version": parent["row_version"] }),
    )
}

fn parts_of(budget: &Budget, parent: &Value) -> Vec<String> {
    budget
        .call("get_split_parts", json!({ "parentTransactionId": parent["id"] }))
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["amount"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_split_whose_second_part_fails_leaves_the_purchase_unsplit() {
    let budget = Budget::new();
    let checking = budget.account("Checking", "1000.00");
    let parent = purchase(&budget, &checking, "70.00");

    budget.refuse_rows_where("NEW.parent_transaction_id IS NOT NULL AND NEW.amount = '40.00'");
    let err = split(&budget, &parent, &["30.00", "40.00"]).unwrap_err();
    assert!(err.contains("simulated failure"), "{err}");

    let now = budget.call("get_transaction", json!({ "id": parent["id"] }));
    assert_eq!(now["is_split"], false, "the parent must not be left marked as split");
    assert_eq!(now["row_version"], parent["row_version"], "the parent was not touched");
    assert!(parts_of(&budget, &parent).is_empty(), "the first part must have been rolled back");
    assert_eq!(budget.rows(), 1);
    assert_eq!(budget.balance(&checking), d("930.00"));
}

#[test]
fn a_failed_edit_to_a_split_keeps_the_parts_it_had() {
    let budget = Budget::new();
    let checking = budget.account("Checking", "1000.00");
    let parent = purchase(&budget, &checking, "70.00");
    let made = split(&budget, &parent, &["30.00", "40.00"]).unwrap();

    budget.refuse_rows_where("NEW.parent_transaction_id IS NOT NULL AND NEW.amount = '50.00'");
    split(&budget, &made["parent"], &["20.00", "50.00"]).unwrap_err();

    assert_eq!(parts_of(&budget, &parent), vec!["30.00", "40.00"]);
    assert_eq!(budget.balance(&checking), d("930.00"));

    budget.stop_refusing();
    let remade = split(&budget, &made["parent"], &["20.00", "50.00"]).unwrap();
    assert_eq!(remade["parts"].as_array().unwrap().len(), 2);
    assert_eq!(parts_of(&budget, &parent), vec!["20.00", "50.00"]);
    assert_eq!(budget.balance(&checking), d("930.00"));
}

#[test]
fn parts_that_do_not_add_up_are_refused_in_words() {
    let budget = Budget::new();
    let checking = budget.account("Checking", "1000.00");
    let parent = purchase(&budget, &checking, "70.00");

    let err = split(&budget, &parent, &["30.00", "30.00"]).unwrap_err();
    assert!(err.contains("add up to 60.00") && err.contains("70.00"), "{err}");
    let err = split(&budget, &parent, &["70.00"]).unwrap_err();
    assert!(err.contains("at least two parts"), "{err}");
    let err = split(&budget, &parent, &["80.00", "-10.00"]).unwrap_err();
    assert!(err.contains("more than zero"), "{err}");
    assert_eq!(budget.rows(), 1);
}

#[test]
fn removing_a_split_takes_its_parts_and_counts_the_purchase_again() {
    let budget = Budget::new();
    let checking = budget.account("Checking", "1000.00");
    let parent = purchase(&budget, &checking, "70.00");
    let made = split(&budget, &parent, &["30.00", "40.00"]).unwrap();

    let unsplit = budget.call(
        "remove_split",
        json!({ "parentTransactionId": parent["id"],
                "expected_row_version": made["parent"]["row_version"] }),
    );
    assert_eq!(unsplit["is_split"], false);
    assert!(parts_of(&budget, &parent).is_empty());
    assert_eq!(budget.rows(), 1);
    assert_eq!(budget.balance(&checking), d("930.00"));
}

#[test]
fn deleting_a_split_purchase_deletes_its_parts() {
    let budget = Budget::new();
    let checking = budget.account("Checking", "1000.00");
    let parent = purchase(&budget, &checking, "70.00");
    split(&budget, &parent, &["30.00", "40.00"]).unwrap();

    budget.call("delete_transaction", json!({ "id": parent["id"] }));
    assert_eq!(budget.rows(), 0);
    assert_eq!(budget.balance(&checking), d("1000.00"));
}

#[test]
fn a_split_cannot_be_undone_by_editing_its_flag() {
    let budget = Budget::new();
    let checking = budget.account("Checking", "1000.00");
    let parent = purchase(&budget, &checking, "70.00");
    let made = split(&budget, &parent, &["30.00", "40.00"]).unwrap();

    // An older client unsplitting by flag alone would have counted $140.
    budget.call(
        "update_transaction",
        json!({ "request": { "id": parent["id"], "is_split": false },
                "expected_row_version": made["parent"]["row_version"] }),
    );
    assert_eq!(budget.balance(&checking), d("930.00"));
}

// ------------------------------------------------------- migration 013

/// Transfers written by releases before migration 013, including ones whose
/// descriptions people edited, given their direction by the backfill.
#[test]
fn migration_013_gives_old_transfers_their_direction() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    migrations::run_until(&conn, 12).unwrap();

    conn.execute_batch(
        "INSERT INTO accounts (id, name, account_type, starting_balance, created_at, updated_at)
         VALUES ('chk', 'Checking', 'checking', '1000', 't', 't'),
                ('sav', 'Savings', 'savings', '0', 't', 't');",
    )
    .unwrap();
    let row = |id: &str, account: &str, amount: &str, description: &str, pair: &str, created: &str| {
        conn.execute(
            "INSERT INTO transactions (id, account_id, transaction_type, amount, date, description,
             status, transfer_pair_id, created_at, updated_at)
             VALUES (?1, ?2, 'transfer', ?3, '2026-11-01', ?4, 'cleared', ?5, ?6, ?6)",
            rusqlite::params![id, account, amount, description, pair, created],
        )
        .unwrap();
    };
    // Untouched: both descriptions as the app wrote them.
    row("a-out", "chk", "100", "Transfer to Savings", "a", "2026-11-01T10:00:00.000001+00:00");
    row("a-in", "sav", "100", "Transfer from Checking", "a", "2026-11-01T10:00:00.000002+00:00");
    // One side's description edited: settled by its partner.
    row("b-out", "chk", "20", "Holiday fund", "b", "2026-11-01T11:00:00.000001+00:00");
    row("b-in", "sav", "20", "Transfer from Checking", "b", "2026-11-01T11:00:00.000002+00:00");
    // Both edited: settled by which was written first.
    row("c-out", "chk", "5", "Pocket money", "c", "2026-11-01T12:00:00.000001+00:00");
    row("c-in", "sav", "5", "Pocket money", "c", "2026-11-01T12:00:00.000002+00:00");
    // Lower case is not the app's wording, and no partner: left alone.
    row("d", "chk", "999", "transfer to nowhere", "d", "2026-11-01T13:00:00+00:00");

    migrations::run_all(&conn).unwrap();

    let direction = |id: &str| -> Option<String> {
        conn.query_row("SELECT transfer_direction FROM transactions WHERE id = ?1", [id], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(direction("a-out").as_deref(), Some("out"));
    assert_eq!(direction("a-in").as_deref(), Some("in"));
    assert_eq!(direction("b-out").as_deref(), Some("out"));
    assert_eq!(direction("b-in").as_deref(), Some("in"));
    assert_eq!(direction("c-out").as_deref(), Some("out"));
    assert_eq!(direction("c-in").as_deref(), Some("in"));
    assert_eq!(direction("d"), None);

    let deltas = repository::compute_all_account_balances(&conn).unwrap();
    assert_eq!(deltas["chk"], d("-125"));
    assert_eq!(deltas["sav"], d("125"));
}

// --------------------------------------------------- concurrent saves

/// Several people press Save at the same moment on forms opened at the same
/// version. Exactly one save may land; every other must be told the record
/// moved, and must have written nothing.
fn race(
    budget: &Budget,
    command: &str,
    id: &str,
    version: i64,
    field: &str,
    read: &str,
) {
    const PEOPLE: usize = 8;
    let barrier = Barrier::new(PEOPLE);
    let outcomes: Vec<Response> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..PEOPLE)
            .map(|i| {
                let barrier = &barrier;
                scope.spawn(move || {
                    let args = json!({ "request": { "id": id, field: format!("Saved by person {i}") },
                                       "expected_row_version": version });
                    barrier.wait();
                    budget.respond(command, args)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    let winners: Vec<&Value> = outcomes
        .iter()
        .filter_map(|r| match r {
            Response::Ok { value } => Some(value),
            _ => None,
        })
        .collect();
    assert_eq!(winners.len(), 1, "{command}: exactly one save may land");
    for outcome in &outcomes {
        if let Response::Err { error, sentence } = outcome {
            assert!(
                matches!(error, BoundaryError::Stale { expected, .. } if *expected == version),
                "{command}: a refused save must be told the record moved, got: {sentence}"
            );
            assert!(sentence.contains("changed by someone else"), "{sentence}");
        }
    }
    let stored = budget.call(read, json!({ "id": id }));
    assert_eq!(stored[field], winners[0][field], "{command}: only the winner's change is stored");
}

#[test]
fn simultaneous_saves_from_one_version_let_exactly_one_through() {
    let budget = Budget::new();
    let checking = budget.account("Checking", "0");
    let category = budget.call(
        "create_category",
        json!({ "request": { "name": "Fun", "category_type": "expense", "color": "#000000" } }),
    );
    let category_id = category["id"].as_str().unwrap().to_string();

    // Repeated, because a race that is lost by luck once can be won by luck
    // the next time.
    for _ in 0..10 {
        let tx = purchase(&budget, &checking, "10.00");
        race(&budget, "update_transaction", tx["id"].as_str().unwrap(),
             tx["row_version"].as_i64().unwrap(), "description", "get_transaction");

        let account = budget.call("get_account", json!({ "id": checking }));
        race(&budget, "update_account", &checking, account["row_version"].as_i64().unwrap(),
             "name", "get_account");

        let b = budget.call(
            "create_budget",
            json!({ "request": { "name": "Fun money", "category_id": category_id, "amount": "50",
                    "period": "monthly", "start_date": "2026-11-01" } }),
        );
        race(&budget, "update_budget", b["id"].as_str().unwrap(),
             b["row_version"].as_i64().unwrap(), "name", "get_budget");

        let c = budget.call("get_category", json!({ "id": category_id }));
        race(&budget, "update_category", &category_id, c["row_version"].as_i64().unwrap(),
             "name", "get_category");

        let g = budget.call(
            "create_goal",
            json!({ "request": { "name": "Bike", "goal_type": "savings", "target_amount": "300" } }),
        );
        race(&budget, "update_goal", g["id"].as_str().unwrap(),
             g["row_version"].as_i64().unwrap(), "name", "get_goal");

        let r = budget.call(
            "create_recurring",
            json!({ "request": { "account_id": checking, "transaction_type": "expense",
                    "amount": "9.99", "description": "Streaming", "frequency": "monthly",
                    "start_date": "2026-11-15" } }),
        );
        race(&budget, "update_recurring", r["id"].as_str().unwrap(),
             r["row_version"].as_i64().unwrap(), "description", "get_recurring_by_id");
    }
}
