use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Key, Nonce,
};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use thiserror::Error;
use zeroize::Zeroizing;

pub use crate::database::cipher::RawKey;

const NONCE_SIZE: usize = 12;
const SALT_SIZE: usize = 32;
const KEY_SIZE: usize = 32;

#[derive(Error, Debug)]
pub enum EncryptionError {
    #[error("Encryption failed: {0}")]
    EncryptionFailed(String),
    #[error("Decryption failed: {0}")]
    DecryptionFailed(String),
    #[error("Key derivation failed: {0}")]
    KeyDerivationFailed(String),
    #[error("That password is not right. Check it and try again.")]
    InvalidPassword,
    #[error("{0}")]
    WeakPassword(String),
    #[error("Encryption is not turned on.")]
    NotEnabled,
    #[error("Could not save the encryption settings: {0}")]
    Io(#[from] std::io::Error),
    #[error("The encryption settings file could not be read: {0}")]
    Serialization(String),
}

const MIN_PASSWORD_LENGTH: usize = 8;

/// The value encrypted under the key to check a password against, without
/// storing the password or the key.
const VERIFICATION_DATA: &[u8] = b"indiBudget_encryption_verification";

/// A change to the encryption that has been started but not yet confirmed.
///
/// Written to the settings file *before* the budget file is touched, so that
/// whatever state the computer stops in, the settings file still holds what
/// is needed to open the budget: a new key's salt is never only in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingKind {
    /// Turning encryption on: the budget may already be encrypted under the
    /// pending key.
    Enable,
    /// Turning encryption off: the budget may already be plain.
    Disable,
    /// Changing the password: the budget may already be under the pending key.
    ChangePassword,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingChange {
    pub kind: PendingKind,
    #[serde(default)]
    pub salt: Option<Vec<u8>>,
    #[serde(default)]
    pub verification_hash: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EncryptionConfig {
    pub enabled: bool,
    pub salt: Option<Vec<u8>>,
    pub verification_hash: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<PendingChange>,
}

/// Which of the recorded keys a password matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySlot {
    Current,
    Pending,
}

/// The password, the salt and the check value — never the key — are kept in
/// `encryption.json` beside the budget. The key exists only in memory, while
/// the budget is unlocked, and is wiped when it is locked.
pub struct EncryptionService {
    config: EncryptionConfig,
    key: Option<RawKey>,
    config_path: PathBuf,
}

impl EncryptionService {
    pub fn new(data_dir: PathBuf) -> Result<Self, EncryptionError> {
        let config_path = data_dir.join("encryption.json");

        let config = if config_path.exists() {
            let content = fs::read_to_string(&config_path)?;
            serde_json::from_str(&content)
                .map_err(|e| EncryptionError::Serialization(e.to_string()))?
        } else {
            EncryptionConfig::default()
        };

        Ok(Self {
            config,
            key: None,
            config_path,
        })
    }

    /// Whether the settings say the budget is encrypted.
    pub fn is_enabled(&self) -> bool {
        self.config.enabled
    }

    pub fn is_unlocked(&self) -> bool {
        self.key.is_some()
    }

    pub fn key(&self) -> Option<&RawKey> {
        self.key.as_ref()
    }

    pub fn pending_kind(&self) -> Option<PendingKind> {
        self.config.pending.as_ref().map(|p| p.kind)
    }

    /// Whether any key is on record that a password could be checked against.
    pub fn has_any_key(&self) -> bool {
        self.config.salt.is_some() || self.config.pending.as_ref().is_some_and(|p| p.salt.is_some())
    }

    /// The keys on record that `password` matches: the current one, a pending
    /// one, or (in principle) both. Wrong for every one of them is
    /// [`EncryptionError::InvalidPassword`].
    pub fn keys_for(&self, password: &str) -> Result<Vec<(KeySlot, RawKey)>, EncryptionError> {
        let mut found = Vec::new();
        let slots = [
            (KeySlot::Current, self.config.salt.as_ref(), self.config.verification_hash.as_ref()),
            (
                KeySlot::Pending,
                self.config.pending.as_ref().and_then(|p| p.salt.as_ref()),
                self.config.pending.as_ref().and_then(|p| p.verification_hash.as_ref()),
            ),
        ];
        for (slot, salt, check) in slots {
            let (Some(salt), Some(check)) = (salt, check) else {
                continue;
            };
            let key = derive_key(password, salt)?;
            if matches!(decrypt_bytes(check, &key), Ok(v) if v == VERIFICATION_DATA) {
                found.push((slot, key));
            }
        }
        if found.is_empty() {
            Err(EncryptionError::InvalidPassword)
        } else {
            Ok(found)
        }
    }

    /// The budget opened with the key in `slot`: make that the current key,
    /// forget any other, and keep the key for this session.
    pub fn accept(&mut self, slot: KeySlot, key: RawKey) -> Result<(), EncryptionError> {
        if slot == KeySlot::Pending {
            let pending = self.config.pending.take().ok_or(EncryptionError::NotEnabled)?;
            self.config.salt = pending.salt;
            self.config.verification_hash = pending.verification_hash;
        }
        let changed = !self.config.enabled || self.config.pending.is_some() || slot == KeySlot::Pending;
        self.config.enabled = true;
        self.config.pending = None;
        self.key = Some(key);
        if changed {
            self.save_config()?;
        }
        Ok(())
    }

    /// Record a new key for turning encryption on, and return it. Nothing is
    /// on until [`Self::commit_pending`].
    pub fn begin_enable(&mut self, password: &str) -> Result<RawKey, EncryptionError> {
        validate_password_strength(password)?;
        let (key, change) = new_key(password, PendingKind::Enable)?;
        self.config.pending = Some(change);
        self.save_config()?;
        Ok(key)
    }

    /// Check the password and record that encryption is being turned off.
    /// Returns the current key, which the budget is still under.
    pub fn begin_disable(&mut self, password: &str) -> Result<RawKey, EncryptionError> {
        let key = self.current_key_for(password)?;
        self.config.pending = Some(PendingChange {
            kind: PendingKind::Disable,
            salt: None,
            verification_hash: None,
        });
        self.save_config()?;
        Ok(key)
    }

    /// Check the old password and record a key for the new one. Returns the
    /// old key and the new.
    pub fn begin_change(
        &mut self,
        old_password: &str,
        new_password: &str,
    ) -> Result<(RawKey, RawKey), EncryptionError> {
        validate_password_strength(new_password)?;
        let old_key = self.current_key_for(old_password)?;
        let (new_key, change) = new_key(new_password, PendingKind::ChangePassword)?;
        self.config.pending = Some(change);
        self.save_config()?;
        Ok((old_key, new_key))
    }

    /// The pending key is now the one the budget is under.
    pub fn commit_pending(&mut self, key: RawKey) -> Result<(), EncryptionError> {
        self.accept(KeySlot::Pending, key)
    }

    /// Encryption is off: forget every key.
    pub fn finish_disable(&mut self) -> Result<(), EncryptionError> {
        self.config = EncryptionConfig::default();
        self.key = None;
        self.save_config()
    }

    /// The change did not happen; the budget is as it was.
    pub fn abandon_pending(&mut self) -> Result<(), EncryptionError> {
        if self.config.pending.take().is_some() {
            self.save_config()?;
        }
        Ok(())
    }

    /// Forget the key. It is wiped from memory as it drops.
    pub fn lock(&mut self) {
        self.key = None;
    }

    fn current_key_for(&self, password: &str) -> Result<RawKey, EncryptionError> {
        if !self.config.enabled {
            return Err(EncryptionError::NotEnabled);
        }
        self.keys_for(password)?
            .into_iter()
            .find(|(slot, _)| *slot == KeySlot::Current)
            .map(|(_, key)| key)
            .ok_or(EncryptionError::InvalidPassword)
    }

    pub fn encrypt(&self, plaintext: &str) -> Result<String, EncryptionError> {
        if !self.config.enabled {
            return Ok(plaintext.to_string());
        }

        let key = self.key.as_ref().ok_or(EncryptionError::DecryptionFailed(
            "Not unlocked".to_string(),
        ))?;
        let encrypted = encrypt_bytes(plaintext.as_bytes(), key)?;

        // Return as base64
        Ok(base64_encode(&encrypted))
    }

    pub fn decrypt(&self, ciphertext: &str) -> Result<String, EncryptionError> {
        if !self.config.enabled {
            return Ok(ciphertext.to_string());
        }

        let key = self.key.as_ref().ok_or(EncryptionError::DecryptionFailed(
            "Not unlocked".to_string(),
        ))?;
        let encrypted = base64_decode(ciphertext)
            .map_err(|_| EncryptionError::DecryptionFailed("Invalid base64".to_string()))?;

        let decrypted = decrypt_bytes(&encrypted, key)?;

        String::from_utf8(decrypted)
            .map_err(|_| EncryptionError::DecryptionFailed("Invalid UTF-8".to_string()))
    }

    /// Written to a temporary file and renamed into place, so the settings
    /// are always either the old ones or the new ones in full: a half-written
    /// file could lose the only record of the salt the budget's key needs.
    fn save_config(&self) -> Result<(), EncryptionError> {
        let content = serde_json::to_string_pretty(&self.config)
            .map_err(|e| EncryptionError::Serialization(e.to_string()))?;

        if let Some(parent) = self.config_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut temp = self.config_path.as_os_str().to_owned();
        temp.push(".tmp");
        let temp = PathBuf::from(temp);
        {
            let mut file = fs::File::create(&temp)?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&temp, &self.config_path)?;
        #[cfg(unix)]
        if let Some(parent) = self.config_path.parent() {
            if let Ok(dir) = fs::File::open(parent) {
                let _ = dir.sync_all();
            }
        }

        Ok(())
    }
}

/// A fresh salt and the key and check value for `password` under it.
fn new_key(password: &str, kind: PendingKind) -> Result<(RawKey, PendingChange), EncryptionError> {
    let mut rng = rand::thread_rng();
    let salt: Vec<u8> = (0..SALT_SIZE).map(|_| rng.gen()).collect();
    let key = derive_key(password, &salt)?;
    let verification_hash = encrypt_bytes(VERIFICATION_DATA, &key)?;
    Ok((
        key,
        PendingChange {
            kind,
            salt: Some(salt),
            verification_hash: Some(verification_hash),
        },
    ))
}

fn encrypt_bytes(plaintext: &[u8], key: &[u8; KEY_SIZE]) -> Result<Vec<u8>, EncryptionError> {
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));

    let mut rng = rand::thread_rng();
    let nonce_bytes: [u8; NONCE_SIZE] = rng.gen();
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(nonce, plaintext)
        .map_err(|e| EncryptionError::EncryptionFailed(e.to_string()))?;

    // Prepend nonce to ciphertext
    let mut result = nonce_bytes.to_vec();
    result.extend(ciphertext);

    Ok(result)
}

fn decrypt_bytes(ciphertext: &[u8], key: &[u8; KEY_SIZE]) -> Result<Vec<u8>, EncryptionError> {
    if ciphertext.len() < NONCE_SIZE {
        return Err(EncryptionError::DecryptionFailed(
            "Ciphertext too short".to_string(),
        ));
    }

    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));

    let nonce = Nonce::from_slice(&ciphertext[..NONCE_SIZE]);
    let ciphertext = &ciphertext[NONCE_SIZE..];

    cipher
        .decrypt(nonce, ciphertext)
        .map_err(|e| EncryptionError::DecryptionFailed(e.to_string()))
}

fn validate_password_strength(password: &str) -> Result<(), EncryptionError> {
    if password.len() < MIN_PASSWORD_LENGTH {
        return Err(EncryptionError::WeakPassword(format!(
            "The password must be at least {} characters long.",
            MIN_PASSWORD_LENGTH
        )));
    }

    let has_uppercase = password.chars().any(|c| c.is_uppercase());
    let has_lowercase = password.chars().any(|c| c.is_lowercase());
    let has_digit = password.chars().any(|c| c.is_ascii_digit());

    if !has_uppercase || !has_lowercase || !has_digit {
        return Err(EncryptionError::WeakPassword(
            "The password must contain an uppercase letter, a lowercase letter and a number.".to_string(),
        ));
    }

    Ok(())
}

fn derive_key(password: &str, salt: &[u8]) -> Result<RawKey, EncryptionError> {
    let params = Params::new(
        65536, // 64 MB memory
        3,     // 3 iterations
        4,     // 4 parallel lanes
        Some(KEY_SIZE),
    )
    .map_err(|e| EncryptionError::KeyDerivationFailed(e.to_string()))?;

    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);

    let mut key = Zeroizing::new([0u8; KEY_SIZE]);
    argon2
        .hash_password_into(password.as_bytes(), salt, key.as_mut())
        .map_err(|e| EncryptionError::KeyDerivationFailed(e.to_string()))?;

    Ok(key)
}

fn base64_encode(data: &[u8]) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine};
    STANDARD.encode(data)
}

fn base64_decode(data: &str) -> Result<Vec<u8>, base64::DecodeError> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    STANDARD.decode(data)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptionStatus {
    /// The budget needs a password to open.
    pub enabled: bool,
    /// The budget is open.
    pub unlocked: bool,
    /// Encryption was turned on in a version of indiBudget that never actually
    /// encrypted the file; it will be encrypted when next unlocked.
    #[serde(default)]
    pub needs_upgrade: bool,
}
