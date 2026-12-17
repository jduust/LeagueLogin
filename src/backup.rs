//! Encrypted, portable account backups (`.llbackup`).
//!
//! Windows Credential Manager entries are bound to the machine (DPAPI), so to
//! move accounts we re-encrypt them under a user-chosen passphrase:
//!
//! * key = Argon2id(passphrase, random 16-byte salt, 64 MiB, 3 passes)
//! * ciphertext = XChaCha20-Poly1305(key, random 24-byte nonce, payload)
//! * every header field is bound as associated data, so tampering with the
//!   KDF parameters or version fails decryption instead of weakening it.
//!
//! The file reveals nothing about the accounts (not even how many). Wrong
//! passphrase and tampered file are indistinguishable by design.

use anyhow::{Context, Result, anyhow, bail};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

const FORMAT: &str = "leaguelogin-backup";
const VERSION: u32 = 1;
pub const MIN_PASSPHRASE_LEN: usize = 10;

// Upper bounds so a crafted file can't make us allocate absurd memory.
const MAX_M_COST: u32 = 1024 * 1024; // 1 GiB
const MAX_T_COST: u32 = 20;

#[derive(Serialize, Deserialize)]
struct Envelope {
    format: String,
    version: u32,
    kdf: KdfParams,
    cipher: String,
    nonce: String,
    ciphertext: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct KdfParams {
    alg: String,
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
    salt: String,
}

#[derive(Serialize, Deserialize, Zeroize)]
pub struct BackupAccount {
    pub label: String,
    pub username: String,
    pub password: String,
}

#[derive(Serialize, Deserialize, Default, Zeroize)]
pub struct BackupPayload {
    pub accounts: Vec<BackupAccount>,
    pub preferred: Option<String>,
}

impl Drop for BackupPayload {
    fn drop(&mut self) {
        self.zeroize();
    }
}

fn aad(env_format: &str, version: u32, kdf: &KdfParams, cipher: &str) -> Vec<u8> {
    format!(
        "{env_format}|{version}|{}|{}|{}|{}|{}|{cipher}",
        kdf.alg, kdf.m_cost, kdf.t_cost, kdf.p_cost, kdf.salt
    )
    .into_bytes()
}

fn derive_key(passphrase: &str, kdf: &KdfParams) -> Result<Zeroizing<[u8; 32]>> {
    if kdf.alg != "argon2id" {
        bail!("unsupported KDF {}", kdf.alg);
    }
    if kdf.m_cost > MAX_M_COST || kdf.t_cost > MAX_T_COST || kdf.p_cost > 16 {
        bail!("backup KDF parameters out of range");
    }
    let salt = B64.decode(&kdf.salt).context("bad salt")?;
    let params = Params::new(kdf.m_cost, kdf.t_cost, kdf.p_cost, Some(32))
        .map_err(|e| anyhow!("argon2 params: {e}"))?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), &salt, key.as_mut())
        .map_err(|e| anyhow!("argon2: {e}"))?;
    Ok(key)
}

pub fn encrypt(payload: &BackupPayload, passphrase: &str) -> Result<String> {
    if passphrase.chars().count() < MIN_PASSPHRASE_LEN {
        bail!("passphrase must be at least {MIN_PASSPHRASE_LEN} characters");
    }
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 24];
    getrandom::fill(&mut salt).map_err(|e| anyhow!("rng: {e}"))?;
    getrandom::fill(&mut nonce).map_err(|e| anyhow!("rng: {e}"))?;

    let kdf = KdfParams {
        alg: "argon2id".into(),
        m_cost: 64 * 1024,
        t_cost: 3,
        p_cost: 1,
        salt: B64.encode(salt),
    };
    let cipher_name = "xchacha20poly1305";
    let key = derive_key(passphrase, &kdf)?;
    let cipher =
        XChaCha20Poly1305::new_from_slice(key.as_ref()).map_err(|_| anyhow!("key length"))?;

    let plaintext = Zeroizing::new(serde_json::to_vec(payload)?);
    let ad = aad(FORMAT, VERSION, &kdf, cipher_name);
    let ct = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plaintext.as_slice(),
                aad: &ad,
            },
        )
        .map_err(|_| anyhow!("encryption failed"))?;

    let env = Envelope {
        format: FORMAT.into(),
        version: VERSION,
        kdf,
        cipher: cipher_name.into(),
        nonce: B64.encode(nonce),
        ciphertext: B64.encode(ct),
    };
    Ok(serde_json::to_string_pretty(&env)?)
}

pub fn decrypt(file_text: &str, passphrase: &str) -> Result<BackupPayload> {
    let env: Envelope =
        serde_json::from_str(file_text).context("not a League Login backup file")?;
    if env.format != FORMAT {
        bail!("not a League Login backup file");
    }
    if env.version != VERSION {
        bail!(
            "unsupported backup version {} (update League Login)",
            env.version
        );
    }
    if env.cipher != "xchacha20poly1305" {
        bail!("unsupported cipher {}", env.cipher);
    }
    let key = derive_key(passphrase, &env.kdf)?;
    let cipher =
        XChaCha20Poly1305::new_from_slice(key.as_ref()).map_err(|_| anyhow!("key length"))?;
    let nonce: [u8; 24] = B64
        .decode(&env.nonce)?
        .try_into()
        .map_err(|_| anyhow!("bad nonce"))?;
    let ct = B64.decode(&env.ciphertext)?;
    let ad = aad(&env.format, env.version, &env.kdf, &env.cipher);
    let pt = Zeroizing::new(
        cipher
            .decrypt(&XNonce::from(nonce), Payload { msg: &ct, aad: &ad })
            .map_err(|_| anyhow!("wrong passphrase or the file was modified"))?,
    );
    Ok(serde_json::from_slice(&pt)?)
}

/// Collects accounts from Credential Manager into a payload.
pub fn collect(labels: Option<&[String]>) -> BackupPayload {
    let all = crate::creds::list_accounts();
    let chosen: Vec<&String> = match labels {
        Some(l) => all
            .iter()
            .filter(|a| l.iter().any(|x| x.eq_ignore_ascii_case(a)))
            .collect(),
        None => all.iter().collect(),
    };
    let accounts = chosen
        .into_iter()
        .filter_map(|l| crate::creds::get(l))
        .map(|c| BackupAccount {
            label: c.label.clone(),
            username: c.username.clone(),
            password: c.password.to_string(),
        })
        .collect();
    BackupPayload {
        accounts,
        preferred: None,
    }
}

pub enum Conflict {
    Skip,
    Overwrite,
}

pub struct ImportReport {
    pub added: Vec<String>,
    pub overwritten: Vec<String>,
    pub skipped: Vec<String>,
}

pub fn apply(payload: &BackupPayload, on_conflict: Conflict) -> Result<ImportReport> {
    let mut r = ImportReport {
        added: vec![],
        overwritten: vec![],
        skipped: vec![],
    };
    for a in &payload.accounts {
        let exists = crate::creds::exists(&a.label);
        match (exists, &on_conflict) {
            (true, Conflict::Skip) => r.skipped.push(a.label.clone()),
            (true, Conflict::Overwrite) => {
                crate::creds::save(&a.label, &a.username, &a.password)?;
                r.overwritten.push(a.label.clone());
            }
            (false, _) => {
                crate::creds::save(&a.label, &a.username, &a.password)?;
                r.added.push(a.label.clone());
            }
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> BackupPayload {
        BackupPayload {
            accounts: vec![BackupAccount {
                label: "Main".into(),
                username: "user1".into(),
                password: "p@ss wörd".into(),
            }],
            preferred: Some("Main".into()),
        }
    }

    #[test]
    fn roundtrip() {
        let text = encrypt(&sample(), "correct horse battery").unwrap();
        assert!(!text.contains("user1") && !text.contains("Main"));
        let back = decrypt(&text, "correct horse battery").unwrap();
        assert_eq!(back.accounts[0].password, "p@ss wörd");
        assert_eq!(back.preferred.as_deref(), Some("Main"));
    }

    #[test]
    fn wrong_passphrase_fails() {
        let text = encrypt(&sample(), "correct horse battery").unwrap();
        assert!(decrypt(&text, "wrong horse battery").is_err());
    }

    #[test]
    fn tampered_header_fails() {
        let text = encrypt(&sample(), "correct horse battery").unwrap();
        let tampered = text.replace("\"t_cost\": 3", "\"t_cost\": 1");
        assert_ne!(text, tampered);
        assert!(decrypt(&tampered, "correct horse battery").is_err());
    }

    #[test]
    fn short_passphrase_rejected() {
        assert!(encrypt(&sample(), "short").is_err());
    }
}
