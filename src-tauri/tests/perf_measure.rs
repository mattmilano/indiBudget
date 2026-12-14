//! Timings for the screens every budget opens on: balances and budget status.
//!
//! Ignored by default because timings belong to a quiet machine, not a busy
//! test run. Measure with:
//!
//! ```text
//! cargo test --release --test perf_measure -- --ignored --nocapture
//! ```
//!
//! Only commands and repository calls that predate the optimisation are used,
//! so the same file can be run against an older checkout for comparison.

use std::time::{Duration, Instant};

use chrono::NaiveDate;
use indibudget_lib::boundary::commands::build_registry;
use indibudget_lib::boundary::registry::{dispatch, BoundaryCtx};
use indibudget_lib::boundary::{Actor, Request, Response, SharedState};
use indibudget_lib::database::{repository, Database};
use indibudget_lib::models::*;
use serde_json::{json, Value};

const ROWS: usize = 20_000;
const BUDGETS: usize = 20;

fn seeded() -> Database {
    let db = Database::in_memory().unwrap();
    let accounts: Vec<String> = (0..5)
        .map(|i| {
            let a = Account::with_starting_balance(format!("Account {i}"), AccountType::Checking, "100".parse().unwrap());
            db.with_connection(|c| repository::create_account(c, &a)).unwrap();
            a.id
        })
        .collect();
    let categories: Vec<String> = (0..BUDGETS)
        .map(|i| {
            let c = Category::new(format!("Category {i}"), CategoryType::Expense, "#123456".into());
            db.with_connection(|conn| repository::create_category(conn, &c)).unwrap();
            c.id
        })
        .collect();
    for (i, category) in categories.iter().enumerate() {
        let mut b = Budget::new(
            format!("Budget {i}"),
            category.clone(),
            "250".parse().unwrap(),
            if i % 2 == 0 { BudgetPeriod::Monthly } else { BudgetPeriod::Weekly },
            NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        );
        b.rollover = i % 4 == 0;
        db.with_connection(|c| repository::create_budget(c, &b)).unwrap();
    }

    db.with_connection(|conn| {
        conn.execute_batch("BEGIN")?;
        let first = NaiveDate::from_ymd_opt(2021, 1, 1).unwrap();
        for i in 0..ROWS {
            let kind = match i % 10 {
                0 => TransactionType::Income,
                1 => TransactionType::Transfer,
                _ => TransactionType::Expense,
            };
            let mut tx = Transaction::new(
                accounts[i % accounts.len()].clone(),
                kind.clone(),
                format!("{}.{:02}", 3 + i % 200, i % 100).parse().unwrap(),
                first + chrono::Duration::days((i / 10) as i64),
                if kind == TransactionType::Transfer {
                    if i % 20 == 1 { "Transfer to Savings".into() } else { "Transfer from Checking".into() }
                } else {
                    format!("A purchase described at some length, number {i}")
                },
            );
            tx.category_id = Some(categories[i % categories.len()].clone());
            repository::create_transaction(conn, &tx)?;
        }
        conn.execute_batch("COMMIT")?;
        Ok(())
    })
    .unwrap();
    db
}

fn call(db: &Database, command: &str, args: Value) -> Value {
    let registry = build_registry();
    let actor = Actor::local_owner();
    let shared = SharedState::new();
    let ctx = BoundaryCtx::new(db, &actor, &shared);
    match dispatch(&registry, &ctx, Request::new(command, args)) {
        Response::Ok { value } => value,
        Response::Err { sentence, .. } => panic!("{command}: {sentence}"),
    }
}

fn median(mut runs: Vec<Duration>) -> Duration {
    runs.sort();
    runs[runs.len() / 2]
}

fn time(runs: usize, mut f: impl FnMut()) -> Duration {
    f(); // warm the page cache and statements
    median((0..runs).map(|_| {
        let start = Instant::now();
        f();
        start.elapsed()
    }).collect())
}

#[test]
#[ignore = "timings; run explicitly with --ignored --nocapture"]
fn measure_balances_and_budget_status() {
    let db = seeded();

    let status = time(15, || {
        call(&db, "get_budget_status", json!({ "asOfDate": "2026-06-15" }));
    });
    let accounts = time(15, || {
        call(&db, "get_accounts", json!(null));
    });
    let accounts_inside_lock = time(15, || {
        db.with_connection(|c| repository::get_all_accounts(c)).unwrap();
    });

    println!("rows: {ROWS}, budgets: {BUDGETS}");
    println!("get_budget_status:            {status:?}");
    println!("get_accounts (boundary):      {accounts:?}");
    println!("get_all_accounts inside lock: {accounts_inside_lock:?}");
}
