//! Money: accounts, transactions, transfers, and the bill calendar.
//!
//! The calendar lives here rather than under Reports because it hands back
//! individual transactions — descriptions, payees, amounts. A report answers to
//! the grant of the data it exposes, and this exposes rows.

use serde::Deserialize;
use serde_json::Value;

use super::{after_delete, after_write, db_err, ok, Written};
use crate::boundary::leases::{check_row_version, Leasable};
use crate::boundary::registry::{decode, BoundaryCtx, Registry};
use crate::boundary::{Area, BoundaryError, Required, Stamped};
use crate::database::{repository, DatabaseError};
use crate::models::*;

#[derive(Debug, Deserialize)]
struct ById {
    id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dated {
    start_date: chrono::NaiveDate,
    end_date: chrono::NaiveDate,
}

/// The envelope the app already sends.
///
/// `api.ts` calls `invoke('create_account', { request })`, and that same call
/// must work whether it is dispatched locally or forwarded to a host. Rather
/// than reshaping seventy call sites, the boundary accepts the shape the app
/// already speaks.
#[derive(Debug, Deserialize)]
struct Wrapped<T> {
    request: T,
}

#[derive(Debug, Deserialize)]
struct Filtered {
    filter: TransactionFilter,
}

#[derive(Debug, Deserialize)]
struct Paged {
    #[serde(default)]
    filter: TransactionFilter,
    page: PageRequest,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ParentId {
    parent_transaction_id: String,
}

/// A repository refusal is already a sentence meant for the person; anything
/// else went wrong underneath.
impl From<DatabaseError> for BoundaryError {
    fn from(e: DatabaseError) -> Self {
        match e {
            DatabaseError::InvalidData(sentence) => BoundaryError::invalid(sentence),
            other => BoundaryError::internal(other.to_string()),
        }
    }
}

// ------------------------------------------------------------- accounts

fn h_create_account(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let request: CreateAccountRequest = decode::<Wrapped<_>>(args)?.request;
    // The same mapping the local screen uses, so the two cannot drift.
    let account = Account::from_request(request);

    ctx.db
        .with_connection(|conn| repository::create_account(conn, &account))
        .map_err(db_err)?;

    after_write(
        ctx,
        Written {
            table: Stamped::Accounts,
            area: Area::Money,
            record_kind: "account",
            id: &account.id,
            is_new: true,
            leasable: Some(Leasable::Account),
        },
    )?;
    ok(settled(ctx, |conn| repository::get_account(conn, &account.id))?)
}

fn h_get_accounts(ctx: &BoundaryCtx, _args: Value) -> Result<Value, BoundaryError> {
    ok(ctx
        .db
        .with_connection(|conn| repository::get_all_accounts(conn))
        .map_err(db_err)?)
}

fn h_get_account(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let args: ById = decode(args)?;
    ok(ctx
        .db
        .with_connection(|conn| repository::get_account(conn, &args.id))
        .map_err(db_err)?)
}

fn h_update_account(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let request: UpdateAccountRequest = decode::<Wrapped<_>>(args.clone())?.request;
    let id = request.id.clone();
    guarded_update(ctx, &args, Stamped::Accounts, "account", &id, |conn| {
        let mut account = repository::get_account(conn, &id)?;
        // The same merge the local screen applies.
        request.apply_to(&mut account);
        Ok(repository::update_account(conn, &account)?)
    })?;

    after_write(
        ctx,
        Written {
            table: Stamped::Accounts,
            area: Area::Money,
            record_kind: "account",
            id: &id,
            is_new: false,
            leasable: Some(Leasable::Account),
        },
    )?;
    ok(settled(ctx, |conn| repository::get_account(conn, &id))?)
}

fn h_delete_account(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let args: ById = decode(args)?;
    ctx.db
        .with_connection(|conn| repository::delete_account(conn, &args.id))
        .map_err(db_err)?;
    after_delete(ctx, Area::Money, "account", &args.id, Some(Leasable::Account));
    ok(serde_json::json!({ "deleted": true }))
}

// --------------------------------------------------------- transactions

fn h_create_transaction(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let request: CreateTransactionRequest = decode::<Wrapped<_>>(args)?.request;
    let tx = Transaction::from_request(request);

    ctx.db
        .with_connection(|conn| repository::create_transaction(conn, &tx))
        .map_err(db_err)?;

    after_write(
        ctx,
        Written {
            table: Stamped::Transactions,
            area: Area::Money,
            record_kind: "transaction",
            id: &tx.id,
            is_new: true,
            // Transactions take no hold; see boundary::leases.
            leasable: None,
        },
    )?;
    ok(settled(ctx, |conn| repository::get_transaction(conn, &tx.id))?)
}

fn h_get_transactions(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let filter = decode::<Filtered>(args)?.filter;
    ok(ctx
        .db
        .with_connection(|conn| repository::get_transactions(conn, &filter))
        .map_err(db_err)?)
}

/// One page of the Transactions list. The whole list can be larger than one
/// message to another computer is allowed to be, so the filtering, counting
/// and totals happen here and only the page travels.
fn h_get_transactions_page(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let Paged { filter, page } = decode(args)?;
    ok(ctx
        .db
        .with_connection(|conn| repository::get_transactions_page(conn, &filter, page))
        .map_err(db_err)?)
}

/// Every payee with its totals. Summed here, so only a row per payee travels.
fn h_get_payee_summaries(ctx: &BoundaryCtx, _args: Value) -> Result<Value, BoundaryError> {
    ok(ctx
        .db
        .with_connection(|conn| repository::payee_summaries(conn))
        .map_err(db_err)?)
}

fn h_get_transaction(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let args: ById = decode(args)?;
    ok(ctx
        .db
        .with_connection(|conn| repository::get_transaction(conn, &args.id))
        .map_err(db_err)?)
}

fn h_get_transaction_count(ctx: &BoundaryCtx, _args: Value) -> Result<Value, BoundaryError> {
    ok(crate::commands::ops_transaction_count(ctx.db).map_err(db_err)?)
}

fn h_update_transaction(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let request: UpdateTransactionRequest = decode::<Wrapped<_>>(args.clone())?.request;
    let id = request.id.clone();
    // Transactions have no edit hold, so this optimistic check is the only
    // thing standing between two people editing the same row.
    guarded_update(ctx, &args, Stamped::Transactions, "transaction", &id, |conn| {
        let mut tx = repository::get_transaction(conn, &id)?;
        request.apply_to(&mut tx);
        Ok(repository::update_transaction(conn, &tx)?)
    })?;

    after_write(
        ctx,
        Written {
            table: Stamped::Transactions,
            area: Area::Money,
            record_kind: "transaction",
            id: &id,
            is_new: false,
            leasable: None,
        },
    )?;
    ok(settled(ctx, |conn| repository::get_transaction(conn, &id))?)
}

fn h_delete_transaction(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let args: ById = decode(args)?;
    ctx.db
        .with_connection(|conn| repository::delete_transaction_with_pair(conn, &args.id))
        .map_err(db_err)?;
    after_delete(ctx, Area::Money, "transaction", &args.id, None);
    ok(serde_json::json!({ "deleted": true }))
}

fn h_create_transfer(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let request: CreateTransferRequest = decode::<Wrapped<_>>(args)?.request;
    // The shared implementation, so a transfer from a laptop takes the same
    // path as one made at the host.
    let result = crate::commands::ops_create_transfer(ctx.db, request)
        .map_err(BoundaryError::invalid)?;

    // Both sides are new rows, stamped with who made them and announced so
    // both accounts are re-read.
    after_write(ctx, transaction_written(&result.from_transaction_id, true))?;
    after_write(ctx, transaction_written(&result.to_transaction_id, true))?;
    ok(result)
}

// ---------------------------------------------------------------- splits

/// Split a transaction into parts, or replace the parts it has, in one change.
///
/// This used to be several separate calls from the screen; a failure between
/// them left a parent marked as split with only some of its parts, or none,
/// and the money it carried counted wrongly until someone noticed.
fn h_split_transaction(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let request: SplitRequest = decode::<Wrapped<_>>(args.clone())?.request;
    let parent_id = request.parent_transaction_id.clone();
    let (result, removed) = guarded_update(ctx, &args, Stamped::Transactions, "transaction", &parent_id, |conn| {
        let removed: Vec<String> = repository::get_split_parts(conn, &parent_id)?
            .into_iter()
            .map(|t| t.id)
            .collect();
        Ok((repository::save_split(conn, &request)?, removed))
    })?;
    announce_split(ctx, &parent_id, &removed, &result.parts)?;
    let parent = settled(ctx, |conn| repository::get_transaction(conn, &parent_id))?;
    let parts = settled(ctx, |conn| repository::get_split_parts(conn, &parent_id))?;
    ok(SplitResult { parent, parts })
}

/// Undo a split, removing its parts, in one change.
fn h_remove_split(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let ParentId { parent_transaction_id: parent_id } = decode(args.clone())?;
    let removed = guarded_update(ctx, &args, Stamped::Transactions, "transaction", &parent_id, |conn| {
        let removed: Vec<String> = repository::get_split_parts(conn, &parent_id)?
            .into_iter()
            .map(|t| t.id)
            .collect();
        repository::remove_split(conn, &parent_id)?;
        Ok(removed)
    })?;
    announce_split(ctx, &parent_id, &removed, &[])?;
    ok(settled(ctx, |conn| repository::get_transaction(conn, &parent_id))?)
}

fn h_get_split_parts(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let ParentId { parent_transaction_id: parent_id } = decode(args)?;
    ok(ctx
        .db
        .with_connection(|conn| repository::get_split_parts(conn, &parent_id))
        .map_err(db_err)?)
}

/// Stamp and announce everything a split change touched, once it has landed.
fn announce_split(
    ctx: &BoundaryCtx,
    parent_id: &str,
    removed: &[String],
    added: &[Transaction],
) -> Result<(), BoundaryError> {
    for id in removed.iter().filter(|id| !added.iter().any(|t| &t.id == *id)) {
        after_delete(ctx, Area::Money, "transaction", id, None);
    }
    for part in added {
        after_write(ctx, transaction_written(&part.id, true))?;
    }
    after_write(ctx, transaction_written(parent_id, false))
}

fn transaction_written(id: &str, is_new: bool) -> Written<'_> {
    Written {
        table: Stamped::Transactions,
        area: Area::Money,
        record_kind: "transaction",
        id,
        is_new,
        leasable: None,
    }
}

// ------------------------------------------------------------- calendar

fn h_get_calendar_events(ctx: &BoundaryCtx, args: Value) -> Result<Value, BoundaryError> {
    let args: Dated = decode(args)?;
    ok(
        crate::commands::ops_calendar_events(ctx.db, args.start_date, args.end_date)
            .map_err(db_err)?,
    )
}

// --------------------------------------------------------------- shared

/// Check the version the caller started from and make the change, as one.
///
/// A caller that sends `expected_row_version` is asking to be told if the row
/// moved under them. The edit screens send the version the record had when the
/// form opened. One that omits it — an older client, or a quick toggle that
/// has no form to keep — takes the older last-write-wins behaviour.
///
/// The check and the write happen under one hold of the connection and inside
/// one SQLite transaction. Checked separately, two saves started from the same
/// version could both pass the check before either wrote, and the second
/// would silently replace the first. A refused save writes nothing, so the
/// person's draft on screen is the only copy of their change and stays there.
pub(super) fn guarded_update<T>(
    ctx: &BoundaryCtx,
    args: &Value,
    table: Stamped,
    label: &str,
    id: &str,
    write: impl FnOnce(&rusqlite::Connection) -> Result<T, BoundaryError>,
) -> Result<T, BoundaryError> {
    let expected = args.get("expected_row_version").and_then(|v| v.as_i64());
    ctx.db
        .with_connection(|conn| {
            Ok(repository::all_or_nothing(conn, |conn| {
                if let Some(expected) = expected {
                    check_row_version(conn, table, label, id, expected)?;
                }
                write(conn)
            }))
        })
        .map_err(db_err)?
}

/// Read a row back once its write *and* its authorship stamp have landed.
///
/// The stamp is itself an UPDATE, so it moves `row_version` on again. Handing
/// back the model as it stood before the stamp would give the screen a version
/// the row has already left, and the person's very next save would be refused
/// as a change made by someone else.
pub(super) fn settled<T>(
    ctx: &BoundaryCtx,
    read: impl FnOnce(&rusqlite::Connection) -> crate::database::DbResult<T>,
) -> Result<T, BoundaryError> {
    ctx.db.with_connection(read).map_err(db_err)
}

// `delete_transaction` uses the pair-aware repository call so that deleting one
// side of a transfer takes the other with it, exactly as the local screen does.

pub fn register(registry: &mut Registry) {
    registry.register("create_account", Required::write(Area::Money), h_create_account);
    registry.register("get_accounts", Required::read(Area::Money), h_get_accounts);
    registry.register("get_account", Required::read(Area::Money), h_get_account);
    registry.register("update_account", Required::write(Area::Money), h_update_account);
    registry.register("delete_account", Required::write(Area::Money), h_delete_account);

    registry.register(
        "create_transaction",
        Required::write(Area::Money),
        h_create_transaction,
    );
    registry.register("get_transactions", Required::read(Area::Money), h_get_transactions);
    registry.register("get_transaction", Required::read(Area::Money), h_get_transaction);
    registry.register(
        "get_transaction_count",
        Required::read(Area::Money),
        h_get_transaction_count,
    );
    registry.register(
        "update_transaction",
        Required::write(Area::Money),
        h_update_transaction,
    );
    registry.register(
        "delete_transaction",
        Required::write(Area::Money),
        h_delete_transaction,
    );
    registry.register("create_transfer", Required::write(Area::Money), h_create_transfer);
    registry.register(
        "get_transactions_page",
        Required::read(Area::Money),
        h_get_transactions_page,
    );
    registry.register(
        "get_payee_summaries",
        Required::read(Area::Money),
        h_get_payee_summaries,
    );
    registry.register("split_transaction", Required::write(Area::Money), h_split_transaction);
    registry.register("remove_split", Required::write(Area::Money), h_remove_split);
    registry.register("get_split_parts", Required::read(Area::Money), h_get_split_parts);

    // Row-level data, so it answers to Money rather than Reports.
    registry.register(
        "get_calendar_events",
        Required::read(Area::Money),
        h_get_calendar_events,
    );
}
