//! One rule for which rows count, held across every figure the app shows.
//!
//! A row counts when it is not a split parent and is not void; transfers move
//! balances but are neither income nor expense. Before this rule was shared,
//! balances skipped split parents but counted voids while reports counted both
//! a split parent and its parts — so the same budget told two different
//! stories depending on the screen.
//!
//! Driven through the boundary, the same door the screens use, and every
//! expected figure is worked out by hand.

use indibudget_lib::boundary::commands::build_registry;
use indibudget_lib::boundary::registry::{dispatch, BoundaryCtx};
use indibudget_lib::boundary::{Actor, Request, Response, SharedState};
use indibudget_lib::database::{repository, Database};
use indibudget_lib::models::*;
use rust_decimal::Decimal;
use serde_json::{json, Value};
use std::str::FromStr;

struct Budget {
    db: Database,
    shared: SharedState,
}

impl Budget {
    fn new() -> Self {
        Budget { db: Database::in_memory().unwrap(), shared: SharedState::new() }
    }

    fn ask(&self, command: &str, args: Value) -> Result<Value, String> {
        let registry = build_registry();
        let actor = Actor::local_owner();
        let ctx = BoundaryCtx::new(&self.db, &actor, &self.shared);
        match dispatch(&registry, &ctx, Request::new(command, args)) {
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

    fn category(&self, name: &str, kind: &str) -> String {
        self.call(
            "create_category",
            json!({ "request": { "name": name, "category_type": kind, "color": "#123456" } }),
        )["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn add(&self, account: &str, kind: &str, amount: &str, on: &str, category: Option<&str>) -> Value {
        self.call(
            "create_transaction",
            json!({ "request": {
                "account_id": account, "transaction_type": kind, "amount": amount,
                "date": on, "description": format!("{kind} of {amount}"), "category_id": category
            } }),
        )
    }

    fn balance(&self, account: &str) -> Decimal {
        money(&self.call("get_account", json!({ "id": account }))["balance"])
    }
}

fn money(v: &Value) -> Decimal {
    Decimal::from_str(v.as_str().unwrap_or_else(|| panic!("not a money string: {v}"))).unwrap()
}

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// A checking account holding $1000, a $70 grocery-and-household purchase
/// split into $30 and $40, and a voided $25 purchase. Both in November 2026.
struct Fixture {
    budget: Budget,
    checking: String,
    groceries: String,
    household: String,
    parent_id: String,
}

fn fixture() -> Fixture {
    let budget = Budget::new();
    let checking = budget.account("Checking", "1000.00");
    let groceries = budget.category("Groceries", "expense");
    let household = budget.category("Household", "expense");

    let parent = budget.add(&checking, "expense", "70.00", "2026-11-10", Some(&groceries));
    let parent_id = parent["id"].as_str().unwrap().to_string();
    budget.call(
        "split_transaction",
        json!({ "request": { "parent_transaction_id": parent_id, "parts": [
            { "amount": "30.00", "category_id": groceries },
            { "amount": "40.00", "category_id": household },
        ] }, "expected_row_version": parent["row_version"] }),
    );

    let voided = budget.add(&checking, "expense", "25.00", "2026-11-12", Some(&groceries));
    budget.call(
        "update_transaction",
        json!({ "request": { "id": voided["id"], "status": "void" },
                "expected_row_version": voided["row_version"] }),
    );

    Fixture { budget, checking, groceries, household, parent_id }
}

#[test]
fn a_split_counts_once_and_a_void_not_at_all_in_the_balance() {
    let f = fixture();
    // 1000 - 70, once; the $25 void moves nothing.
    assert_eq!(f.budget.balance(&f.checking), d("930.00"));
    let all = f.budget.call("get_accounts", json!(null));
    assert_eq!(money(&all[0]["balance"]), d("930.00"));
}

#[test]
fn spending_by_category_counts_the_parts_not_the_parent() {
    let f = fixture();
    let rows = f.budget.call(
        "get_spending_by_category",
        json!({ "startDate": "2026-11-01", "endDate": "2026-11-30" }),
    );
    let rows = rows.as_array().unwrap();
    let total: Decimal = rows.iter().map(|r| money(&r["total"])).sum();
    assert_eq!(total, d("70.00"), "the $70 once, and nothing of the void: {rows:?}");
    let of = |id: &str| rows.iter().find(|r| r["category_id"] == id).map(|r| money(&r["total"]));
    assert_eq!(of(&f.groceries), Some(d("30.00")));
    assert_eq!(of(&f.household), Some(d("40.00")));
}

#[test]
fn monthly_trends_and_cash_flow_count_seventy_once() {
    let f = fixture();
    let trends = f.budget.call("get_monthly_trends", json!({ "months": 12 }));
    let november = trends
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["month"] == "Nov" && t["year"] == 2026)
        .expect("a November row");
    assert_eq!(money(&november["expenses"]), d("70.00"));
    assert_eq!(money(&november["net"]), d("-70.00"));

    let flow = f.budget.call(
        "get_cash_flow_report",
        json!({ "startDate": "2026-11-01", "endDate": "2026-11-30" }),
    );
    assert_eq!(money(&flow["total_expenses"]), d("70.00"));
    let last = flow["daily_balances"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(money(&last["balance"]), d("930.00"));
}

#[test]
fn budgets_count_the_parts_and_ignore_the_void() {
    let f = fixture();
    for (category, amount) in [(&f.groceries, "100.00"), (&f.household, "100.00")] {
        f.budget.call(
            "create_budget",
            json!({ "request": { "name": "b", "category_id": category, "amount": amount,
                    "period": "monthly", "start_date": "2026-11-01" } }),
        );
    }
    let statuses = f.budget.call("get_budget_status", json!({ "asOfDate": "2026-11-20" }));
    let spent = |id: &str| {
        statuses
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["budget"]["category_id"] == id)
            .map(|s| money(&s["spent"]))
            .unwrap()
    };
    // Groceries: the $30 part only — not the $70 parent, not the $25 void.
    assert_eq!(spent(&f.groceries), d("30.00"));
    assert_eq!(spent(&f.household), d("40.00"));
}

#[test]
fn the_calendar_shows_what_counts() {
    let f = fixture();
    let events = f.budget.call(
        "get_calendar_events",
        json!({ "startDate": "2026-11-01", "endDate": "2026-11-30" }),
    );
    let events = events.as_array().unwrap();
    let total: Decimal = events
        .iter()
        .filter(|e| e["transaction_type"] == "expense")
        .map(|e| money(&e["amount"]))
        .sum();
    assert_eq!(total, d("70.00"), "{events:?}");
    assert!(events.iter().all(|e| e["id"] != f.parent_id.as_str()), "the parent is shown as its parts");
}

#[test]
fn the_transactions_summary_counts_seventy_once() {
    let f = fixture();
    let page = f.budget.call(
        "get_transactions_page",
        json!({ "filter": {}, "page": { "offset": 0, "limit": 50 } }),
    );
    // Every row is listed — parent, both parts and the void — but only what
    // counts is totalled.
    assert_eq!(page["total_count"], 4);
    assert_eq!(money(&page["totals"]["expenses"]), d("70.00"));
    assert_eq!(money(&page["totals"]["income"]), d("0"));
    assert_eq!(money(&page["totals"]["net"]), d("-70.00"));
}

#[test]
fn voiding_a_split_purchase_voids_its_parts() {
    let f = fixture();
    let parent = f.budget.call("get_transaction", json!({ "id": f.parent_id }));
    f.budget.call(
        "update_transaction",
        json!({ "request": { "id": f.parent_id, "status": "void" },
                "expected_row_version": parent["row_version"] }),
    );
    assert_eq!(f.budget.balance(&f.checking), d("1000.00"));
    let parts = f.budget.call("get_split_parts", json!({ "parentTransactionId": f.parent_id }));
    assert!(parts.as_array().unwrap().iter().all(|p| p["status"] == "void"));
}

#[test]
fn transfers_move_balances_but_are_neither_income_nor_expense() {
    let budget = Budget::new();
    let checking = budget.account("Checking", "500.00");
    let savings = budget.account("Savings", "0.00");
    budget.call(
        "create_transfer",
        json!({ "request": { "from_account_id": checking, "to_account_id": savings,
                "amount": "120.00", "date": "2026-11-05" } }),
    );
    assert_eq!(budget.balance(&checking), d("380.00"));
    assert_eq!(budget.balance(&savings), d("120.00"));

    let page = budget.call("get_transactions_page", json!({ "page": { "offset": 0, "limit": 10 } }));
    assert_eq!(money(&page["totals"]["income"]), d("0"));
    assert_eq!(money(&page["totals"]["expenses"]), d("0"));
    let flow = budget.call(
        "get_cash_flow_report",
        json!({ "startDate": "2026-11-01", "endDate": "2026-11-30" }),
    );
    assert_eq!(money(&flow["net_cash_flow"]), d("0"));
    let last = flow["daily_balances"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(money(&last["balance"]), d("500.00"), "the two sides cancel out");
}

// ------------------------------------------------------------- cash flow

/// $200 at the start of November, $50 earned and $30 spent in it, and a large
/// amount of later activity that must not reach the November report.
#[test]
fn cash_flow_starts_from_the_balance_the_period_began_with() {
    let budget = Budget::new();
    let checking = budget.account("Checking", "150.00");
    let salary = budget.category("Salary", "income");
    let food = budget.category("Food", "expense");
    // Before the period: brings the opening to $200.
    budget.add(&checking, "income", "50.00", "2026-10-20", Some(&salary));
    // In the period.
    budget.add(&checking, "income", "50.00", "2026-11-03", Some(&salary));
    budget.add(&checking, "expense", "30.00", "2026-11-04", Some(&food));
    // After it.
    budget.add(&checking, "income", "1000.00", "2026-12-05", Some(&salary));
    budget.add(&checking, "expense", "500.00", "2026-12-06", Some(&food));

    let flow = budget.call(
        "get_cash_flow_report",
        json!({ "startDate": "2026-11-01", "endDate": "2026-11-30" }),
    );
    let days = flow["daily_balances"].as_array().unwrap();
    assert_eq!(money(&days[0]["balance"]), d("200.00"), "nothing happened on the 1st");
    assert_eq!(money(&days.last().unwrap()["balance"]), d("220.00"));
    assert_eq!(money(&flow["total_income"]), d("50.00"));
    assert_eq!(money(&flow["total_expenses"]), d("30.00"));
    assert_eq!(money(&flow["net_cash_flow"]), d("20.00"));

    let income = flow["income_by_category"].as_array().unwrap();
    assert_eq!(income.len(), 1, "{income:?}");
    assert_eq!(income[0]["category_id"].as_str(), Some(salary.as_str()));
    assert_eq!(money(&income[0]["total"]), d("50.00"));
    let expenses = flow["expenses_by_category"].as_array().unwrap();
    assert_eq!(expenses.len(), 1);
    assert_eq!(money(&expenses[0]["total"]), d("30.00"));
}

// -------------------------------------------------------------- balances

/// The quicker balance read against a recomputation from every row, one at a
/// time, through the posted rule — with amounts whose precision a float sum
/// would lose.
#[test]
fn quicker_balances_match_a_full_recomputation_to_the_last_digit() {
    let db = Database::in_memory().unwrap();
    let ids: Vec<String> = (0..4)
        .map(|i| {
            let a = Account::with_starting_balance(format!("A{i}"), AccountType::Checking, d("0.10"));
            db.with_connection(|c| repository::create_account(c, &a)).unwrap();
            a.id
        })
        .collect();

    db.with_connection(|conn| {
        for i in 0..3000u32 {
            let kind = match i % 7 {
                0 => TransactionType::Income,
                1 => TransactionType::Transfer,
                _ => TransactionType::Expense,
            };
            // Sixteen significant digits and odd scales: a float sum drifts.
            let amount = d(&format!("{}.{:04}", 1_000_000_000 + i * 7919, (i * 37) % 10_000));
            let mut tx = Transaction::new(
                ids[(i % 4) as usize].clone(),
                kind.clone(),
                amount,
                chrono::NaiveDate::from_ymd_opt(2026, 1 + i % 12, 1 + i % 28).unwrap(),
                format!("row {i}"),
            );
            if kind == TransactionType::Transfer {
                tx.transfer_direction = Some(if i % 2 == 0 {
                    TransferDirection::In
                } else {
                    TransferDirection::Out
                });
            }
            if i % 11 == 0 {
                tx.status = TransactionStatus::Void;
            }
            if i % 13 == 0 {
                tx.is_split = true;
            }
            repository::create_transaction(conn, &tx)?;
        }
        Ok(())
    })
    .unwrap();

    let all = db
        .with_connection(|c| repository::get_transactions(c, &TransactionFilter::default()))
        .unwrap();
    let accounts = db.with_connection(|c| repository::get_all_accounts(c)).unwrap();
    for account in accounts {
        let expected: Decimal = d("0.10")
            + all
                .iter()
                .filter(|t| t.account_id == account.id)
                .map(Transaction::balance_effect)
                .sum::<Decimal>();
        assert_eq!(account.balance, expected, "{}", account.name);
        let single = db.with_connection(|c| repository::get_account(c, &account.id)).unwrap();
        assert_eq!(single.balance, expected);
    }
}
