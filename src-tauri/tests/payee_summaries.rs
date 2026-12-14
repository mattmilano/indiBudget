//! The Payees screen's totals, worked out on the computer holding the budget.
//!
//! It used to fetch every transaction and add them up in the window, which on
//! a large shared budget was bigger than one message between computers may
//! be. These tests hold the summary to the same rule every other total uses.

use indibudget_lib::boundary::commands::build_registry;
use indibudget_lib::boundary::registry::{dispatch, BoundaryCtx};
use indibudget_lib::boundary::{Actor, Request, Response, SharedState};
use indibudget_lib::database::Database;
use serde_json::{json, Value};

fn call(db: &Database, shared: &SharedState, command: &str, args: Value) -> Value {
    let registry = build_registry();
    let actor = Actor::local_owner();
    let ctx = BoundaryCtx::new(db, &actor, shared);
    match dispatch(&registry, &ctx, Request::new(command, args)) {
        Response::Ok { value } => value,
        Response::Err { sentence, .. } => panic!("{command} refused: {sentence}"),
    }
}

fn spend(db: &Database, s: &SharedState, account: &str, payee: Option<&str>, description: &str, amount: &str, date: &str) -> Value {
    call(
        db,
        s,
        "create_transaction",
        json!({ "request": {
            "account_id": account, "transaction_type": "expense", "amount": amount,
            "date": date, "description": description, "payee": payee
        } }),
    )
}

#[test]
fn payee_totals_count_each_purchase_once_and_ignore_voids() {
    let db = Database::in_memory().unwrap();
    let s = SharedState::new();
    let account = call(
        &db,
        &s,
        "create_account",
        json!({ "request": { "name": "Checking", "account_type": "checking", "balance": "500" } }),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();

    // A $70 grocery shop split into $30 and $40: $70 once, not $140.
    let shop = spend(&db, &s, &account, Some("Corner Grocer"), "Weekly shop", "70.00", "2026-11-03");
    call(
        &db,
        &s,
        "split_transaction",
        json!({ "request": { "parent_transaction_id": shop["id"], "parts": [
            { "amount": "30.00" }, { "amount": "40.00" }
        ] }, "expected_row_version": shop["row_version"] }),
    );
    // The same payee written differently, later: one payee, named as last written.
    spend(&db, &s, &account, Some("CORNER GROCER"), "Milk", "5.00", "2026-11-10");
    // A voided purchase counts for nothing.
    let voided = spend(&db, &s, &account, Some("Corner Grocer"), "Mistake", "99.00", "2026-11-11");
    call(
        &db,
        &s,
        "update_transaction",
        json!({ "request": { "id": voided["id"], "status": "void" }, "expected_row_version": voided["row_version"] }),
    );
    // No payee: the description stands in.
    spend(&db, &s, &account, None, "Bus fare", "2.50", "2026-11-04");

    let summaries = call(&db, &s, "get_payee_summaries", json!(null));
    let rows = summaries.as_array().unwrap();
    let grocer = rows
        .iter()
        .find(|r| r["name"].as_str().unwrap().eq_ignore_ascii_case("corner grocer"))
        .expect("the grocer is listed");
    assert_eq!(grocer["name"], "CORNER GROCER", "named as most recently written");
    assert_eq!(grocer["total_spent"], "75.00", "$70 once plus $5; the void counts nothing");
    assert_eq!(grocer["last_date"], "2026-11-10", "the voided purchase is not the last one");

    let bus = rows.iter().find(|r| r["name"] == "Bus fare").expect("description stands in");
    assert_eq!(bus["total_spent"], "2.50");
    assert_eq!(bus["transaction_count"], 1);
    assert_eq!(rows.len(), 2, "two payees, not one per spelling: {rows:?}");
}
