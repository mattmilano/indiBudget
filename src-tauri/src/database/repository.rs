use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, Row};
use rust_decimal::Decimal;
use std::str::FromStr;

use super::{DatabaseError, DbResult};
use crate::models::*;

fn parse_decimal(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap_or(Decimal::ZERO)
}

fn parse_datetime(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

fn parse_date(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap_or_else(|_| Utc::now().date_naive())
}

fn account_from_row(row: &Row) -> rusqlite::Result<Account> {
    let starting_balance = parse_decimal(&row.get::<_, String>(3)?);
    Ok(Account {
        id: row.get(0)?,
        name: row.get(1)?,
        account_type: AccountType::from_str(row.get::<_, String>(2)?.as_str()),
        starting_balance,
        balance: starting_balance, // Will be recomputed by get_account/get_all_accounts
        currency: row.get(4)?,
        institution: row.get(5)?,
        account_number_last4: row.get(6)?,
        is_active: row.get::<_, i32>(7)? == 1,
        created_at: parse_datetime(&row.get::<_, String>(8)?),
        updated_at: parse_datetime(&row.get::<_, String>(9)?),
        row_version: row.get(10)?,
    })
}

fn transaction_from_row(row: &Row) -> rusqlite::Result<Transaction> {
    // Handle potentially NULL columns gracefully
    let status_str: Option<String> = row.get(9)?;
    let status = status_str
        .map(|s| TransactionStatus::from_str(&s))
        .unwrap_or(TransactionStatus::Cleared);

    let created_at_str: Option<String> = row.get(16)?;
    let updated_at_str: Option<String> = row.get(17)?;

    Ok(Transaction {
        id: row.get(0)?,
        account_id: row.get(1)?,
        transaction_type: TransactionType::from_str(row.get::<_, String>(2)?.as_str()),
        amount: parse_decimal(&row.get::<_, String>(3)?),
        date: parse_date(&row.get::<_, String>(4)?),
        description: row.get(5)?,
        category_id: row.get(6)?,
        payee: row.get(7)?,
        notes: row.get(8)?,
        status,
        is_split: row.get::<_, i32>(10).unwrap_or(0) == 1,
        parent_transaction_id: row.get(11)?,
        recurring_id: row.get(12)?,
        transfer_account_id: row.get(13)?,
        transfer_pair_id: row.get(14)?,
        imported_id: row.get(15)?,
        created_at: created_at_str
            .map(|s| parse_datetime(&s))
            .unwrap_or_else(Utc::now),
        updated_at: updated_at_str
            .map(|s| parse_datetime(&s))
            .unwrap_or_else(Utc::now),
        row_version: row.get(18)?,
        transfer_direction: row
            .get::<_, Option<String>>(19)?
            .as_deref()
            .and_then(TransferDirection::parse),
        provider_transaction_id: row.get(20)?,
    })
}

fn category_from_row(row: &Row) -> rusqlite::Result<Category> {
    Ok(Category {
        id: row.get(0)?,
        name: row.get(1)?,
        category_type: CategoryType::from_str(row.get::<_, String>(2)?.as_str()),
        color: row.get(3)?,
        icon: row.get(4)?,
        parent_id: row.get(5)?,
        is_system: row.get::<_, i32>(6)? == 1,
        is_active: row.get::<_, i32>(7)? == 1,
        created_at: parse_datetime(&row.get::<_, String>(8)?),
        updated_at: parse_datetime(&row.get::<_, String>(9)?),
        row_version: row.get(10)?,
    })
}

fn budget_from_row(row: &Row) -> rusqlite::Result<Budget> {
    let end_date: Option<String> = row.get(6)?;
    Ok(Budget {
        id: row.get(0)?,
        name: row.get(1)?,
        category_id: row.get(2)?,
        amount: parse_decimal(&row.get::<_, String>(3)?),
        period: BudgetPeriod::from_str(row.get::<_, String>(4)?.as_str()),
        start_date: parse_date(&row.get::<_, String>(5)?),
        end_date: end_date.map(|s| parse_date(&s)),
        rollover: row.get::<_, i32>(7)? == 1,
        is_active: row.get::<_, i32>(8)? == 1,
        created_at: parse_datetime(&row.get::<_, String>(9)?),
        updated_at: parse_datetime(&row.get::<_, String>(10)?),
        row_version: row.get(11)?,
    })
}

fn recurring_from_row(row: &Row) -> rusqlite::Result<RecurringTransaction> {
    let end_date: Option<String> = row.get(9)?;
    Ok(RecurringTransaction {
        id: row.get(0)?,
        account_id: row.get(1)?,
        transaction_type: TransactionType::from_str(row.get::<_, String>(2)?.as_str()),
        amount: parse_decimal(&row.get::<_, String>(3)?),
        description: row.get(4)?,
        category_id: row.get(5)?,
        payee: row.get(6)?,
        frequency: RecurrenceFrequency::from_str(row.get::<_, String>(7)?.as_str()),
        start_date: parse_date(&row.get::<_, String>(8)?),
        end_date: end_date.map(|s| parse_date(&s)),
        next_occurrence: parse_date(&row.get::<_, String>(10)?),
        day_of_month: row.get(11)?,
        day_of_week: row.get(12)?,
        auto_post: row.get::<_, i32>(13)? == 1,
        reminder_days: row.get(14)?,
        is_active: row.get::<_, i32>(15)? == 1,
        created_at: parse_datetime(&row.get::<_, String>(16)?),
        updated_at: parse_datetime(&row.get::<_, String>(17)?),
        row_version: row.get(18)?,
    })
}

fn goal_from_row(row: &Row) -> rusqlite::Result<SavingsGoal> {
    let target_date: Option<String> = row.get(4)?;
    Ok(SavingsGoal {
        id: row.get(0)?,
        name: row.get(1)?,
        goal_type: GoalType::from_str(row.get::<_, String>(2)?.as_str()),
        target_amount: parse_decimal(&row.get::<_, String>(3)?),
        current_amount: parse_decimal(&row.get::<_, String>(5)?),
        target_date: target_date.map(|s| parse_date(&s)),
        account_id: row.get(6)?,
        color: row.get(7)?,
        icon: row.get(8)?,
        notes: row.get(9)?,
        status: GoalStatus::from_str(row.get::<_, String>(10)?.as_str()),
        created_at: parse_datetime(&row.get::<_, String>(11)?),
        updated_at: parse_datetime(&row.get::<_, String>(12)?),
        row_version: row.get(13)?,
    })
}

// Account Repository
pub fn create_account(conn: &Connection, account: &Account) -> DbResult<()> {
    conn.execute(
        "INSERT INTO accounts (id, name, account_type, starting_balance, currency, institution, account_number_last4, is_active, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            account.id,
            account.name,
            account.account_type.as_str(),
            account.starting_balance.to_string(),
            account.currency,
            account.institution,
            account.account_number_last4,
            account.is_active as i32,
            account.created_at.to_rfc3339(),
            account.updated_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

// ------------------------------------------------------------------ balances
//
// A balance is the opening balance plus the balance effect of every posted row
// (see the posted rule in `models::transaction`). Amounts are decimal text, so
// they are summed here as `Decimal` rather than by SQLite, whose SUM would turn
// them into floating point.
//
// Every screen asks for balances, and while one request holds the connection
// every other waits — including other people's, when sharing. So the read
// takes only the four columns it needs, skips rows that do not count in SQL,
// and borrows each value from SQLite rather than copying it into a new string
// per row. Measured over 20,000 rows that is quicker than letting SQLite group
// the amounts first (its sort costs more than it saves) and quicker than
// copying the rows out to add up after letting go of the connection.

/// Each account's movement from its opening balance, optionally for one
/// account and only from rows dated before a day.
pub fn read_balance_deltas(
    conn: &Connection,
    account_id: Option<&str>,
    before: Option<NaiveDate>,
) -> DbResult<std::collections::HashMap<String, Decimal>> {
    let mut sql = format!(
        "SELECT account_id, transaction_type, transfer_direction, amount
         FROM transactions WHERE {POSTED_SQL}"
    );
    let mut values: Vec<SqlValue> = Vec::new();
    if let Some(id) = account_id {
        values.push(SqlValue::Text(id.to_string()));
        sql.push_str(&format!(" AND account_id = ?{}", values.len()));
    }
    if let Some(day) = before {
        values.push(SqlValue::Text(day.format("%Y-%m-%d").to_string()));
        sql.push_str(&format!(" AND date < ?{}", values.len()));
    }

    let mut stmt = conn.prepare_cached(&sql)?;
    let mut rows = stmt.query(params_from_iter(values))?;
    let mut deltas: std::collections::HashMap<String, Decimal> = std::collections::HashMap::new();
    while let Some(row) = rows.next()? {
        let account = text(row, 0)?;
        let direction = row
            .get_ref(2)?
            .as_str_or_null()
            .map_err(|e| DatabaseError::Sqlite(e.into()))?
            .and_then(TransferDirection::parse);
        // The SQL kept posted rows only; the rule is applied again through
        // the one function that knows it, so the sign is decided in one place.
        let effect = posted_balance_effect(
            text(row, 1)?,
            false,
            TransactionStatus::Cleared.as_str(),
            direction,
            parse_decimal(text(row, 3)?),
        );
        match deltas.get_mut(account) {
            Some(delta) => *delta += effect,
            None => {
                deltas.insert(account.to_string(), effect);
            }
        }
    }
    Ok(deltas)
}

/// A text column borrowed from the row rather than copied.
fn text<'r>(row: &'r Row, index: usize) -> DbResult<&'r str> {
    row.get_ref(index)?
        .as_str()
        .map_err(|e| DatabaseError::Sqlite(e.into()))
}

/// How far an account has moved from its opening balance.
pub fn compute_account_balance(conn: &Connection, account_id: &str) -> DbResult<Decimal> {
    Ok(read_balance_deltas(conn, Some(account_id), None)?
        .remove(account_id)
        .unwrap_or(Decimal::ZERO))
}

/// How far every account has moved from its opening balance.
pub fn compute_all_account_balances(
    conn: &Connection,
) -> DbResult<std::collections::HashMap<String, Decimal>> {
    read_balance_deltas(conn, None, None)
}

const ACCOUNT_COLUMNS: &str = "id, name, account_type, starting_balance, currency, institution, account_number_last4, is_active, created_at, updated_at, row_version";

pub fn get_account(conn: &Connection, id: &str) -> DbResult<Account> {
    let mut account = conn
        .query_row(
            &format!("SELECT {ACCOUNT_COLUMNS} FROM accounts WHERE id = ?1"),
            [id],
            account_from_row,
        )
        .map_err(|_| DatabaseError::NotFound)?;

    let delta = compute_account_balance(conn, id)?;
    account.balance = account.starting_balance + delta;

    Ok(account)
}

fn read_active_accounts(conn: &Connection) -> DbResult<Vec<Account>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {ACCOUNT_COLUMNS} FROM accounts WHERE is_active = 1 ORDER BY name"
    ))?;
    let accounts = stmt
        .query_map([], account_from_row)?
        .filter_map(|r| r.ok())
        .collect();
    Ok(accounts)
}

pub fn get_all_accounts(conn: &Connection) -> DbResult<Vec<Account>> {
    let mut accounts = read_active_accounts(conn)?;
    let deltas = read_balance_deltas(conn, None, None)?;
    for account in &mut accounts {
        let delta = deltas.get(&account.id).copied().unwrap_or(Decimal::ZERO);
        account.balance = account.starting_balance + delta;
    }
    Ok(accounts)
}

/// What the active accounts held in total at the start of a day: their
/// opening balances plus every posted row dated before it.
pub fn total_balance_before(conn: &Connection, day: NaiveDate) -> DbResult<Decimal> {
    let accounts = read_active_accounts(conn)?;
    let deltas = read_balance_deltas(conn, None, Some(day))?;
    Ok(accounts
        .iter()
        .map(|a| a.starting_balance + deltas.get(&a.id).copied().unwrap_or(Decimal::ZERO))
        .sum())
}

/// The ids of the active accounts, for reports that follow their balances.
pub fn active_account_ids(conn: &Connection) -> DbResult<std::collections::HashSet<String>> {
    let mut stmt = conn.prepare("SELECT id FROM accounts WHERE is_active = 1")?;
    let ids = stmt
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(ids)
}

pub fn update_account(conn: &Connection, account: &Account) -> DbResult<()> {
    conn.execute(
        "UPDATE accounts SET name = ?1, account_type = ?2, starting_balance = ?3, currency = ?4, institution = ?5,
         account_number_last4 = ?6, is_active = ?7, updated_at = ?8 WHERE id = ?9",
        params![
            account.name,
            account.account_type.as_str(),
            account.starting_balance.to_string(),
            account.currency,
            account.institution,
            account.account_number_last4,
            account.is_active as i32,
            Utc::now().to_rfc3339(),
            account.id,
        ],
    )?;
    Ok(())
}

pub fn delete_account(conn: &Connection, id: &str) -> DbResult<()> {
    conn.execute(
        "UPDATE accounts SET is_active = 0, updated_at = ?1 WHERE id = ?2",
        params![Utc::now().to_rfc3339(), id],
    )?;
    Ok(())
}

// --------------------------------------------------------- all-or-nothing

/// Run `f` so that either everything it writes lands or none of it does.
///
/// A savepoint rather than BEGIN, so it nests: inside a transaction it is a
/// part that can be undone alone, and outside one it is the transaction. Every
/// caller holds the one connection's lock throughout, so nothing else can
/// interleave with the writes either.
pub fn all_or_nothing<T, E>(
    conn: &Connection,
    f: impl FnOnce(&Connection) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<DatabaseError>,
{
    conn.execute_batch("SAVEPOINT all_or_nothing")
        .map_err(|e| E::from(DatabaseError::Sqlite(e)))?;
    match f(conn) {
        Ok(value) => {
            conn.execute_batch("RELEASE SAVEPOINT all_or_nothing")
                .map_err(|e| E::from(DatabaseError::Sqlite(e)))?;
            Ok(value)
        }
        Err(e) => {
            // ROLLBACK TO undoes the writes; RELEASE then closes the savepoint,
            // which would otherwise leave a transaction open behind it.
            let _ = conn.execute_batch(
                "ROLLBACK TO SAVEPOINT all_or_nothing; RELEASE SAVEPOINT all_or_nothing",
            );
            Err(e)
        }
    }
}

// ------------------------------------------------------------- transactions

const TX_COLUMNS: &str = "id, account_id, transaction_type, amount, date, description, category_id, payee, notes,
         status, is_split, parent_transaction_id, recurring_id, transfer_account_id, transfer_pair_id,
         imported_id, created_at, updated_at, row_version, transfer_direction,
         provider_transaction_id";

pub fn create_transaction(conn: &Connection, tx: &Transaction) -> DbResult<()> {
    // A transfer written without a direction comes from before directions
    // were stored — an old backup, say — and still says which way it went in
    // the words the app gave it.
    let direction = match tx.transaction_type {
        TransactionType::Transfer => tx
            .transfer_direction
            .or_else(|| TransferDirection::from_legacy_description(&tx.description)),
        _ => None,
    };
    conn.execute(
        "INSERT INTO transactions (id, account_id, transaction_type, amount, date, description, category_id, payee, notes,
         status, is_split, parent_transaction_id, recurring_id, transfer_account_id, transfer_pair_id, imported_id, created_at, updated_at,
         transfer_direction, provider_transaction_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
        params![
            tx.id,
            tx.account_id,
            tx.transaction_type.as_str(),
            tx.amount.to_string(),
            tx.date.format("%Y-%m-%d").to_string(),
            tx.description,
            tx.category_id,
            tx.payee,
            tx.notes,
            tx.status.as_str(),
            tx.is_split as i32,
            tx.parent_transaction_id,
            tx.recurring_id,
            tx.transfer_account_id,
            tx.transfer_pair_id,
            tx.imported_id,
            tx.created_at.to_rfc3339(),
            tx.updated_at.to_rfc3339(),
            direction.map(|d| d.as_str()),
            tx.provider_transaction_id,
        ],
    )?;
    Ok(())
}

/// Get the paired transaction for a transfer (the other side).
pub fn get_transfer_pair(conn: &Connection, transfer_pair_id: &str, exclude_id: &str) -> DbResult<Option<Transaction>> {
    conn.query_row(
        &format!("SELECT {TX_COLUMNS} FROM transactions WHERE transfer_pair_id = ?1 AND id != ?2"),
        params![transfer_pair_id, exclude_id],
        transaction_from_row,
    )
    .map(Some)
    .or_else(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        _ => Err(DatabaseError::Sqlite(e)),
    })
}

/// Delete a transaction together with whatever cannot stand without it: the
/// other side of a transfer, and the parts of a split.
pub fn delete_transaction_with_pair(conn: &Connection, id: &str) -> DbResult<()> {
    let pair_id: Option<String> = conn
        .query_row(
            "SELECT transfer_pair_id FROM transactions WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .ok()
        .flatten();

    all_or_nothing(conn, |conn| {
        // Parts first: they refer to their parent.
        conn.execute("DELETE FROM transactions WHERE parent_transaction_id = ?1", [id])?;
        conn.execute("DELETE FROM transactions WHERE id = ?1", [id])?;
        if let Some(ref pair_id) = pair_id {
            conn.execute(
                "DELETE FROM transactions WHERE transfer_pair_id = ?1 AND id != ?2",
                params![pair_id, id],
            )?;
        }
        Ok(())
    })
}

pub fn get_transaction(conn: &Connection, id: &str) -> DbResult<Transaction> {
    conn.query_row(
        &format!("SELECT {TX_COLUMNS} FROM transactions WHERE id = ?1"),
        [id],
        transaction_from_row,
    )
    .map_err(|_| DatabaseError::NotFound)
}

/// The newest first, with the id last so that every row has one place in the
/// order — without it, two rows saved in the same instant could swap between
/// one page and the next, and one would be shown twice and the other never.
const PAGE_ORDER: &str = "ORDER BY date DESC, created_at DESC, id DESC";

/// A filter as SQL conditions and their values.
fn filter_conditions(filter: &TransactionFilter) -> (Vec<String>, Vec<SqlValue>) {
    let mut conditions: Vec<String> = Vec::new();
    let mut values: Vec<SqlValue> = Vec::new();

    fn placeholders(values: &mut Vec<SqlValue>, items: impl IntoIterator<Item = String>) -> String {
        let mut marks = Vec::new();
        for item in items {
            values.push(SqlValue::Text(item));
            marks.push(format!("?{}", values.len()));
        }
        marks.join(", ")
    }

    if let Some(start) = filter.start_date {
        values.push(SqlValue::Text(start.format("%Y-%m-%d").to_string()));
        conditions.push(format!("date >= ?{}", values.len()));
    }
    if let Some(end) = filter.end_date {
        values.push(SqlValue::Text(end.format("%Y-%m-%d").to_string()));
        conditions.push(format!("date <= ?{}", values.len()));
    }
    // An empty list asks for rows in none of them, which is no rows.
    if let Some(ids) = &filter.account_ids {
        if ids.is_empty() {
            conditions.push("0".into());
        } else {
            let marks = placeholders(&mut values, ids.iter().cloned());
            conditions.push(format!("account_id IN ({marks})"));
        }
    }
    if let Some(ids) = &filter.category_ids {
        if ids.is_empty() {
            conditions.push("0".into());
        } else {
            let marks = placeholders(&mut values, ids.iter().cloned());
            conditions.push(format!("category_id IN ({marks})"));
        }
    }
    if filter.uncategorized == Some(true) {
        conditions.push("category_id IS NULL".into());
    }
    if let Some(types) = &filter.transaction_types {
        if types.is_empty() {
            conditions.push("0".into());
        } else {
            let marks = placeholders(&mut values, types.iter().map(|t| t.as_str().to_string()));
            conditions.push(format!("transaction_type IN ({marks})"));
        }
    }
    if let Some(statuses) = &filter.status {
        if statuses.is_empty() {
            conditions.push("0".into());
        } else {
            let marks = placeholders(&mut values, statuses.iter().map(|s| s.as_str().to_string()));
            conditions.push(format!("status IN ({marks})"));
        }
    }
    if let Some(search) = filter.search_text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        // LIKE ignores case, as the search always has. The pattern's own
        // wildcards are escaped so "50%" finds "50%" rather than everything.
        let escaped = search
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        values.push(SqlValue::Text(format!("%{escaped}%")));
        let n = values.len();
        let mut fields = vec![
            format!("description LIKE ?{n} ESCAPE '\\'"),
            format!("payee LIKE ?{n} ESCAPE '\\'"),
        ];
        if filter.search_notes == Some(true) {
            fields.push(format!("notes LIKE ?{n} ESCAPE '\\'"));
        }
        conditions.push(format!("({})", fields.join(" OR ")));
    }
    (conditions, values)
}

fn where_clause(conditions: &[String]) -> String {
    if conditions.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", conditions.join(" AND "))
    }
}

/// The amount bounds, which stay in Rust: amounts are decimal text, and
/// comparing them in SQLite would compare them as floating point.
fn within_amounts(filter: &TransactionFilter, tx: &Transaction) -> bool {
    filter.min_amount.map_or(true, |min| tx.amount >= min)
        && filter.max_amount.map_or(true, |max| tx.amount <= max)
}

pub fn get_transactions(
    conn: &Connection,
    filter: &TransactionFilter,
) -> DbResult<Vec<Transaction>> {
    let (conditions, values) = filter_conditions(filter);
    let sql = format!(
        "SELECT {TX_COLUMNS} FROM transactions{} {PAGE_ORDER}",
        where_clause(&conditions)
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(values), transaction_from_row)?;

    // Malformed rows are skipped rather than failing the whole list.
    Ok(rows
        .filter_map(|r| r.ok())
        .filter(|tx| within_amounts(filter, tx))
        .collect())
}

/// Every posted row in a date range — the rows reports are built from.
pub fn get_posted_transactions(
    conn: &Connection,
    start: Option<NaiveDate>,
    end: Option<NaiveDate>,
) -> DbResult<Vec<Transaction>> {
    let filter = TransactionFilter {
        start_date: start,
        end_date: end,
        ..Default::default()
    };
    let (mut conditions, values) = filter_conditions(&filter);
    conditions.push(POSTED_SQL.to_string());
    let sql = format!(
        "SELECT {TX_COLUMNS} FROM transactions{} {PAGE_ORDER}",
        where_clause(&conditions)
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(values), transaction_from_row)?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

/// One page of the rows matching a filter, with the count and posted totals
/// of all of them.
///
/// The filtering, counting and totals happen here so that only the page
/// itself has to travel: a whole budget's rows can be larger than one
/// message to another computer may be.
/// One payee, summed over every transaction that counts.
#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct PayeeSummary {
    /// As most recently written.
    pub name: String,
    pub transaction_count: usize,
    /// Expenses only, as a decimal string.
    pub total_spent: Decimal,
    pub last_date: NaiveDate,
    pub category_ids: Vec<String>,
}

/// Every payee with its totals, worked out here rather than in the window.
///
/// The Payees screen used to fetch the whole transaction list to add it up
/// itself. On a large shared budget that list is bigger than one message to
/// another computer may be, so the screen failed; the summary is a row per
/// payee. A payee is the payee field, or the description when there is none,
/// matched without regard to case. Only transactions that count are included
/// (see `POSTED_SQL`): a split purchase once, a voided one not at all.
pub fn payee_summaries(conn: &Connection) -> DbResult<Vec<PayeeSummary>> {
    use std::collections::{BTreeSet, HashMap};

    let sql = format!(
        "SELECT payee, description, amount, transaction_type, date, category_id
         FROM transactions WHERE {POSTED_SQL} ORDER BY date DESC, created_at DESC, id DESC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, Option<String>>(5)?,
        ))
    })?;

    let mut order: Vec<String> = Vec::new();
    let mut by_key: HashMap<String, (PayeeSummary, BTreeSet<String>)> = HashMap::new();
    for row in rows {
        let (payee, description, amount, kind, date, category_id) = row?;
        let name = payee
            .filter(|p| !p.trim().is_empty())
            .unwrap_or(description);
        if name.trim().is_empty() {
            continue;
        }
        let date = NaiveDate::parse_from_str(&date, "%Y-%m-%d")
            .map_err(|e| DatabaseError::InvalidData(format!("A transaction has an unreadable date: {e}")))?;
        let key = name.to_lowercase();
        let entry = by_key.entry(key.clone()).or_insert_with(|| {
            order.push(key);
            // Rows arrive newest first, so the first one names the payee and
            // gives its last date.
            (
                PayeeSummary {
                    name,
                    transaction_count: 0,
                    total_spent: Decimal::ZERO,
                    last_date: date,
                    category_ids: Vec::new(),
                },
                BTreeSet::new(),
            )
        });
        entry.0.transaction_count += 1;
        if kind == TransactionType::Expense.as_str() {
            entry.0.total_spent += Decimal::from_str(&amount).unwrap_or(Decimal::ZERO);
        }
        if let Some(id) = category_id {
            entry.1.insert(id);
        }
    }

    Ok(order
        .into_iter()
        .filter_map(|key| by_key.remove(&key))
        .map(|(mut summary, categories)| {
            summary.category_ids = categories.into_iter().collect();
            summary
        })
        .collect())
}

pub fn get_transactions_page(
    conn: &Connection,
    filter: &TransactionFilter,
    page: PageRequest,
) -> DbResult<TransactionPage> {
    let limit = page.limit.clamp(1, MAX_PAGE_ROWS);
    let offset = page.offset;

    if filter.min_amount.is_some() || filter.max_amount.is_some() {
        // Amount bounds are checked in Rust, so the database cannot count or
        // page past them. Rare enough to do the plain way.
        let all = get_transactions(conn, filter)?;
        let mut totals = PostedTotals::default();
        for tx in &all {
            totals.add(tx.flow());
        }
        return Ok(TransactionPage {
            total_count: all.len(),
            uncategorized_count: all.iter().filter(|t| t.category_id.is_none()).count(),
            totals,
            rows: all.into_iter().skip(offset).take(limit).collect(),
            offset,
            limit,
        });
    }

    let (conditions, values) = filter_conditions(filter);
    let filtered = where_clause(&conditions);

    let (total_count, uncategorized_count): (i64, i64) = conn.query_row(
        &format!(
            "SELECT COUNT(*), COALESCE(SUM(category_id IS NULL), 0) FROM transactions{filtered}"
        ),
        params_from_iter(values.iter()),
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;

    // The totals cover every matching row, under the posted rule, summed as
    // decimals from borrowed values for the same reason as balances.
    let mut totals = PostedTotals::default();
    {
        let mut posted = conditions.clone();
        posted.push(POSTED_SQL.to_string());
        posted.push("transaction_type IN ('income', 'expense')".to_string());
        let mut stmt = conn.prepare(&format!(
            "SELECT transaction_type, amount FROM transactions{}",
            where_clause(&posted)
        ))?;
        let mut rows = stmt.query(params_from_iter(values.iter()))?;
        let (mut income, mut expenses) = (Decimal::ZERO, Decimal::ZERO);
        while let Some(row) = rows.next()? {
            let amount = parse_decimal(text(row, 1)?);
            match text(row, 0)? {
                "income" => income += amount,
                _ => expenses += amount,
            }
        }
        totals.add(Flow::Income(income));
        totals.add(Flow::Expense(expenses));
    }

    let mut page_values = values;
    page_values.push(SqlValue::Integer(limit as i64));
    let limit_mark = page_values.len();
    page_values.push(SqlValue::Integer(offset as i64));
    let offset_mark = page_values.len();
    let mut stmt = conn.prepare(&format!(
        "SELECT {TX_COLUMNS} FROM transactions{filtered} {PAGE_ORDER} LIMIT ?{limit_mark} OFFSET ?{offset_mark}"
    ))?;
    let rows = stmt
        .query_map(params_from_iter(page_values), transaction_from_row)?
        .filter_map(|r| r.ok())
        .collect();

    Ok(TransactionPage {
        rows,
        total_count: total_count as usize,
        uncategorized_count: uncategorized_count as usize,
        totals,
        offset,
        limit,
    })
}

/// Each day's posted spending per category between two dates, for the
/// categories that have a budget.
pub fn posted_spending_by_category_day(
    conn: &Connection,
    start: NaiveDate,
    end: NaiveDate,
) -> DbResult<std::collections::HashMap<String, std::collections::BTreeMap<NaiveDate, Decimal>>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT category_id, date, amount FROM transactions
         WHERE {POSTED_SQL} AND transaction_type = 'expense'
           AND date >= ?1 AND date <= ?2
           AND category_id IN (SELECT category_id FROM budgets WHERE is_active = 1)"
    ))?;
    let mut rows = stmt.query(params![
        start.format("%Y-%m-%d").to_string(),
        end.format("%Y-%m-%d").to_string()
    ])?;
    let mut spending: std::collections::HashMap<String, std::collections::BTreeMap<NaiveDate, Decimal>> =
        std::collections::HashMap::new();
    while let Some(row) = rows.next()? {
        let category = text(row, 0)?;
        let day = parse_date(text(row, 1)?);
        let amount = parse_decimal(text(row, 2)?);
        let days = match spending.get_mut(category) {
            Some(days) => days,
            None => spending.entry(category.to_string()).or_default(),
        };
        *days.entry(day).or_insert(Decimal::ZERO) += amount;
    }
    Ok(spending)
}

/// Save an edit to a transaction, and keep what depends on it consistent.
///
/// The parts of a split take their parent's account, date and status — a
/// part of a voided purchase is void too — and the two sides of a transfer
/// keep the same amount and date, or money would appear or vanish between
/// them. `is_split` and the direction of a transfer are left alone: those
/// belong to the split and transfer commands.
pub fn update_transaction(conn: &Connection, tx: &Transaction) -> DbResult<()> {
    conn.execute(
        "UPDATE transactions SET account_id = ?1, transaction_type = ?2, amount = ?3, date = ?4, description = ?5,
         category_id = ?6, payee = ?7, notes = ?8, status = ?9, updated_at = ?10 WHERE id = ?11",
        params![
            tx.account_id,
            tx.transaction_type.as_str(),
            tx.amount.to_string(),
            tx.date.format("%Y-%m-%d").to_string(),
            tx.description,
            tx.category_id,
            tx.payee,
            tx.notes,
            tx.status.as_str(),
            Utc::now().to_rfc3339(),
            tx.id,
        ],
    )?;
    let date = tx.date.format("%Y-%m-%d").to_string();
    if tx.is_split {
        conn.execute(
            "UPDATE transactions SET account_id = ?1, date = ?2, status = ?3, updated_at = ?4
             WHERE parent_transaction_id = ?5
               AND (account_id <> ?1 OR date <> ?2 OR status <> ?3)",
            params![tx.account_id, date, tx.status.as_str(), Utc::now().to_rfc3339(), tx.id],
        )?;
    }
    if let Some(pair_id) = &tx.transfer_pair_id {
        conn.execute(
            "UPDATE transactions SET amount = ?1, date = ?2, updated_at = ?3
             WHERE transfer_pair_id = ?4 AND id <> ?5 AND (amount <> ?1 OR date <> ?2)",
            params![tx.amount.to_string(), date, Utc::now().to_rfc3339(), pair_id, tx.id],
        )?;
    }
    Ok(())
}

pub fn delete_transaction(conn: &Connection, id: &str) -> DbResult<()> {
    conn.execute("DELETE FROM transactions WHERE id = ?1", [id])?;
    Ok(())
}

// ------------------------------------------------------------------ splits

/// The parts a transaction has been split into, in the order they were made.
pub fn get_split_parts(conn: &Connection, parent_id: &str) -> DbResult<Vec<Transaction>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {TX_COLUMNS} FROM transactions WHERE parent_transaction_id = ?1 ORDER BY created_at, id"
    ))?;
    let parts = stmt
        .query_map([parent_id], transaction_from_row)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(parts)
}

/// Split a transaction into parts, or replace the parts it already has.
///
/// The caller runs this inside `all_or_nothing`: marking the parent and
/// writing every part are one change, and a failure part-way must leave the
/// transaction exactly as it was rather than half split.
pub fn save_split(conn: &Connection, request: &SplitRequest) -> DbResult<SplitResult> {
    let parent = get_transaction(conn, &request.parent_transaction_id)
        .map_err(|_| DatabaseError::InvalidData("That transaction has been deleted.".into()))?;
    if parent.parent_transaction_id.is_some() {
        return Err(DatabaseError::InvalidData(
            "A part of a split cannot itself be split. Edit the split it belongs to instead.".into(),
        ));
    }
    if parent.transaction_type == TransactionType::Transfer {
        return Err(DatabaseError::InvalidData(
            "A transfer cannot be split. Split the income or expense it pays for instead.".into(),
        ));
    }
    if request.parts.len() < 2 {
        return Err(DatabaseError::InvalidData("A split needs at least two parts.".into()));
    }
    if request.parts.iter().any(|p| p.amount <= Decimal::ZERO) {
        return Err(DatabaseError::InvalidData(
            "Every part of a split needs an amount more than zero.".into(),
        ));
    }
    let allocated: Decimal = request.parts.iter().map(|p| p.amount).sum();
    if allocated != parent.amount {
        return Err(DatabaseError::InvalidData(format!(
            "The parts add up to {allocated}, but the transaction is for {}. They must match exactly.",
            parent.amount
        )));
    }

    conn.execute(
        "DELETE FROM transactions WHERE parent_transaction_id = ?1",
        [&parent.id],
    )?;
    conn.execute(
        "UPDATE transactions SET is_split = 1, updated_at = ?1 WHERE id = ?2",
        params![Utc::now().to_rfc3339(), parent.id],
    )?;

    for part in &request.parts {
        let mut child = Transaction::new(
            parent.account_id.clone(),
            parent.transaction_type.clone(),
            part.amount,
            parent.date,
            part
                .description
                .clone()
                .filter(|d| !d.trim().is_empty())
                .unwrap_or_else(|| parent.description.clone()),
        );
        child.category_id = part.category_id.clone().filter(|c| !c.is_empty());
        child.payee = parent.payee.clone();
        child.status = parent.status.clone();
        child.parent_transaction_id = Some(parent.id.clone());
        create_transaction(conn, &child)?;
    }

    Ok(SplitResult {
        parent: get_transaction(conn, &parent.id)?,
        parts: get_split_parts(conn, &parent.id)?,
    })
}

/// Undo a split: remove its parts and let the parent count again. Run inside
/// `all_or_nothing`, for the same reason as `save_split`.
pub fn remove_split(conn: &Connection, parent_id: &str) -> DbResult<Transaction> {
    get_transaction(conn, parent_id)
        .map_err(|_| DatabaseError::InvalidData("That transaction has been deleted.".into()))?;
    conn.execute(
        "DELETE FROM transactions WHERE parent_transaction_id = ?1",
        [parent_id],
    )?;
    conn.execute(
        "UPDATE transactions SET is_split = 0, updated_at = ?1 WHERE id = ?2",
        params![Utc::now().to_rfc3339(), parent_id],
    )?;
    get_transaction(conn, parent_id)
}

pub fn check_duplicate_transaction(conn: &Connection, imported_id: &str) -> DbResult<bool> {
    let count: i32 = conn.query_row(
        "SELECT COUNT(*) FROM transactions WHERE imported_id = ?1",
        [imported_id],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

// Category Repository
pub fn get_all_categories(conn: &Connection) -> DbResult<Vec<Category>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, category_type, color, icon, parent_id, is_system, is_active, created_at, updated_at, row_version
         FROM categories WHERE is_active = 1 ORDER BY is_system DESC, name",
    )?;
    let categories = stmt
        .query_map([], category_from_row)?
        .filter_map(|r| r.ok())
        .collect();
    Ok(categories)
}

pub fn get_category(conn: &Connection, id: &str) -> DbResult<Category> {
    conn.query_row(
        "SELECT id, name, category_type, color, icon, parent_id, is_system, is_active, created_at, updated_at, row_version
         FROM categories WHERE id = ?1",
        [id],
        category_from_row,
    )
    .map_err(|_| DatabaseError::NotFound)
}

pub fn create_category(conn: &Connection, category: &Category) -> DbResult<()> {
    conn.execute(
        "INSERT INTO categories (id, name, category_type, color, icon, parent_id, is_system, is_active, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            category.id,
            category.name,
            category.category_type.as_str(),
            category.color,
            category.icon,
            category.parent_id,
            category.is_system as i32,
            category.is_active as i32,
            category.created_at.to_rfc3339(),
            category.updated_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn update_category(conn: &Connection, category: &Category) -> DbResult<()> {
    conn.execute(
        "UPDATE categories SET name = ?1, category_type = ?2, color = ?3, icon = ?4, parent_id = ?5, is_active = ?6, updated_at = ?7 WHERE id = ?8",
        params![
            category.name,
            category.category_type.as_str(),
            category.color,
            category.icon,
            category.parent_id,
            category.is_active as i32,
            Utc::now().to_rfc3339(),
            category.id,
        ],
    )?;
    Ok(())
}

pub fn delete_category(conn: &Connection, id: &str) -> DbResult<()> {
    // Soft delete by setting is_active to false
    conn.execute(
        "UPDATE categories SET is_active = 0, updated_at = ?1 WHERE id = ?2 AND is_system = 0",
        params![Utc::now().to_rfc3339(), id],
    )?;
    Ok(())
}

// Budget Repository
pub fn create_budget(conn: &Connection, budget: &Budget) -> DbResult<()> {
    conn.execute(
        "INSERT INTO budgets (id, name, category_id, amount, period, start_date, end_date, rollover, is_active, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            budget.id,
            budget.name,
            budget.category_id,
            budget.amount.to_string(),
            budget.period.as_str(),
            budget.start_date.format("%Y-%m-%d").to_string(),
            budget.end_date.map(|d| d.format("%Y-%m-%d").to_string()),
            budget.rollover as i32,
            budget.is_active as i32,
            budget.created_at.to_rfc3339(),
            budget.updated_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn get_all_budgets(conn: &Connection) -> DbResult<Vec<Budget>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, category_id, amount, period, start_date, end_date, rollover, is_active, created_at, updated_at, row_version
         FROM budgets WHERE is_active = 1 ORDER BY name",
    )?;
    let budgets = stmt
        .query_map([], budget_from_row)?
        .filter_map(|r| r.ok())
        .collect();
    Ok(budgets)
}

pub fn get_budget(conn: &Connection, id: &str) -> DbResult<Budget> {
    conn.query_row(
        "SELECT id, name, category_id, amount, period, start_date, end_date, rollover, is_active, created_at, updated_at, row_version
         FROM budgets WHERE id = ?1",
        [id],
        budget_from_row,
    )
    .map_err(|_| DatabaseError::NotFound)
}

pub fn update_budget(conn: &Connection, budget: &Budget) -> DbResult<()> {
    conn.execute(
        "UPDATE budgets SET name = ?1, category_id = ?2, amount = ?3, period = ?4, start_date = ?5, end_date = ?6, rollover = ?7, is_active = ?8, updated_at = ?9 WHERE id = ?10",
        params![
            budget.name,
            budget.category_id,
            budget.amount.to_string(),
            budget.period.as_str(),
            budget.start_date.format("%Y-%m-%d").to_string(),
            budget.end_date.map(|d| d.format("%Y-%m-%d").to_string()),
            budget.rollover as i32,
            budget.is_active as i32,
            Utc::now().to_rfc3339(),
            budget.id,
        ],
    )?;
    Ok(())
}

pub fn delete_budget(conn: &Connection, id: &str) -> DbResult<()> {
    conn.execute(
        "UPDATE budgets SET is_active = 0, updated_at = ?1 WHERE id = ?2",
        params![Utc::now().to_rfc3339(), id],
    )?;
    Ok(())
}

// Recurring Transaction Repository
pub fn create_recurring(conn: &Connection, recurring: &RecurringTransaction) -> DbResult<()> {
    conn.execute(
        "INSERT INTO recurring_transactions (id, account_id, transaction_type, amount, description, category_id, payee,
         frequency, start_date, end_date, next_occurrence, day_of_month, day_of_week, auto_post, reminder_days, is_active, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            recurring.id,
            recurring.account_id,
            recurring.transaction_type.as_str(),
            recurring.amount.to_string(),
            recurring.description,
            recurring.category_id,
            recurring.payee,
            recurring.frequency.as_str(),
            recurring.start_date.format("%Y-%m-%d").to_string(),
            recurring.end_date.map(|d| d.format("%Y-%m-%d").to_string()),
            recurring.next_occurrence.format("%Y-%m-%d").to_string(),
            recurring.day_of_month,
            recurring.day_of_week,
            recurring.auto_post as i32,
            recurring.reminder_days,
            recurring.is_active as i32,
            recurring.created_at.to_rfc3339(),
            recurring.updated_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn get_all_recurring(conn: &Connection) -> DbResult<Vec<RecurringTransaction>> {
    let mut stmt = conn.prepare(
        "SELECT id, account_id, transaction_type, amount, description, category_id, payee, frequency, start_date, end_date,
         next_occurrence, day_of_month, day_of_week, auto_post, reminder_days, is_active, created_at, updated_at, row_version
         FROM recurring_transactions WHERE is_active = 1 ORDER BY next_occurrence",
    )?;
    let recurring = stmt
        .query_map([], recurring_from_row)?
        .filter_map(|r| r.ok())
        .collect();
    Ok(recurring)
}

pub fn update_recurring_next_occurrence(
    conn: &Connection,
    id: &str,
    next: NaiveDate,
) -> DbResult<()> {
    conn.execute(
        "UPDATE recurring_transactions SET next_occurrence = ?1, updated_at = ?2 WHERE id = ?3",
        params![
            next.format("%Y-%m-%d").to_string(),
            Utc::now().to_rfc3339(),
            id
        ],
    )?;
    Ok(())
}

pub fn get_recurring_by_id(conn: &Connection, id: &str) -> DbResult<RecurringTransaction> {
    conn.query_row(
        "SELECT id, account_id, transaction_type, amount, description, category_id, payee, frequency, start_date, end_date,
         next_occurrence, day_of_month, day_of_week, auto_post, reminder_days, is_active, created_at, updated_at, row_version
         FROM recurring_transactions WHERE id = ?1",
        [id],
        recurring_from_row,
    )
    .map_err(|_| DatabaseError::NotFound)
}

pub fn deactivate_recurring(conn: &Connection, id: &str) -> DbResult<()> {
    conn.execute(
        "UPDATE recurring_transactions SET is_active = 0, updated_at = ?1 WHERE id = ?2",
        params![Utc::now().to_rfc3339(), id],
    )?;
    Ok(())
}

pub fn update_recurring(conn: &Connection, recurring: &RecurringTransaction) -> DbResult<()> {
    conn.execute(
        "UPDATE recurring_transactions SET account_id = ?1, transaction_type = ?2, amount = ?3, description = ?4,
         category_id = ?5, payee = ?6, frequency = ?7, start_date = ?8, end_date = ?9, next_occurrence = ?10,
         day_of_month = ?11, day_of_week = ?12, auto_post = ?13, reminder_days = ?14, is_active = ?15, updated_at = ?16
         WHERE id = ?17",
        params![
            recurring.account_id,
            recurring.transaction_type.as_str(),
            recurring.amount.to_string(),
            recurring.description,
            recurring.category_id,
            recurring.payee,
            recurring.frequency.as_str(),
            recurring.start_date.format("%Y-%m-%d").to_string(),
            recurring.end_date.map(|d| d.format("%Y-%m-%d").to_string()),
            recurring.next_occurrence.format("%Y-%m-%d").to_string(),
            recurring.day_of_month,
            recurring.day_of_week,
            recurring.auto_post as i32,
            recurring.reminder_days,
            recurring.is_active as i32,
            Utc::now().to_rfc3339(),
            recurring.id,
        ],
    )?;
    Ok(())
}

pub fn create_cancelled_subscription(
    conn: &Connection,
    cancelled: &CancelledSubscription,
) -> DbResult<()> {
    conn.execute(
        "INSERT INTO cancelled_subscriptions (id, recurring_id, description, amount, frequency, cancelled_at, reason, estimated_yearly_savings, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            cancelled.id,
            cancelled.recurring_id,
            cancelled.description,
            cancelled.amount.to_string(),
            cancelled.frequency.as_str(),
            cancelled.cancelled_at.format("%Y-%m-%d").to_string(),
            cancelled.reason,
            cancelled.estimated_yearly_savings.to_string(),
            cancelled.created_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn get_cancelled_subscriptions(conn: &Connection) -> DbResult<Vec<CancelledSubscription>> {
    let mut stmt = conn.prepare(
        "SELECT id, recurring_id, description, amount, frequency, cancelled_at, reason, estimated_yearly_savings, created_at
         FROM cancelled_subscriptions ORDER BY cancelled_at DESC",
    )?;
    let cancelled = stmt
        .query_map([], |row| {
            Ok(CancelledSubscription {
                id: row.get(0)?,
                recurring_id: row.get(1)?,
                description: row.get(2)?,
                amount: parse_decimal(&row.get::<_, String>(3)?),
                frequency: RecurrenceFrequency::from_str(&row.get::<_, String>(4)?),
                cancelled_at: parse_date(&row.get::<_, String>(5)?),
                reason: row.get(6)?,
                estimated_yearly_savings: parse_decimal(&row.get::<_, String>(7)?),
                created_at: parse_datetime(&row.get::<_, String>(8)?),
            })
        })?
        .filter_map(|r| r.ok())
        .collect();
    Ok(cancelled)
}

// Goals Repository
pub fn create_goal(conn: &Connection, goal: &SavingsGoal) -> DbResult<()> {
    conn.execute(
        "INSERT INTO savings_goals (id, name, goal_type, target_amount, target_date, current_amount, account_id, color, icon, notes, status, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            goal.id,
            goal.name,
            goal.goal_type.as_str(),
            goal.target_amount.to_string(),
            goal.target_date.map(|d| d.format("%Y-%m-%d").to_string()),
            goal.current_amount.to_string(),
            goal.account_id,
            goal.color,
            goal.icon,
            goal.notes,
            goal.status.as_str(),
            goal.created_at.to_rfc3339(),
            goal.updated_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn get_all_goals(conn: &Connection) -> DbResult<Vec<SavingsGoal>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, goal_type, target_amount, target_date, current_amount, account_id, color, icon, notes, status, created_at, updated_at, row_version
         FROM savings_goals WHERE status IN ('active', 'paused') ORDER BY name",
    )?;
    let goals = stmt
        .query_map([], goal_from_row)?
        .filter_map(|r| r.ok())
        .collect();
    Ok(goals)
}

pub fn update_goal_amount(conn: &Connection, id: &str, amount: Decimal) -> DbResult<()> {
    conn.execute(
        "UPDATE savings_goals SET current_amount = ?1, updated_at = ?2 WHERE id = ?3",
        params![amount.to_string(), Utc::now().to_rfc3339(), id],
    )?;
    Ok(())
}

pub fn get_goal(conn: &Connection, id: &str) -> DbResult<SavingsGoal> {
    conn.query_row(
        "SELECT id, name, goal_type, target_amount, target_date, current_amount, account_id, color, icon, notes, status, created_at, updated_at, row_version
         FROM savings_goals WHERE id = ?1",
        [id],
        goal_from_row,
    )
    .map_err(|_| DatabaseError::NotFound)
}

pub fn update_goal(conn: &Connection, goal: &SavingsGoal) -> DbResult<()> {
    conn.execute(
        "UPDATE savings_goals SET name = ?1, goal_type = ?2, target_amount = ?3, target_date = ?4, current_amount = ?5,
         account_id = ?6, color = ?7, icon = ?8, notes = ?9, status = ?10, updated_at = ?11 WHERE id = ?12",
        params![
            goal.name,
            goal.goal_type.as_str(),
            goal.target_amount.to_string(),
            goal.target_date.map(|d| d.format("%Y-%m-%d").to_string()),
            goal.current_amount.to_string(),
            goal.account_id,
            goal.color,
            goal.icon,
            goal.notes,
            goal.status.as_str(),
            Utc::now().to_rfc3339(),
            goal.id,
        ],
    )?;
    Ok(())
}

pub fn delete_goal(conn: &Connection, id: &str) -> DbResult<()> {
    conn.execute(
        "UPDATE savings_goals SET status = 'cancelled', updated_at = ?1 WHERE id = ?2",
        params![Utc::now().to_rfc3339(), id],
    )?;
    Ok(())
}

// Category Rules Repository
pub fn get_category_rules(conn: &Connection) -> DbResult<Vec<CategoryRule>> {
    let mut stmt = conn.prepare(
        "SELECT id, category_id, pattern, field, is_regex, priority, created_at
         FROM category_rules ORDER BY priority DESC",
    )?;
    let rules = stmt
        .query_map([], |row| {
            Ok(CategoryRule {
                id: row.get(0)?,
                category_id: row.get(1)?,
                pattern: row.get(2)?,
                field: row.get(3)?,
                is_regex: row.get::<_, i32>(4)? == 1,
                priority: row.get(5)?,
                created_at: parse_datetime(&row.get::<_, String>(6)?),
            })
        })?
        .filter_map(|r| r.ok())
        .collect();
    Ok(rules)
}

pub fn create_category_rule(conn: &Connection, rule: &CategoryRule) -> DbResult<()> {
    conn.execute(
        "INSERT INTO category_rules (id, category_id, pattern, field, is_regex, priority, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            rule.id,
            rule.category_id,
            rule.pattern,
            rule.field,
            rule.is_regex as i32,
            rule.priority,
            rule.created_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

/// Create a user-defined category rule with high priority (100)
/// User rules take precedence over system default rules
pub fn create_user_category_rule(
    conn: &Connection,
    pattern: &str,
    category_id: &str,
) -> DbResult<()> {
    // Check if a similar rule already exists for this pattern and category
    let existing: i32 = conn.query_row(
        "SELECT COUNT(*) FROM category_rules WHERE LOWER(pattern) = LOWER(?1) AND category_id = ?2",
        params![pattern, category_id],
        |row| row.get(0),
    )?;

    if existing > 0 {
        // Rule already exists, no need to add duplicate
        return Ok(());
    }

    let rule = CategoryRule::with_priority(
        category_id.to_string(),
        pattern.to_lowercase(),
        "description".to_string(),
        100, // User rules get highest priority
    );

    conn.execute(
        "INSERT INTO category_rules (id, category_id, pattern, field, is_regex, priority, created_at, is_user_created)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1)",
        params![
            rule.id,
            rule.category_id,
            rule.pattern,
            rule.field,
            rule.is_regex as i32,
            rule.priority,
            rule.created_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

/// Get all user-created category rules
pub fn get_user_category_rules(conn: &Connection) -> DbResult<Vec<CategoryRule>> {
    let mut stmt = conn.prepare(
        "SELECT id, category_id, pattern, field, is_regex, priority, created_at
         FROM category_rules WHERE is_user_created = 1 ORDER BY priority DESC",
    )?;
    let rules = stmt
        .query_map([], |row| {
            Ok(CategoryRule {
                id: row.get(0)?,
                category_id: row.get(1)?,
                pattern: row.get(2)?,
                field: row.get(3)?,
                is_regex: row.get::<_, i32>(4)? == 1,
                priority: row.get(5)?,
                created_at: parse_datetime(&row.get::<_, String>(6)?),
            })
        })?
        .filter_map(|r| r.ok())
        .collect();
    Ok(rules)
}

/// Delete a user-created category rule by ID
pub fn delete_user_category_rule(conn: &Connection, rule_id: &str) -> DbResult<bool> {
    let affected = conn.execute(
        "DELETE FROM category_rules WHERE id = ?1 AND is_user_created = 1",
        params![rule_id],
    )?;
    Ok(affected > 0)
}

// App Settings Repository

/// Get a setting value by key
pub fn get_setting(conn: &Connection, key: &str) -> DbResult<Option<String>> {
    conn.query_row(
        "SELECT value FROM app_settings WHERE key = ?1",
        [key],
        |row| row.get(0),
    )
    .map(Some)
    .or_else(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        _ => Err(DatabaseError::Sqlite(e)),
    })
}

/// Set a setting value (upsert)
pub fn set_setting(conn: &Connection, key: &str, value: &str) -> DbResult<()> {
    conn.execute(
        "INSERT INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = ?2, updated_at = ?3",
        params![key, value, Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

/// Delete a setting
pub fn delete_setting(conn: &Connection, key: &str) -> DbResult<()> {
    conn.execute("DELETE FROM app_settings WHERE key = ?1", [key])?;
    Ok(())
}

// Backup support
//
// A backup has to hold every record other records depend on, whatever its
// status, so these read inactive, paused, completed and cancelled rows as
// well. The ordinary list functions above stay as they are: screens want only
// what is in use.
//
// Where a per-id getter already exists, the listing reads ids here and then
// asks that getter for each row. That keeps a single column list per table,
// so a column added later reaches backups without anyone remembering to add
// it here too. Unlike the screen lists, a row that cannot be read is an error
// rather than quietly left out: a backup that silently drops a record is
// worse than one that refuses.

fn ids_in(conn: &Connection, sql: &str) -> DbResult<Vec<String>> {
    let mut stmt = conn.prepare(sql)?;
    let ids = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

fn every<T>(
    conn: &Connection,
    sql: &str,
    get: impl Fn(&Connection, &str) -> DbResult<T>,
) -> DbResult<Vec<T>> {
    ids_in(conn, sql)?
        .iter()
        .map(|id| get(conn, id))
        .collect()
}

/// Every account, active or not, with its derived balance.
pub fn get_all_accounts_including_inactive(conn: &Connection) -> DbResult<Vec<Account>> {
    every(conn, "SELECT id FROM accounts ORDER BY created_at, id", get_account)
}

/// Every category, active or not.
pub fn get_all_categories_including_inactive(conn: &Connection) -> DbResult<Vec<Category>> {
    every(conn, "SELECT id FROM categories ORDER BY created_at, id", get_category)
}

/// Every transaction, oldest first, including split parents and children and
/// both halves of every transfer.
pub fn get_all_transactions_including_children(conn: &Connection) -> DbResult<Vec<Transaction>> {
    every(
        conn,
        "SELECT id FROM transactions ORDER BY created_at, id",
        get_transaction,
    )
}

/// Every budget, active or not.
pub fn get_all_budgets_including_inactive(conn: &Connection) -> DbResult<Vec<Budget>> {
    every(conn, "SELECT id FROM budgets ORDER BY created_at, id", get_budget)
}

/// Every recurring transaction, active or not.
pub fn get_all_recurring_including_inactive(
    conn: &Connection,
) -> DbResult<Vec<RecurringTransaction>> {
    every(
        conn,
        "SELECT id FROM recurring_transactions ORDER BY created_at, id",
        get_recurring_by_id,
    )
}

/// Every savings goal, whatever its status.
pub fn get_all_goals_any_status(conn: &Connection) -> DbResult<Vec<SavingsGoal>> {
    every(conn, "SELECT id FROM savings_goals ORDER BY created_at, id", get_goal)
}

pub fn create_goal_contribution(conn: &Connection, contribution: &GoalContribution) -> DbResult<()> {
    conn.execute(
        "INSERT INTO goal_contributions (id, goal_id, amount, date, notes, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            contribution.id,
            contribution.goal_id,
            contribution.amount.to_string(),
            contribution.date.format("%Y-%m-%d").to_string(),
            contribution.notes,
            contribution.created_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn get_all_goal_contributions(conn: &Connection) -> DbResult<Vec<GoalContribution>> {
    let mut stmt = conn.prepare(
        "SELECT id, goal_id, amount, date, notes, created_at
         FROM goal_contributions ORDER BY created_at, id",
    )?;
    let contributions = stmt
        .query_map([], |row| {
            Ok(GoalContribution {
                id: row.get(0)?,
                goal_id: row.get(1)?,
                amount: parse_decimal(&row.get::<_, String>(2)?),
                date: parse_date(&row.get::<_, String>(3)?),
                notes: row.get(4)?,
                created_at: parse_datetime(&row.get::<_, String>(5)?),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(contributions)
}

/// Every category rule, with whether a person made it.
///
/// The flag is not part of [`CategoryRule`], but it decides which rules the
/// Settings screen lists and lets people delete, so a restore has to keep it.
pub fn get_all_category_rules_with_origin(
    conn: &Connection,
) -> DbResult<Vec<(CategoryRule, bool)>> {
    let mut stmt = conn.prepare(
        "SELECT id, category_id, pattern, field, is_regex, priority, created_at, is_user_created
         FROM category_rules ORDER BY created_at, id",
    )?;
    let rules = stmt
        .query_map([], |row| {
            Ok((
                CategoryRule {
                    id: row.get(0)?,
                    category_id: row.get(1)?,
                    pattern: row.get(2)?,
                    field: row.get(3)?,
                    is_regex: row.get::<_, i32>(4)? == 1,
                    priority: row.get(5)?,
                    created_at: parse_datetime(&row.get::<_, String>(6)?),
                },
                row.get::<_, i32>(7)? == 1,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rules)
}

pub fn create_category_rule_with_origin(
    conn: &Connection,
    rule: &CategoryRule,
    is_user_created: bool,
) -> DbResult<()> {
    create_category_rule(conn, rule)?;
    if is_user_created {
        conn.execute(
            "UPDATE category_rules SET is_user_created = 1 WHERE id = ?1",
            [&rule.id],
        )?;
    }
    Ok(())
}

/// Write every column of a category over the row with the same id, timestamps
/// included.
///
/// Only a restore into an empty budget uses this, to replace a built-in
/// category the app seeded on first start with the backup's copy of it, which
/// may have been renamed, recoloured or switched off.
pub fn overwrite_category(conn: &Connection, category: &Category) -> DbResult<()> {
    conn.execute(
        "UPDATE categories SET name = ?1, category_type = ?2, color = ?3, icon = ?4, parent_id = ?5,
         is_system = ?6, is_active = ?7, created_at = ?8, updated_at = ?9 WHERE id = ?10",
        params![
            category.name,
            category.category_type.as_str(),
            category.color,
            category.icon,
            category.parent_id,
            category.is_system as i32,
            category.is_active as i32,
            category.created_at.to_rfc3339(),
            category.updated_at.to_rfc3339(),
            category.id,
        ],
    )?;
    Ok(())
}
