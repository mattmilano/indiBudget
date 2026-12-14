//! Bank sync on a computer with no keychain.
//!
//! A file of its own because the keychain stand-in is process-wide: these
//! tests need the real code path with the keychain switched off, which the
//! in-memory stand-in used elsewhere would shadow.

mod common;

use common::*;
use indibudget_lib::database::repository;
use indibudget_lib::services::simplefin::{self, CredentialStorage};

const ACCESS_URL: &str = "https://user:secret@beta-bridge.simplefin.org/simplefin";

fn without_keychain() {
    std::env::set_var("INDIBUDGET_NO_KEYCHAIN", "1");
}

#[test]
fn the_access_url_falls_back_to_the_database_and_settings_say_so() {
    without_keychain();
    let db = db();
    let legacy = serde_json::json!({ "accessUrl": ACCESS_URL, "autoSync": false });
    db.with_connection(|conn| repository::set_setting(conn, simplefin::CONFIG_KEY, &legacy.to_string()))
        .unwrap();

    let status = db.with_connection(simplefin::status).unwrap();
    assert!(status.connected);
    assert_eq!(status.credential_storage, Some(CredentialStorage::Database));

    // Out of the ordinary settings, into the key the window cannot read.
    let raw = db
        .with_connection(|conn| repository::get_setting(conn, simplefin::CONFIG_KEY))
        .unwrap()
        .unwrap();
    assert!(!raw.contains("secret"), "{raw}");
    assert!(simplefin::FALLBACK_SECRET_KEY.starts_with(simplefin::SETTINGS_PREFIX));

    let mut config = db.with_connection(simplefin::load_config).unwrap();
    let url = db.with_connection(|conn| simplefin::load_credential(conn, &mut config)).unwrap();
    assert_eq!(url.as_deref(), Some(ACCESS_URL));
}

#[test]
fn disconnecting_without_a_keychain_removes_the_database_copy() {
    without_keychain();
    let db = db();
    db.with_connection(|conn| {
        let mut config = simplefin::load_config(conn)?;
        simplefin::store_credential(conn, &mut config, ACCESS_URL)
    })
    .unwrap();
    assert_eq!(
        db.with_connection(|conn| repository::get_setting(conn, simplefin::FALLBACK_SECRET_KEY))
            .unwrap()
            .as_deref(),
        Some(ACCESS_URL)
    );

    db.with_connection(simplefin::disconnect).unwrap();
    assert_eq!(
        db.with_connection(|conn| repository::get_setting(conn, simplefin::FALLBACK_SECRET_KEY))
            .unwrap(),
        None
    );
    let status = db.with_connection(simplefin::status).unwrap();
    assert!(!status.connected);
    assert_eq!(status.credential_storage, None);
}
