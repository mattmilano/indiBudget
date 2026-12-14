//! Rollover: what a budget leaves unspent carries into its next period, but
//! only when the budget says so.
//!
//! The budget form has offered the setting for a long time; until now it was
//! saved and then ignored. Every figure below is worked out by hand.

mod common;

use common::*;
use indibudget_lib::database::{repository, Database};
use indibudget_lib::models::*;
use indibudget_lib::services::reports::calculate_budget_status;
use rust_decimal::Decimal;

fn groceries_budget(db: &Database, category: &str, amount: &str, period: BudgetPeriod, start: &str, rollover: bool) -> Budget {
    let mut budget = Budget::new("Groceries".into(), category.to_string(), dec(amount), period, date(start));
    budget.rollover = rollover;
    db.with_connection(|c| repository::create_budget(c, &budget)).unwrap();
    budget
}

/// Both the screen's path and the plain calculation, which must agree.
fn status(db: &Database, budget: &Budget, as_of: &str) -> BudgetStatus {
    let statuses = indibudget_lib::boundary::registry::dispatch(
        &indibudget_lib::boundary::commands::build_registry(),
        &indibudget_lib::boundary::registry::BoundaryCtx::new(
            db,
            &indibudget_lib::boundary::Actor::local_owner(),
            &indibudget_lib::boundary::SharedState::new(),
        ),
        indibudget_lib::boundary::Request::new("get_budget_status", serde_json::json!({ "asOfDate": as_of })),
    );
    let from_screen: Vec<BudgetStatus> = match statuses {
        indibudget_lib::boundary::Response::Ok { value } => serde_json::from_value(value).unwrap(),
        indibudget_lib::boundary::Response::Err { sentence, .. } => panic!("{sentence}"),
    };
    let from_screen = from_screen.into_iter().find(|s| s.budget.id == budget.id).unwrap();

    let categories = db.with_connection(|c| repository::get_all_categories(c)).unwrap();
    let plain = calculate_budget_status(budget, &all_transactions(db), &categories, date(as_of));
    assert_eq!(from_screen.spent, plain.spent);
    assert_eq!(from_screen.rolled_over, plain.rolled_over);
    assert_eq!(from_screen.remaining, plain.remaining);
    from_screen
}

#[test]
fn unspent_money_carries_into_the_next_month_when_rollover_is_on() {
    let db = db();
    let checking = new_account(&db, "Checking", AccountType::Checking, "0");
    let food = new_category(&db, "Food", CategoryType::Expense, "#22aa22");
    let budget = groceries_budget(&db, &food, "100.00", BudgetPeriod::Monthly, "2026-09-01", true);

    add_expense(&db, &checking, "60.00", "2026-09-30", "Shop", Some(&food));
    add_expense(&db, &checking, "25.00", "2026-10-01", "Shop", Some(&food));

    // September: 100 - 60 = 40 left, carried into October.
    let october = status(&db, &budget, "2026-10-15");
    assert_eq!(october.rolled_over, dec("40.00"));
    assert_eq!(october.spent, dec("25.00"));
    assert_eq!(october.remaining, dec("115.00"));
    assert!(!october.is_over_budget);
    assert!((october.percentage_used - 25.0 / 140.0 * 100.0).abs() < 1e-9);

    // October leaves 140 - 25 = 115 for November.
    let november = status(&db, &budget, "2026-11-02");
    assert_eq!(november.rolled_over, dec("115.00"));
    assert_eq!(november.remaining, dec("215.00"));
}

#[test]
fn the_carry_crosses_the_year_boundary() {
    let db = db();
    let checking = new_account(&db, "Checking", AccountType::Checking, "0");
    let food = new_category(&db, "Food", CategoryType::Expense, "#22aa22");
    let monthly = groceries_budget(&db, &food, "100.00", BudgetPeriod::Monthly, "2025-12-01", true);

    add_expense(&db, &checking, "30.00", "2025-12-31", "New Year's Eve", Some(&food));
    add_expense(&db, &checking, "10.00", "2026-01-01", "New Year's Day", Some(&food));

    let january = status(&db, &monthly, "2026-01-10");
    assert_eq!(january.period_start, date("2026-01-01"));
    assert_eq!(january.rolled_over, dec("70.00"));
    assert_eq!(january.spent, dec("10.00"));
    assert_eq!(january.remaining, dec("160.00"));
}

#[test]
fn a_yearly_budget_carries_into_the_next_year() {
    let db = db();
    let checking = new_account(&db, "Checking", AccountType::Checking, "0");
    let gifts = new_category(&db, "Gifts", CategoryType::Expense, "#aa2222");
    let yearly = groceries_budget(&db, &gifts, "1200.00", BudgetPeriod::Yearly, "2025-01-01", true);

    add_expense(&db, &checking, "1000.00", "2025-12-20", "Presents", Some(&gifts));

    let next_year = status(&db, &yearly, "2026-03-01");
    assert_eq!(next_year.rolled_over, dec("200.00"));
    assert_eq!(next_year.remaining, dec("1400.00"));
}

#[test]
fn nothing_carries_when_rollover_is_off() {
    let db = db();
    let checking = new_account(&db, "Checking", AccountType::Checking, "0");
    let food = new_category(&db, "Food", CategoryType::Expense, "#22aa22");
    let budget = groceries_budget(&db, &food, "100.00", BudgetPeriod::Monthly, "2025-12-01", false);

    add_expense(&db, &checking, "30.00", "2025-12-31", "Shop", Some(&food));
    add_expense(&db, &checking, "10.00", "2026-01-01", "Shop", Some(&food));

    let january = status(&db, &budget, "2026-01-10");
    assert_eq!(january.rolled_over, Decimal::ZERO);
    assert_eq!(january.remaining, dec("90.00"));
}

#[test]
fn overspending_is_not_carried_forward_as_a_debt() {
    let db = db();
    let checking = new_account(&db, "Checking", AccountType::Checking, "0");
    let food = new_category(&db, "Food", CategoryType::Expense, "#22aa22");
    let budget = groceries_budget(&db, &food, "100.00", BudgetPeriod::Monthly, "2026-09-01", true);

    add_expense(&db, &checking, "150.00", "2026-09-10", "Party", Some(&food));
    add_expense(&db, &checking, "20.00", "2026-10-05", "Shop", Some(&food));

    let october = status(&db, &budget, "2026-10-15");
    assert_eq!(october.rolled_over, Decimal::ZERO);
    assert_eq!(october.remaining, dec("80.00"));
    // October then leaves 80 for November.
    assert_eq!(status(&db, &budget, "2026-11-01").rolled_over, dec("80.00"));
}

#[test]
fn the_first_period_has_nothing_to_carry() {
    let db = db();
    let food = new_category(&db, "Food", CategoryType::Expense, "#22aa22");
    let budget = groceries_budget(&db, &food, "100.00", BudgetPeriod::Monthly, "2026-11-01", true);
    let first = status(&db, &budget, "2026-11-20");
    assert_eq!(first.rolled_over, Decimal::ZERO);
    assert_eq!(first.remaining, dec("100.00"));
}
