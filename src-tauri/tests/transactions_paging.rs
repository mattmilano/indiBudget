//! Paging the Transactions list, end to end over real TLS.
//!
//! Every message to another computer travels in one frame of at most 8 MiB.
//! A large budget's whole transaction list is bigger than that, so a shared
//! Transactions screen that fetched everything and sliced it locally could not
//! open at all. The list is now filtered, counted, totalled and paged on the
//! host, and only one page travels.

use std::collections::HashSet;
use std::sync::Arc;

use chrono::{Duration, NaiveDate, TimeZone, Utc};
use rust_decimal::Decimal;
use serde_json::{json, Value};

use indibudget_lib::boundary::users::create_user;
use indibudget_lib::boundary::{Grants, Request, Response};
use indibudget_lib::database::{repository, Database};
use indibudget_lib::models::*;
use indibudget_lib::net::client::Client;
use indibudget_lib::net::frame::MAX_FRAME_BYTES;
use indibudget_lib::net::host::{self, HostState, RunningHost};
use indibudget_lib::net::identity::HostIdentity;

const ROWS: usize = 20_400;

struct Hosted {
    _host: RunningHost,
    client: Client,
    db: Arc<Database>,
    checking: String,
}

/// A host holding a large budget, and a second computer signed in to it.
fn hosted_large_budget() -> Hosted {
    let db = Arc::new(Database::in_memory().expect("db"));
    db.with_connection(|conn| {
        create_user(conn, "sam", "Sam", "Password1", true, &Grants::all(), None).unwrap();
        Ok(())
    })
    .unwrap();

    let checking = Account::with_starting_balance("Checking".into(), AccountType::Checking, Decimal::ZERO);
    let savings = Account::with_starting_balance("Savings".into(), AccountType::Savings, Decimal::ZERO);
    let food = Category::new("Food".into(), CategoryType::Expense, "#22aa22".into());
    db.with_connection(|conn| {
        repository::create_account(conn, &checking)?;
        repository::create_account(conn, &savings)?;
        repository::create_category(conn, &food)?;
        // One transaction for the whole load, or this test would spend most
        // of its time committing.
        repository::all_or_nothing(conn, |conn| seed(conn, &checking.id, &savings.id, &food.id))
    })
    .unwrap();

    let identity = db
        .with_connection(|conn| Ok(HostIdentity::load_or_create(conn).unwrap()))
        .unwrap();
    let state = Arc::new(HostState::new(
        Arc::clone(&db),
        Arc::new(indibudget_lib::boundary::commands::build_registry()),
        identity,
        Arc::new(indibudget_lib::boundary::SharedState::new()),
    ));
    let running = host::start(Arc::clone(&state), "127.0.0.1:0".parse().unwrap()).expect("host starts");

    let code = state.open_pairing();
    let mut pairing = Client::connect_for_pairing(running.addr()).expect("pairing connection");
    let fingerprint = pairing.host_fingerprint().expect("fingerprint");
    let token = pairing.pair(&code, "Laptop").expect("paired");
    let mut client = Client::connect(running.addr(), fingerprint).expect("pinned connection");
    client.sign_in(&token, "sam", "Password1").expect("signed in");

    Hosted { _host: running, client, db, checking: checking.id }
}

/// Realistic-looking rows of every kind: income, expenses, transfers, voids,
/// and split purchases with their parts. Many share a date and even the
/// instant they were saved, so only the id can tell them apart in the order.
fn seed(
    conn: &rusqlite::Connection,
    checking: &str,
    savings: &str,
    food: &str,
) -> indibudget_lib::database::DbResult<()> {
    let first = NaiveDate::from_ymd_opt(2020, 1, 1).unwrap();
    let mut i = 0usize;
    while i < ROWS {
        let day = first + Duration::days((i / 12) as i64);
        // Groups of four saved in the same instant.
        let saved = Utc.timestamp_opt(1_600_000_000 + (i / 4) as i64, 0).unwrap();
        let kind = match i % 10 {
            0 | 1 => TransactionType::Income,
            9 => TransactionType::Transfer,
            _ => TransactionType::Expense,
        };
        let mut tx = Transaction::new(
            if i % 3 == 0 { savings.to_string() } else { checking.to_string() },
            kind.clone(),
            format!("{}.{:02}", 5 + i % 300, i % 100).parse().unwrap(),
            day,
            format!("Corner Shop Ltd, High Street, purchase reference {i:08}"),
        );
        tx.payee = Some("Corner Shop Ltd".into());
        tx.notes = Some(format!("Imported from the bank statement for {day}; reconciled with receipt {i}"));
        tx.created_at = saved;
        tx.updated_at = saved;
        if kind == TransactionType::Expense {
            tx.category_id = Some(food.to_string());
        }
        if kind == TransactionType::Transfer {
            tx.transfer_direction = Some(TransferDirection::Out);
        }
        if i % 97 == 0 {
            tx.status = TransactionStatus::Void;
        }
        repository::create_transaction(conn, &tx)?;
        i += 1;

        // Every fiftieth expense becomes a split with two parts.
        if kind == TransactionType::Expense && i % 50 == 3 && i + 2 <= ROWS {
            conn.execute("UPDATE transactions SET is_split = 1 WHERE id = ?1", [&tx.id])?;
            let half = tx.amount / Decimal::TWO;
            for amount in [half, tx.amount - half] {
                let mut part = Transaction::new(tx.account_id.clone(), kind.clone(), amount, day, tx.description.clone());
                part.parent_transaction_id = Some(tx.id.clone());
                part.category_id = tx.category_id.clone();
                part.created_at = saved;
                part.status = tx.status.clone();
                repository::create_transaction(conn, &part)?;
                i += 1;
            }
        }
    }
    Ok(())
}

fn page(client: &mut Client, filter: Value, offset: usize, limit: usize) -> (Value, usize) {
    let response = client
        .invoke(Request::new(
            "get_transactions_page",
            json!({ "filter": filter, "page": { "offset": offset, "limit": limit } }),
        ))
        .expect("the page must arrive in one frame");
    match response {
        Response::Ok { value } => {
            let size = serde_json::to_string(&value).unwrap().len();
            (value, size)
        }
        Response::Err { sentence, .. } => panic!("refused: {sentence}"),
    }
}

fn money(v: &Value) -> Decimal {
    v.as_str().unwrap().parse().unwrap()
}

/// Everything the host holds, in the order the list promises, recomputed
/// without the paging code.
fn everything(db: &Database) -> Vec<Transaction> {
    let mut all: Vec<Transaction> = db
        .with_connection(|conn| repository::get_transactions(conn, &TransactionFilter::default()))
        .unwrap();
    all.sort_by(|a, b| {
        b.date
            .cmp(&a.date)
            .then(b.created_at.cmp(&a.created_at))
            .then(b.id.cmp(&a.id))
    });
    all
}

fn totals_of<'a>(rows: impl Iterator<Item = &'a Transaction>) -> PostedTotals {
    let mut totals = PostedTotals::default();
    for tx in rows {
        totals.add(tx.flow());
    }
    totals
}

#[test]
fn a_large_budget_pages_over_tls_without_gaps_or_repeats() {
    let mut hosted = hosted_large_budget();
    let all = everything(&hosted.db);
    assert!(all.len() >= 20_000);

    // The reason for all this: the whole list would not fit in one message.
    let whole = serde_json::to_string(&all).unwrap().len();
    println!("whole list: {} rows, {whole} bytes as JSON", all.len());
    assert!(whole > MAX_FRAME_BYTES, "the fixture should be too big to send whole ({whole} bytes)");

    let mut seen: Vec<String> = Vec::with_capacity(all.len());
    let mut largest = 0usize;
    let mut offset = 0usize;
    let mut first_totals = None;
    loop {
        let (value, size) = page(&mut hosted.client, json!({}), offset, MAX_PAGE_ROWS);
        largest = largest.max(size);
        assert!(size < MAX_FRAME_BYTES, "a page of {size} bytes would not fit in a frame");
        assert_eq!(value["total_count"].as_u64().unwrap() as usize, all.len());
        // The totals describe every matching row, the same on every page.
        let totals = value["totals"].clone();
        if let Some(first) = &first_totals {
            assert_eq!(&totals, first);
        } else {
            first_totals = Some(totals);
        }

        let rows = value["rows"].as_array().unwrap();
        if rows.is_empty() {
            break;
        }
        seen.extend(rows.iter().map(|r| r["id"].as_str().unwrap().to_string()));
        offset += rows.len();
    }
    println!("pages of {MAX_PAGE_ROWS}: largest {largest} bytes");

    let unique: HashSet<&String> = seen.iter().collect();
    assert_eq!(unique.len(), seen.len(), "a row appeared on two pages");
    assert_eq!(seen.len(), all.len(), "a row was skipped");
    let expected: Vec<&String> = all.iter().map(|t| &t.id).collect();
    assert!(seen.iter().eq(expected.into_iter()), "the pages are not in the promised order");

    let expected = totals_of(all.iter());
    let totals = first_totals.unwrap();
    assert_eq!(money(&totals["income"]), expected.income);
    assert_eq!(money(&totals["expenses"]), expected.expenses);
    assert_eq!(money(&totals["net"]), expected.net);
}

#[test]
fn filters_counts_and_totals_are_worked_out_on_the_host() {
    let mut hosted = hosted_large_budget();
    let all = everything(&hosted.db);
    let filter = json!({
        "account_ids": [hosted.checking],
        "start_date": "2021-01-01",
        "end_date": "2022-06-30",
        "search_text": "RECEIPT 1",
        "search_notes": true,
    });
    let matches: Vec<&Transaction> = all
        .iter()
        .filter(|t| {
            t.account_id == hosted.checking
                && t.date >= NaiveDate::from_ymd_opt(2021, 1, 1).unwrap()
                && t.date <= NaiveDate::from_ymd_opt(2022, 6, 30).unwrap()
                && t.notes.as_deref().unwrap_or("").to_lowercase().contains("receipt 1")
        })
        .collect();
    assert!(!matches.is_empty());

    let (value, _) = page(&mut hosted.client, filter.clone(), 0, 25);
    assert_eq!(value["total_count"].as_u64().unwrap() as usize, matches.len());
    assert_eq!(
        value["uncategorized_count"].as_u64().unwrap() as usize,
        matches.iter().filter(|t| t.category_id.is_none()).count()
    );
    let expected = totals_of(matches.iter().copied());
    assert_eq!(money(&value["totals"]["income"]), expected.income);
    assert_eq!(money(&value["totals"]["expenses"]), expected.expenses);
    let ids: Vec<&str> = value["rows"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    let want: Vec<&str> = matches.iter().take(25).map(|t| t.id.as_str()).collect();
    assert_eq!(ids, want);

    // Past the end: no rows, but the same count and totals.
    let (beyond, _) = page(&mut hosted.client, filter, matches.len() + 10, 25);
    assert!(beyond["rows"].as_array().unwrap().is_empty());
    assert_eq!(beyond["total_count"], value["total_count"]);
}

#[test]
fn a_page_larger_than_the_limit_is_cut_down_to_it() {
    let mut hosted = hosted_large_budget();
    let (value, size) = page(&mut hosted.client, json!({}), 0, 1_000_000);
    assert_eq!(value["rows"].as_array().unwrap().len(), MAX_PAGE_ROWS);
    assert_eq!(value["limit"].as_u64().unwrap() as usize, MAX_PAGE_ROWS);
    assert!(size < MAX_FRAME_BYTES);
}
