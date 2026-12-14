//! Bank sync commands. Host-only by design: none is in the boundary registry,
//! because the SimpleFIN connection belongs to this computer's keychain and
//! the budget on this computer's disk. While this computer is connected to
//! someone else's budget, `lib/rpc` refuses them rather than quietly importing
//! into the local budget nobody is looking at.
//!
//! The access URL never leaves Rust: these commands answer with status,
//! account names and sync results only.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use chrono::Utc;
use tauri::{AppHandle, Manager};

use super::AppState;
use crate::boundary::news::Notice;
use crate::boundary::Area;
use crate::database::Database;
use crate::services::simplefin::{
    self, AccountMapping, AccountSummary, Pasted, Reach, ReviewItem, Status, SyncInterval, SyncReport,
};

/// One sync at a time: an automatic sync starting while someone presses Sync
/// Now would otherwise fetch and import the same batch twice.
static SYNC_RUNNING: AtomicBool = AtomicBool::new(false);

struct SyncGuard;

impl SyncGuard {
    fn take() -> Option<SyncGuard> {
        SYNC_RUNNING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| SyncGuard)
    }
}

impl Drop for SyncGuard {
    fn drop(&mut self) {
        SYNC_RUNNING.store(false, Ordering::Release);
    }
}

fn db_of(app: &AppHandle) -> Result<Arc<Database>, String> {
    let state = app.state::<AppState>();
    let guard = state.db.lock().unwrap_or_else(|p| p.into_inner());
    Ok(Arc::clone(guard.as_ref().ok_or("Database not initialized")?))
}

/// Database and keychain work, off the async runtime's threads: a keychain
/// can take a moment to answer, and sometimes asks the person first.
async fn blocking<T, F>(app: &AppHandle, work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&Database) -> Result<T, String> + Send + 'static,
{
    let db = db_of(app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = work(&db);
        db.checkpoint();
        result
    })
    .await
    .map_err(|e| format!("indiBudget hit an internal error: {e}"))?
}

fn sentence(e: crate::database::DatabaseError) -> String {
    e.to_string()
}

#[tauri::command]
pub async fn simplefin_status(app: AppHandle) -> Result<Status, String> {
    blocking(&app, |db| db.with_connection(simplefin::status).map_err(sentence)).await
}

/// What connecting found: the accounts to map, and the new status.
#[derive(Debug, serde::Serialize)]
pub struct Connected {
    pub status: Status,
    pub accounts: Vec<AccountSummary>,
}

/// Connect with a setup token (or, for someone moving from an older version,
/// an access URL). The token is claimed and the access URL kept before
/// anything else can fail, because a setup token works only once.
#[tauri::command]
pub async fn simplefin_connect(app: AppHandle, token: String) -> Result<Connected, String> {
    let reach = Reach::default();
    let client = simplefin::client()?;
    let access_url = match simplefin::read_pasted(&token, reach)? {
        Pasted::AccessUrl(url) => url,
        Pasted::ClaimUrl(claim_url) => simplefin::claim(&client, claim_url, reach).await?,
    };
    let access = simplefin::parse_access_url(&access_url, reach)?;

    let stored_url = access_url.clone();
    blocking(&app, move |db| {
        db.with_connection(|conn| {
            let mut config = simplefin::load_config(conn)?;
            simplefin::store_credential(conn, &mut config, &stored_url)
        })
        .map_err(sentence)
    })
    .await?;

    let response = simplefin::fetch_accounts(&client, &access, true).await?;
    let accounts: Vec<AccountSummary> = response.accounts.iter().map(AccountSummary::from).collect();
    let status = blocking(&app, move |db| {
        db.with_connection(|conn| simplefin::remember_accounts(conn, &response.accounts))
            .map_err(sentence)
    })
    .await?;
    Ok(Connected { status, accounts })
}

/// Refresh the list of accounts SimpleFIN offers, for the mapping screen.
#[tauri::command]
pub async fn simplefin_list_accounts(app: AppHandle) -> Result<Connected, String> {
    let access_url = load_access_url(&app).await?;
    let access = simplefin::parse_access_url(&access_url, Reach::default())?;
    let response = simplefin::fetch_accounts(&simplefin::client()?, &access, true).await?;
    let accounts: Vec<AccountSummary> = response.accounts.iter().map(AccountSummary::from).collect();
    let status = blocking(&app, move |db| {
        db.with_connection(|conn| simplefin::remember_accounts(conn, &response.accounts))
            .map_err(sentence)
    })
    .await?;
    Ok(Connected { status, accounts })
}

#[tauri::command]
pub async fn simplefin_save_preferences(
    app: AppHandle,
    auto_sync: bool,
    sync_interval: SyncInterval,
    account_mappings: Vec<AccountMapping>,
) -> Result<Status, String> {
    blocking(&app, move |db| {
        db.with_connection(|conn| {
            simplefin::save_preferences(conn, auto_sync, sync_interval, &account_mappings)?;
            simplefin::status(conn)
        })
        .map_err(sentence)
    })
    .await
}

async fn load_access_url(app: &AppHandle) -> Result<String, String> {
    blocking(app, |db| {
        db.with_connection(|conn| {
            let mut config = simplefin::load_config(conn)?;
            if !config.is_connected() {
                return Ok(None);
            }
            simplefin::load_credential(conn, &mut config)
        })
        .map_err(sentence)
    })
    .await?
    .ok_or_else(|| {
        "SimpleFIN is not connected on this computer. Connect with a setup token from your SimpleFIN Bridge account."
            .to_string()
    })
}

/// Fetch from SimpleFIN and import. `automatic` is the scheduler asking: it
/// syncs only if the saved interval says one is due, and quietly does nothing
/// while another sync is running.
#[tauri::command]
pub async fn simplefin_sync(app: AppHandle, automatic: Option<bool>) -> Result<SyncReport, String> {
    let automatic = automatic.unwrap_or(false);
    let Some(_guard) = SyncGuard::take() else {
        if automatic {
            return Ok(SyncReport { skipped: true, ..Default::default() });
        }
        return Err("A bank sync is already running. Wait for it to finish.".to_string());
    };

    if automatic {
        let due = blocking(&app, |db| {
            db.with_connection(|conn| Ok(simplefin::load_config(conn)?.sync_due(Utc::now())))
                .map_err(sentence)
        })
        .await?;
        if !due {
            return Ok(SyncReport { skipped: true, ..Default::default() });
        }
    }

    let fetched = async {
        let access_url = load_access_url(&app).await?;
        let access = simplefin::parse_access_url(&access_url, Reach::default())?;
        simplefin::fetch_accounts(&simplefin::client()?, &access, false).await
    }
    .await;

    let response = match fetched {
        Ok(response) => response,
        Err(failure) => {
            let recorded = failure.clone();
            // Recorded for Settings to show; last_sync stays put so the sync
            // is still due next time.
            let _ = blocking(&app, move |db| {
                db.with_connection(|conn| simplefin::record_failure(conn, &recorded, Utc::now()))
                    .map_err(sentence)
            })
            .await;
            return Err(failure);
        }
    };

    let report = blocking(&app, move |db| {
        db.with_connection(|conn| simplefin::import_batch(conn, &response, Utc::now()))
            .map_err(|e| format!("The bank sync could not be saved, so nothing was imported: {e}"))
    })
    .await?;

    // Anyone connected to this budget re-reads the new rows.
    let state = app.state::<AppState>();
    for id in &report.imported_ids {
        state.shared.news.publish(Notice::RecordChanged {
            area: Area::Money,
            record_kind: "transaction".to_string(),
            record_id: id.clone(),
        });
    }
    Ok(report)
}

#[tauri::command]
pub async fn simplefin_disconnect(app: AppHandle) -> Result<Status, String> {
    blocking(&app, |db| {
        db.with_connection(|conn| {
            simplefin::disconnect(conn)?;
            simplefin::status(conn)
        })
        .map_err(sentence)
    })
    .await
}

#[tauri::command]
pub async fn simplefin_review_items(app: AppHandle) -> Result<Vec<ReviewItem>, String> {
    blocking(&app, |db| db.with_connection(simplefin::pending_reviews).map_err(sentence)).await
}

/// Import a held row after all (`import: true`), or leave it out for good.
#[tauri::command]
pub async fn simplefin_resolve_review(app: AppHandle, id: String, import: bool) -> Result<Vec<ReviewItem>, String> {
    let (created, remaining) = blocking(&app, move |db| {
        db.with_connection(|conn| {
            let created = simplefin::resolve_review(conn, &id, import)?;
            Ok((created, simplefin::pending_reviews(conn)?))
        })
        .map_err(sentence)
    })
    .await?;
    if let Some(id) = created {
        app.state::<AppState>().shared.news.publish(Notice::RecordChanged {
            area: Area::Money,
            record_kind: "transaction".to_string(),
            record_id: id,
        });
    }
    Ok(remaining)
}
