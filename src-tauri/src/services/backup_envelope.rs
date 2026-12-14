//! Password protection for backup files.
//!
//! A plain backup is readable by anyone who gets hold of the file: every
//! account, transaction, payee and note. This wraps the same JSON in a small,
//! self-describing envelope so a person can choose to protect it.
//!
//! The envelope is itself JSON, so it stays recognisable and future versions
//! can read it without guessing:
//!
//! ```json
//! {
//!   "format": "indibudget-encrypted-backup",
//!   "version": 1,
//!   "created_at": "2026-12-14T10:00:00+00:00",
//!   "kdf": { "algorithm": "argon2id", "version": 19, "memory_kib": 65536,
//!            "iterations": 3, "parallelism": 4 },
//!   "cipher": "aes-256-gcm",
//!   "salt": "<base64>", "nonce": "<base64>", "ciphertext": "<base64>"
//! }
//! ```
//!
//! The key comes from the password through Argon2id with a fresh random salt,
//! and AES-256-GCM seals the backup with a fresh random nonce. GCM is
//! authenticated, so a wrong password and a file changed after it was written
//! are both caught rather than producing garbage. Everything in the envelope
//! except the nonce and ciphertext is bound in as associated data, so someone
//! editing the stated parameters or the creation date is caught the same way.

use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Key, Nonce,
};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{engine::general_purpose::STANDARD, Engine};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const ENVELOPE_FORMAT: &str = "indibudget-encrypted-backup";
pub const ENVELOPE_VERSION: u32 = 1;
const CIPHER: &str = "aes-256-gcm";
const KDF_ALGORITHM: &str = "argon2id";
const SALT_SIZE: usize = 16;
const NONCE_SIZE: usize = 12;
const KEY_SIZE: usize = 32;

/// Shortest password accepted when protecting a backup.
///
/// Argon2id makes each guess slow, but a very short password still falls to
/// a patient guesser; eight characters is the same floor the app password uses.
pub const MIN_BACKUP_PASSWORD_CHARS: usize = 8;

#[derive(Error, Debug)]
pub enum EnvelopeError {
    #[error("A backup password needs at least {MIN_BACKUP_PASSWORD_CHARS} characters. Choose a longer one, or export without a password.")]
    PasswordTooShort,
    #[error("This backup is protected with a password. Enter the password it was exported with to restore it.")]
    PasswordRequired,
    #[error("The password is wrong, or the backup file has been changed or damaged since it was made. Check the password and try again; if it is right, this copy of the file cannot be trusted.")]
    WrongPasswordOrTampered,
    #[error("This password-protected backup uses a format indiBudget does not recognise ({0}). It may have been made by a newer version; update indiBudget and try again.")]
    Unsupported(String),
    #[error("This password-protected backup is damaged and cannot be opened ({0}).")]
    Damaged(String),
    #[error("The backup could not be encrypted ({0}). Nothing was written; please try again.")]
    Failed(String),
}

/// How the key was derived, stored so the file can be opened again even if
/// the defaults change in a later version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    pub algorithm: String,
    pub version: u32,
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
}

impl Default for KdfParams {
    /// The same cost the app password uses: about a second on an ordinary
    /// laptop, which is what makes guessing slow.
    fn default() -> Self {
        Self {
            algorithm: KDF_ALGORITHM.to_string(),
            version: 0x13,
            memory_kib: 64 * 1024,
            iterations: 3,
            parallelism: 4,
        }
    }
}

impl KdfParams {
    /// Refuse parameters this version cannot use, or that would let a crafted
    /// file make the app allocate gigabytes or spin for minutes before it
    /// could even say the password is wrong.
    fn check(&self) -> Result<(), EnvelopeError> {
        if self.algorithm != KDF_ALGORITHM || self.version != 0x13 {
            return Err(EnvelopeError::Unsupported(format!(
                "key derivation {} version {}",
                self.algorithm, self.version
            )));
        }
        let sane = (8 * 1024..=1024 * 1024).contains(&self.memory_kib)
            && (1..=10).contains(&self.iterations)
            && (1..=16).contains(&self.parallelism);
        if !sane {
            return Err(EnvelopeError::Damaged(
                "its key-derivation settings are outside the range indiBudget accepts".into(),
            ));
        }
        Ok(())
    }

    fn derive(&self, password: &str, salt: &[u8]) -> Result<[u8; KEY_SIZE], EnvelopeError> {
        let params = Params::new(
            self.memory_kib,
            self.iterations,
            self.parallelism,
            Some(KEY_SIZE),
        )
        .map_err(|e| EnvelopeError::Damaged(e.to_string()))?;
        let mut key = [0u8; KEY_SIZE];
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(password.as_bytes(), salt, &mut key)
            .map_err(|e| EnvelopeError::Failed(e.to_string()))?;
        Ok(key)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    pub format: String,
    pub version: u32,
    pub created_at: String,
    pub kdf: KdfParams,
    pub cipher: String,
    pub salt: String,
    pub nonce: String,
    pub ciphertext: String,
}

/// The parts of the envelope bound into the ciphertext as associated data.
///
/// A struct rather than the parsed JSON, so the bytes are the same however the
/// file happens to be laid out on disk.
#[derive(Serialize)]
struct BoundHeader<'a> {
    format: &'a str,
    version: u32,
    created_at: &'a str,
    kdf: &'a KdfParams,
    cipher: &'a str,
    salt: &'a str,
}

impl Envelope {
    fn bound_header(&self) -> Result<Vec<u8>, EnvelopeError> {
        serde_json::to_vec(&BoundHeader {
            format: &self.format,
            version: self.version,
            created_at: &self.created_at,
            kdf: &self.kdf,
            cipher: &self.cipher,
            salt: &self.salt,
        })
        .map_err(|e| EnvelopeError::Failed(e.to_string()))
    }
}

/// Whether a parsed backup file is an envelope rather than a plain backup.
pub fn is_envelope(value: &serde_json::Value) -> bool {
    value.get("format").and_then(|f| f.as_str()) == Some(ENVELOPE_FORMAT)
}

pub fn check_password(password: &str) -> Result<(), EnvelopeError> {
    if password.chars().count() < MIN_BACKUP_PASSWORD_CHARS {
        return Err(EnvelopeError::PasswordTooShort);
    }
    Ok(())
}

/// Encrypt `plaintext` under `password` with the default key-derivation cost.
pub fn seal(plaintext: &[u8], password: &str, created_at: &str) -> Result<Envelope, EnvelopeError> {
    seal_with(plaintext, password, created_at, KdfParams::default())
}

/// Encrypt with chosen key-derivation settings. Exposed so tests can use a
/// cheaper cost; the app always goes through [`seal`].
pub fn seal_with(
    plaintext: &[u8],
    password: &str,
    created_at: &str,
    kdf: KdfParams,
) -> Result<Envelope, EnvelopeError> {
    check_password(password)?;
    kdf.check()?;

    let mut rng = rand::thread_rng();
    let mut salt = [0u8; SALT_SIZE];
    rng.fill_bytes(&mut salt);
    let mut nonce = [0u8; NONCE_SIZE];
    rng.fill_bytes(&mut nonce);

    let mut envelope = Envelope {
        format: ENVELOPE_FORMAT.to_string(),
        version: ENVELOPE_VERSION,
        created_at: created_at.to_string(),
        kdf,
        cipher: CIPHER.to_string(),
        salt: STANDARD.encode(salt),
        nonce: STANDARD.encode(nonce),
        ciphertext: String::new(),
    };

    let key = envelope.kdf.derive(password, &salt)?;
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
    let aad = envelope.bound_header()?;
    let sealed = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|e| EnvelopeError::Failed(e.to_string()))?;
    envelope.ciphertext = STANDARD.encode(sealed);
    Ok(envelope)
}

/// Decrypt an envelope, refusing a wrong password or any change to the file.
pub fn open(envelope: &Envelope, password: &str) -> Result<Vec<u8>, EnvelopeError> {
    if envelope.format != ENVELOPE_FORMAT || envelope.version != ENVELOPE_VERSION {
        return Err(EnvelopeError::Unsupported(format!(
            "{} version {}",
            envelope.format, envelope.version
        )));
    }
    if envelope.cipher != CIPHER {
        return Err(EnvelopeError::Unsupported(format!(
            "cipher {}",
            envelope.cipher
        )));
    }
    envelope.kdf.check()?;

    let decode = |field: &str, text: &str| {
        STANDARD
            .decode(text)
            .map_err(|_| EnvelopeError::Damaged(format!("its {field} is not valid base64")))
    };
    let salt = decode("salt", &envelope.salt)?;
    let nonce = decode("nonce", &envelope.nonce)?;
    let sealed = decode("ciphertext", &envelope.ciphertext)?;
    if salt.len() < SALT_SIZE {
        return Err(EnvelopeError::Damaged("its salt is too short".into()));
    }
    if nonce.len() != NONCE_SIZE {
        return Err(EnvelopeError::Damaged(
            "its nonce is the wrong length".into(),
        ));
    }

    let key = envelope.kdf.derive(password, &salt)?;
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
    let aad = envelope.bound_header()?;
    cipher
        .decrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: &sealed,
                aad: &aad,
            },
        )
        .map_err(|_| EnvelopeError::WrongPasswordOrTampered)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cheap() -> KdfParams {
        KdfParams {
            memory_kib: 8 * 1024,
            iterations: 1,
            parallelism: 1,
            ..KdfParams::default()
        }
    }

    #[test]
    fn round_trips_and_refuses_a_changed_header() {
        let env = seal_with(b"hello", "correct horse", "2026-12-14", cheap()).unwrap();
        assert_eq!(open(&env, "correct horse").unwrap(), b"hello");

        let mut edited = env.clone();
        edited.created_at = "2020-01-01".into();
        assert!(matches!(
            open(&edited, "correct horse"),
            Err(EnvelopeError::WrongPasswordOrTampered)
        ));
    }

    #[test]
    fn refuses_extravagant_kdf_settings() {
        let mut env = seal_with(b"hello", "correct horse", "2026-12-14", cheap()).unwrap();
        env.kdf.memory_kib = 64 * 1024 * 1024;
        assert!(matches!(
            open(&env, "correct horse"),
            Err(EnvelopeError::Damaged(_))
        ));
    }

    #[test]
    fn refuses_a_short_password() {
        assert!(matches!(
            seal_with(b"x", "short", "now", cheap()),
            Err(EnvelopeError::PasswordTooShort)
        ));
    }
}
