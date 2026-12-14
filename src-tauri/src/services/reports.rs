use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

use crate::models::{
    Budget, BudgetPeriod, BudgetStatus, Category, Flow, Transaction,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpendingByCategory {
    pub category_id: String,
    pub category_name: String,
    pub category_color: String,
    pub total: Decimal,
    pub percentage: f64,
    pub transaction_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonthlyTrend {
    pub month: String,
    pub year: i32,
    pub income: Decimal,
    pub expenses: Decimal,
    pub net: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyBalance {
    pub date: NaiveDate,
    pub balance: Decimal,
    pub income: Decimal,
    pub expenses: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashFlowReport {
    pub period_start: NaiveDate,
    pub period_end: NaiveDate,
    pub total_income: Decimal,
    pub total_expenses: Decimal,
    pub net_cash_flow: Decimal,
    pub income_by_category: Vec<SpendingByCategory>,
    pub expenses_by_category: Vec<SpendingByCategory>,
    pub daily_balances: Vec<DailyBalance>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncomeVsExpenses {
    pub period: String,
    pub income: Decimal,
    pub expenses: Decimal,
    pub savings_rate: f64,
}

/// Expenses per category. Only posted rows count; see the posted rule in
/// `models::transaction`.
pub fn calculate_spending_by_category(
    transactions: &[Transaction],
    categories: &[Category],
) -> Vec<SpendingByCategory> {
    group_by_category(
        transactions.iter().filter_map(|tx| match tx.flow() {
            Flow::Expense(amount) => Some((tx.category_id.as_deref(), amount)),
            _ => None,
        }),
        categories,
    )
}

/// Income per category, the counterpart of `calculate_spending_by_category`.
pub fn calculate_income_by_category(
    transactions: &[Transaction],
    categories: &[Category],
) -> Vec<SpendingByCategory> {
    group_by_category(
        transactions.iter().filter_map(|tx| match tx.flow() {
            Flow::Income(amount) => Some((tx.category_id.as_deref(), amount)),
            _ => None,
        }),
        categories,
    )
}

/// Total some amounts by category, largest first, with each one's share.
fn group_by_category<'a>(
    amounts: impl Iterator<Item = (Option<&'a str>, Decimal)>,
    categories: &[Category],
) -> Vec<SpendingByCategory> {
    let category_map: HashMap<&str, &Category> =
        categories.iter().map(|c| (c.id.as_str(), c)).collect();

    let mut grouped: HashMap<String, (Decimal, usize)> = HashMap::new();
    let mut total = Decimal::ZERO;
    for (category_id, amount) in amounts {
        let entry = grouped
            .entry(category_id.unwrap_or("uncategorized").to_string())
            .or_insert((Decimal::ZERO, 0));
        entry.0 += amount;
        entry.1 += 1;
        total += amount;
    }

    let mut result: Vec<SpendingByCategory> = grouped
        .into_iter()
        .map(|(cat_id, (amount, count))| {
            let (name, color) = if cat_id == "uncategorized" {
                ("Uncategorized".to_string(), "#6b7280".to_string())
            } else {
                category_map
                    .get(cat_id.as_str())
                    .map(|c| (c.name.clone(), c.color.clone()))
                    .unwrap_or_else(|| ("Unknown".to_string(), "#6b7280".to_string()))
            };

            SpendingByCategory {
                category_id: cat_id,
                category_name: name,
                category_color: color,
                total: amount,
                percentage: ratio_percent(amount, total),
                transaction_count: count,
            }
        })
        .collect();

    result.sort_by(|a, b| b.total.cmp(&a.total));
    result
}

/// `part` as a percentage of `whole`, for display. Zero when `whole` is.
fn ratio_percent(part: Decimal, whole: Decimal) -> f64 {
    if whole.is_zero() {
        return 0.0;
    }
    let ratio = part / whole * Decimal::ONE_HUNDRED;
    ratio.try_into().unwrap_or(0.0)
}

pub fn calculate_monthly_trends(transactions: &[Transaction], months: usize) -> Vec<MonthlyTrend> {
    let mut monthly: HashMap<(i32, u32), (Decimal, Decimal)> = HashMap::new();

    for tx in transactions {
        let flow = tx.flow();
        if flow == Flow::Neither {
            continue;
        }
        let key = (tx.date.year(), tx.date.month());
        let entry = monthly.entry(key).or_insert((Decimal::ZERO, Decimal::ZERO));
        match flow {
            Flow::Income(amount) => entry.0 += amount,
            Flow::Expense(amount) => entry.1 += amount,
            Flow::Neither => {}
        }
    }

    let mut result: Vec<MonthlyTrend> = monthly
        .into_iter()
        .map(|((year, month), (income, expenses))| {
            let month_name = match month {
                1 => "Jan",
                2 => "Feb",
                3 => "Mar",
                4 => "Apr",
                5 => "May",
                6 => "Jun",
                7 => "Jul",
                8 => "Aug",
                9 => "Sep",
                10 => "Oct",
                11 => "Nov",
                12 => "Dec",
                _ => "Unknown",
            };

            MonthlyTrend {
                month: month_name.to_string(),
                year,
                income,
                expenses,
                net: income - expenses,
            }
        })
        .collect();

    result.sort_by(|a, b| {
        let a_key = (a.year, month_to_num(&a.month));
        let b_key = (b.year, month_to_num(&b.month));
        a_key.cmp(&b_key)
    });

    if result.len() > months {
        result = result.into_iter().rev().take(months).collect();
        result.reverse();
    }

    result
}

fn month_to_num(month: &str) -> u32 {
    match month {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => 0,
    }
}

/// Cash flow over a period.
///
/// `starting_balance` is what the accounts held at the start of `start_date`,
/// before anything dated in the period — not today's balance, which already
/// includes the period and anything after it.
pub fn calculate_cash_flow(
    transactions: &[Transaction],
    categories: &[Category],
    start_date: NaiveDate,
    end_date: NaiveDate,
    starting_balance: Decimal,
) -> CashFlowReport {
    calculate_cash_flow_for(transactions, categories, start_date, end_date, starting_balance, |_| true)
}

/// As `calculate_cash_flow`, with the running balance following only the rows
/// `in_balance` accepts — the accounts `starting_balance` was taken over —
/// while income and expenses still cover every row given.
pub fn calculate_cash_flow_for(
    transactions: &[Transaction],
    categories: &[Category],
    start_date: NaiveDate,
    end_date: NaiveDate,
    starting_balance: Decimal,
    in_balance: impl Fn(&Transaction) -> bool,
) -> CashFlowReport {
    let in_period: Vec<Transaction> = transactions
        .iter()
        .filter(|tx| tx.date >= start_date && tx.date <= end_date && tx.is_posted())
        .cloned()
        .collect();

    let mut total_income = Decimal::ZERO;
    let mut total_expenses = Decimal::ZERO;
    // Per day: income, expenses, and how the balance moved.
    let mut daily_map: HashMap<NaiveDate, (Decimal, Decimal, Decimal)> = HashMap::new();
    for tx in &in_period {
        let entry = daily_map
            .entry(tx.date)
            .or_insert((Decimal::ZERO, Decimal::ZERO, Decimal::ZERO));
        match tx.flow() {
            Flow::Income(amount) => {
                total_income += amount;
                entry.0 += amount;
            }
            Flow::Expense(amount) => {
                total_expenses += amount;
                entry.1 += amount;
            }
            Flow::Neither => {}
        }
        // Transfers move the balance line, in their stored direction; between
        // two of the accounts it follows, the two sides cancel out.
        if in_balance(tx) {
            entry.2 += tx.balance_effect();
        }
    }

    let income_by_category = calculate_income_by_category(&in_period, categories);
    let expenses_by_category = calculate_spending_by_category(&in_period, categories);

    let mut daily_balances: Vec<DailyBalance> = Vec::new();
    let mut running_balance = starting_balance;
    let mut current = start_date;

    while current <= end_date {
        let (income, expenses, moved) = daily_map
            .get(&current)
            .copied()
            .unwrap_or((Decimal::ZERO, Decimal::ZERO, Decimal::ZERO));
        running_balance += moved;

        daily_balances.push(DailyBalance {
            date: current,
            balance: running_balance,
            income,
            expenses,
        });

        match current.succ_opt() {
            Some(next) => current = next,
            None => break,
        }
    }

    CashFlowReport {
        period_start: start_date,
        period_end: end_date,
        total_income,
        total_expenses,
        net_cash_flow: total_income - total_expenses,
        income_by_category,
        expenses_by_category,
        daily_balances,
    }
}

/// Where a budget stands on a date, from a list of transactions.
///
/// Builds the day-by-day spending the budget reads and hands it to
/// [`budget_status_from_spending`], which the budget screen's own query feeds
/// directly — so both reach the same figures by the same arithmetic.
pub fn calculate_budget_status(
    budget: &Budget,
    transactions: &[Transaction],
    categories: &[Category],
    as_of_date: NaiveDate,
) -> BudgetStatus {
    let mut daily: BTreeMap<NaiveDate, Decimal> = BTreeMap::new();
    for tx in transactions {
        if tx.category_id.as_ref() != Some(&budget.category_id) {
            continue;
        }
        if let Flow::Expense(amount) = tx.flow() {
            *daily.entry(tx.date).or_insert(Decimal::ZERO) += amount;
        }
    }
    let category = categories.iter().find(|c| c.id == budget.category_id);
    budget_status_from_spending(budget, &daily, category, as_of_date)
}

/// The first day a budget's figures can depend on: the start of its current
/// period, or for a budget that rolls over, the start of its very first one.
pub fn budget_reads_from(budget: &Budget, as_of_date: NaiveDate) -> NaiveDate {
    let (current_start, _) = get_budget_period_dates(budget, as_of_date);
    if budget.rollover {
        get_budget_period_dates(budget, budget.start_date).0.min(current_start)
    } else {
        current_start
    }
}

/// The last day a budget's figures can depend on.
pub fn budget_reads_to(budget: &Budget, as_of_date: NaiveDate) -> NaiveDate {
    get_budget_period_dates(budget, as_of_date).1
}

/// Where a budget stands on a date, given its category's posted spending per
/// day — which must cover [`budget_reads_from`] to [`budget_reads_to`].
pub fn budget_status_from_spending(
    budget: &Budget,
    daily_spending: &BTreeMap<NaiveDate, Decimal>,
    category: Option<&Category>,
    as_of_date: NaiveDate,
) -> BudgetStatus {
    let (period_start, period_end) = get_budget_period_dates(budget, as_of_date);
    let spent = spent_between(daily_spending, period_start, period_end);

    let rolled_over = if budget.rollover {
        carried_into(budget, daily_spending, period_start)
    } else {
        Decimal::ZERO
    };
    let available = budget.amount + rolled_over;

    BudgetStatus {
        budget: budget.clone(),
        category_name: category
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "Unknown".to_string()),
        category_color: category
            .map(|c| c.color.clone())
            .unwrap_or_else(|| "#6b7280".to_string()),
        spent,
        remaining: available - spent,
        percentage_used: ratio_percent(spent, available),
        period_start,
        period_end,
        is_over_budget: spent > available,
        rolled_over,
    }
}

fn spent_between(daily: &BTreeMap<NaiveDate, Decimal>, start: NaiveDate, end: NaiveDate) -> Decimal {
    if start > end {
        return Decimal::ZERO;
    }
    daily.range(start..=end).map(|(_, amount)| *amount).sum()
}

/// What a rollover budget brings into the period starting `period_start`.
///
/// Walks every period from the one the budget started in. Each period has its
/// own amount plus whatever the one before left unspent; whatever it leaves
/// unspent in turn goes on to the next. Overspending is not carried forward as
/// a debt — a period that overspends simply passes nothing on.
fn carried_into(
    budget: &Budget,
    daily: &BTreeMap<NaiveDate, Decimal>,
    period_start: NaiveDate,
) -> Decimal {
    // A weekly budget over a century is about five thousand periods; anything
    // beyond that is a date typed wrongly, not history worth walking.
    const MOST_PERIODS: usize = 10_000;

    let mut carry = Decimal::ZERO;
    let (mut start, mut end) = get_budget_period_dates(budget, budget.start_date);
    for _ in 0..MOST_PERIODS {
        if start >= period_start {
            break;
        }
        let spent = spent_between(daily, start, end);
        carry = (budget.amount + carry - spent).max(Decimal::ZERO);
        match end.succ_opt() {
            Some(next) => (start, end) = get_budget_period_dates(budget, next),
            None => break,
        }
    }
    carry
}

fn get_budget_period_dates(budget: &Budget, as_of_date: NaiveDate) -> (NaiveDate, NaiveDate) {
    match budget.period {
        BudgetPeriod::Weekly => {
            let weekday = as_of_date.weekday().num_days_from_monday();
            let start = as_of_date - chrono::Duration::days(weekday as i64);
            let end = start + chrono::Duration::days(6);
            (start, end)
        }
        BudgetPeriod::Biweekly => {
            let days_since_start = (as_of_date - budget.start_date).num_days();
            // Euclidean, so a date before the start falls in the fortnight
            // before it rather than being rounded into the first one.
            let period_num = days_since_start.div_euclid(14);
            let start = budget.start_date + chrono::Duration::days(period_num * 14);
            let end = start + chrono::Duration::days(13);
            (start, end)
        }
        BudgetPeriod::Monthly => {
            // First day of current month - always valid for valid as_of_date
            let start = NaiveDate::from_ymd_opt(as_of_date.year(), as_of_date.month(), 1)
                .unwrap_or(as_of_date);
            // Last day of current month: go to first of next month, subtract 1 day
            let end = if as_of_date.month() == 12 {
                NaiveDate::from_ymd_opt(as_of_date.year() + 1, 1, 1)
            } else {
                NaiveDate::from_ymd_opt(as_of_date.year(), as_of_date.month() + 1, 1)
            }
            .map(|d| d - chrono::Duration::days(1))
            .unwrap_or(as_of_date);
            (start, end)
        }
        BudgetPeriod::Quarterly => {
            let quarter = (as_of_date.month() - 1) / 3;
            let start_month = quarter * 3 + 1;
            let start =
                NaiveDate::from_ymd_opt(as_of_date.year(), start_month, 1).unwrap_or(as_of_date);
            let end_month = start_month + 2;
            let end = if end_month == 12 {
                NaiveDate::from_ymd_opt(as_of_date.year() + 1, 1, 1)
            } else {
                NaiveDate::from_ymd_opt(as_of_date.year(), end_month + 1, 1)
            }
            .map(|d| d - chrono::Duration::days(1))
            .unwrap_or(as_of_date);
            (start, end)
        }
        BudgetPeriod::Yearly => {
            let start = NaiveDate::from_ymd_opt(as_of_date.year(), 1, 1).unwrap_or(as_of_date);
            let end = NaiveDate::from_ymd_opt(as_of_date.year(), 12, 31).unwrap_or(as_of_date);
            (start, end)
        }
    }
}

pub fn calculate_projected_balance(
    current_balance: Decimal,
    transactions: &[Transaction],
    target_date: NaiveDate,
) -> Decimal {
    let today = chrono::Utc::now().date_naive();

    let future_transactions: Decimal = transactions
        .iter()
        .filter(|tx| tx.date > today && tx.date <= target_date)
        .map(|tx| match tx.flow() {
            Flow::Income(amount) => amount,
            Flow::Expense(amount) => -amount,
            Flow::Neither => Decimal::ZERO,
        })
        .sum();

    current_balance + future_transactions
}
