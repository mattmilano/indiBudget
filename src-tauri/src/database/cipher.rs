//! Encrypting the budget file itself, with SQLCipher.
//!
//! An encrypted budget is a SQLCipher database: every page of the file, and of
//! its write-ahead log, is encrypted with AES-256 under a key derived from the
//! person's password (see `services::encryption`). A budget without encryption
//! is an ordinary SQLite file, which SQLCipher opens exactly as SQLite would.
//!
//! Turning encryption on or off rewrites the whole file. That is done beside
//! the original and swapped in only once the copy has been checked, so the
//! budget survives the computer losing power at any point along the way:
//!
//! 1. The budget is copied, converted, into `<db>.converting`.
//! 2. The copy is opened on its own and checked: SQLite's integrity check, and
//!    the same number of rows in every table as the original.
//! 3. The original is closed — which empties its write-ahead log into it — and
//!    renamed to `<db>.original`.
//! 4. The copy is renamed into the budget's place.
//! 5. The caller records the new setting, then [`discard_original`] removes
//!    the original.
//!
//! [`recover`] runs before every startup and puts back whichever of those
//! states it finds.

use rusqlite::Connection;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

use super::{DatabaseError, DbResult};

/// A 256-bit database key, wiped from memory when dropped.
pub type RawKey = Zeroizing<[u8; 32]>;

/// What sits at the budget's path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// Nothing yet, or an empty file SQLite has not written to.
    Missing,
    /// A plain SQLite database.
    Plain,
    /// Not plain SQLite, so encrypted (SQLCipher files begin with random salt).
    Encrypted,
}

/// Every plain SQLite file begins with these sixteen bytes.
const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";

/// Where a converted copy is written before it is checked.
pub const CONVERTING: &str = ".converting";
/// Where the original waits while its converted copy takes its place.
pub const ORIGINAL: &str = ".original";

/// The files SQLite may keep beside a database.
const SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];

/// `path` with `suffix` added to its file name.
pub fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

pub fn file_kind(path: &Path) -> std::io::Result<FileKind> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(FileKind::Missing),
        Err(e) => return Err(e),
    };
    let mut header = [0u8; 16];
    let mut read = 0;
    while read < header.len() {
        match file.read(&mut header[read..])? {
            0 => break,
            n => read += n,
        }
    }
    Ok(match read {
        // SQLite creates the file empty and writes its header with the first
        // change, so an empty file is a new plain database.
        0 => FileKind::Missing,
        16 if &header == SQLITE_HEADER => FileKind::Plain,
        _ => FileKind::Encrypted,
    })
}

/// The key as SQLCipher takes a raw key: `x'…'`, sixty-four hex digits.
///
/// Raw, so SQLCipher uses it as it is rather than running its own key
/// derivation over it; the password has already been through Argon2id.
fn key_literal(key: &RawKey) -> Zeroizing<String> {
    Zeroizing::new(format!("x'{}'", hex::encode(key.as_slice())))
}

/// Give a freshly opened connection its key. Must be the very first statement.
fn apply_key(conn: &Connection, key: &RawKey) -> rusqlite::Result<()> {
    let statement = Zeroizing::new(format!("PRAGMA key = \"{}\";", key_literal(key).as_str()));
    conn.execute_batch(&statement)
}

fn is_wrong_key(e: &rusqlite::Error) -> bool {
    matches!(
        e,
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::NotADatabase
    )
}

/// Open a connection to the budget, keyed if it is encrypted, and prove the key
/// works by reading the schema.
pub fn open_connection(path: &Path, key: Option<&RawKey>) -> DbResult<Connection> {
    let conn = Connection::open(path)?;
    if let Some(key) = key {
        apply_key(&conn, key)?;
    }
    match conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)) {
        Ok(_) => Ok(conn),
        Err(e) if is_wrong_key(&e) => Err(DatabaseError::WrongKey),
        Err(e) => Err(e.into()),
    }
}

/// Whether `key` opens the budget at `path`. Leaves the file as it was.
pub fn key_opens(path: &Path, key: &RawKey) -> DbResult<bool> {
    match open_connection(path, Some(key)) {
        Ok(_) => Ok(true),
        Err(DatabaseError::WrongKey) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Re-encrypt an open, encrypted database under a new key, in place.
///
/// SQLCipher rewrites every page inside one transaction, so if the computer
/// stops partway the file is left under the old key or the new one, never a
/// mixture. The caller keeps both keys on record until this has returned.
pub fn rekey(conn: &Connection, new_key: &RawKey) -> DbResult<()> {
    let statement = Zeroizing::new(format!("PRAGMA rekey = \"{}\";", key_literal(new_key).as_str()));
    conn.execute_batch(&statement)?;
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    Ok(())
}

/// The number of rows in every table, by name.
pub fn table_counts(conn: &Connection) -> DbResult<BTreeMap<String, i64>> {
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )?;
    let names = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut counts = BTreeMap::new();
    for name in names {
        let quoted = name.replace('"', "\"\"");
        let n: i64 = conn.query_row(&format!("SELECT count(*) FROM \"{quoted}\""), [], |r| r.get(0))?;
        counts.insert(name, n);
    }
    Ok(counts)
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Remove a database file and anything SQLite kept beside it.
fn remove_with_sidecars(path: &Path) -> std::io::Result<()> {
    remove_if_present(path)?;
    for sidecar in SIDECARS {
        remove_if_present(&beside(path, sidecar))?;
    }
    Ok(())
}

/// Make a rename durable: on Unix a rename is only safe on disk once the
/// folder holding it has been flushed. Windows has no equivalent call, and
/// its renames are journalled by NTFS.
fn sync_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        if let Ok(dir) = File::open(dir) {
            let _ = dir.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Write a converted copy of the open database `conn` to `dest`, keyed with
/// `to` (or plain, without one).
fn export(conn: &Connection, dest: &Path, to: Option<&RawKey>) -> DbResult<()> {
    let key = match to {
        Some(key) => key_literal(key),
        None => Zeroizing::new(String::new()),
    };
    let dest_str = dest
        .to_str()
        .ok_or_else(|| DatabaseError::Other("The budget's folder has a name indiBudget cannot use for this.".into()))?;
    conn.execute(
        "ATTACH DATABASE ?1 AS indibudget_export KEY ?2",
        rusqlite::params![dest_str, key.as_str()],
    )?;
    let result = (|| -> DbResult<()> {
        // A plain rollback journal for the copy, so nothing of it is left in a
        // write-ahead log when it is detached.
        conn.query_row("PRAGMA indibudget_export.journal_mode = DELETE", [], |_| Ok(()))?;
        // The copy is written table by table, so rows can arrive before the
        // rows they refer to; the check comes afterwards, against the copy.
        conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let exported = conn.query_row("SELECT sqlcipher_export('indibudget_export')", [], |_| Ok(()));
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        exported?;
        Ok(())
    })();
    let detached = conn.execute_batch("DETACH DATABASE indibudget_export;");
    result?;
    detached?;
    Ok(())
}

/// Open the copy on its own and check it is the whole budget, intact.
fn verify(dest: &Path, to: Option<&RawKey>, expected: &BTreeMap<String, i64>) -> DbResult<()> {
    let kind = file_kind(dest)?;
    let wanted = if to.is_some() { FileKind::Encrypted } else { FileKind::Plain };
    if kind != wanted {
        return Err(DatabaseError::Other(
            "The converted copy of the budget was not in the expected form.".into(),
        ));
    }
    let conn = open_connection(dest, to)?;
    let integrity: Vec<String> = conn
        .prepare("PRAGMA integrity_check")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<_, _>>()?;
    if integrity != ["ok"] {
        return Err(DatabaseError::Other(
            "The converted copy of the budget failed SQLite's integrity check.".into(),
        ));
    }
    let foreign_keys: i64 = conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0))?;
    if foreign_keys != 0 {
        return Err(DatabaseError::Other(
            "The converted copy of the budget has records pointing at records it does not have.".into(),
        ));
    }
    if &table_counts(&conn)? != expected {
        return Err(DatabaseError::Other(
            "The converted copy of the budget did not have the same number of records as the original.".into(),
        ));
    }
    drop(conn);
    File::open(dest)?.sync_all()?;
    Ok(())
}

/// Why a conversion failed, and the database to carry on with.
pub struct ConvertFailed {
    pub error: DatabaseError,
    /// The budget as it was, open again — or `None` if even that failed, in
    /// which case the files are left for [`recover`] at the next startup.
    pub db: Option<super::Database>,
}

/// Convert the open budget at `path` from key `from` to key `to` (`None` for
/// plain), and return it open under the new key.
///
/// On failure the original is put back and opened again, and the half-made
/// copy removed. See the module documentation for the order of steps.
pub fn convert(
    db: super::Database,
    path: &Path,
    from: Option<&RawKey>,
    to: Option<&RawKey>,
) -> Result<super::Database, ConvertFailed> {
    let converting = beside(path, CONVERTING);
    let original = beside(path, ORIGINAL);

    // Steps 1 and 2, with the original still open and untouched.
    let prepared = (|| -> DbResult<()> {
        remove_with_sidecars(&converting)?;
        let counts = db.with_connection(table_counts)?;
        db.with_connection(|conn| export(conn, &converting, to))?;
        verify(&converting, to, &counts)
    })();
    if let Err(error) = prepared {
        let _ = remove_with_sidecars(&converting);
        return Err(ConvertFailed { error, db: Some(db) });
    }

    // Step 3. Closing empties the write-ahead log into the file and removes
    // it; one left behind would belong to the original, and be wrongly
    // applied to the copy once the copy had the original's name.
    let Some(lock) = db.close() else {
        let _ = remove_with_sidecars(&converting);
        return Err(ConvertFailed {
            error: DatabaseError::Other("Only a budget kept on disk can be converted.".into()),
            db: None,
        });
    };
    let reopen_original = |error: DatabaseError, lock: File| {
        let _ = remove_with_sidecars(&converting);
        let db = super::Database::open_claimed(path, from, lock).ok();
        ConvertFailed { error, db }
    };
    if beside(path, "-wal").exists() {
        return Err(reopen_original(
            DatabaseError::Other(
                "The budget could not be closed cleanly to convert it. Nothing has been changed; try again."
                    .into(),
            ),
            lock,
        ));
    }
    let _ = remove_if_present(&beside(path, "-shm"));
    if let Err(e) = remove_with_sidecars(&original).and_then(|()| fs::rename(path, &original)) {
        return Err(reopen_original(e.into(), lock));
    }
    sync_dir(path);

    // Step 4.
    if let Err(e) = fs::rename(&converting, path) {
        let _ = fs::rename(&original, path);
        sync_dir(path);
        return Err(reopen_original(e.into(), lock));
    }
    sync_dir(path);

    match super::Database::open_claimed(path, to, lock) {
        Ok(db) => Ok(db),
        Err(error) => {
            // Should not happen — the copy was checked — but if the new file
            // will not open, the original goes back in its place.
            let _ = remove_with_sidecars(path);
            let restored = fs::rename(&original, path);
            sync_dir(path);
            let db = match (restored, super::claim(path)) {
                (Ok(()), Ok(lock)) => super::Database::open_claimed(path, from, lock).ok(),
                _ => None,
            };
            Err(ConvertFailed { error, db })
        }
    }
}

/// Put the budget's files back in order after a conversion that was cut short.
///
/// Called at startup, with the budget claimed but not yet opened. Never
/// removes the only copy of anything: the original is removed only by
/// [`discard_original`], once the budget has been opened.
pub fn recover(path: &Path) -> std::io::Result<()> {
    let converting = beside(path, CONVERTING);
    let original = beside(path, ORIGINAL);

    if !path.exists() && original.exists() {
        if converting.exists() {
            // Stopped between steps 3 and 4: the copy had already passed its
            // checks, so finish the swap. The original stays until the budget
            // has opened.
            fs::rename(&converting, path)?;
        } else {
            // The budget's own file is missing but the original is not: put
            // the original back.
            fs::rename(&original, path)?;
        }
        sync_dir(path);
    }

    // Stopped during steps 1 or 2: the budget was never touched, and the copy
    // may be incomplete.
    if converting.exists() || SIDECARS.iter().any(|s| beside(&converting, s).exists()) {
        remove_with_sidecars(&converting)?;
    }
    Ok(())
}

/// Remove the pre-conversion original, once the budget has opened from its
/// own file — after turning encryption on, the original is the unencrypted
/// budget, and must not be left lying around.
pub fn discard_original(path: &Path) -> std::io::Result<()> {
    remove_with_sidecars(&beside(path, ORIGINAL))?;
    sync_dir(path);
    Ok(())
}
