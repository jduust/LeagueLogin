//! Windows Credential Manager storage.
//!
//! Byte-compatible with the C# version: target `LeagueLogin_<label>`,
//! `CRED_TYPE_GENERIC`, `CRED_PERSIST_LOCAL_MACHINE`, username in `UserName`
//! and the password as a UTF-16LE blob. Existing users' accounts therefore
//! show up unchanged after upgrading.

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Security::Credentials::{
    CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW,
    CredEnumerateW, CredFree, CredReadW, CredWriteW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};
use zeroize::{Zeroize, Zeroizing};

fn prefix() -> &'static str {
    if crate::paths::test_mode() {
        "LeagueLoginTest_"
    } else {
        "LeagueLogin_"
    }
}

/// A stored account. The password is wiped from memory on drop.
pub struct Credential {
    pub label: String,
    pub username: String,
    pub password: Zeroizing<String>,
}

pub fn list_accounts() -> Vec<String> {
    let mut out = Vec::new();
    let filter = HSTRING::from(format!("{}*", prefix()));
    let mut count = 0u32;
    let mut creds: *mut *mut CREDENTIALW = std::ptr::null_mut();
    unsafe {
        if CredEnumerateW(&filter, None, &mut count, &mut creds).is_err() {
            return out;
        }
        for i in 0..count as usize {
            let c = &**creds.add(i);
            if let Ok(target) = c.TargetName.to_string()
                && let Some(label) = strip_prefix_ci(&target, prefix())
            {
                out.push(label.to_string());
            }
        }
        CredFree(creds as *const _);
    }
    out.sort_by_key(|s| s.to_lowercase());
    out
}

pub fn get(label: &str) -> Option<Credential> {
    let target = HSTRING::from(format!("{}{label}", prefix()));
    let mut p: *mut CREDENTIALW = std::ptr::null_mut();
    unsafe {
        CredReadW(&target, CRED_TYPE_GENERIC, None, &mut p).ok()?;
        let c = &*p;
        let username = if c.UserName.is_null() {
            String::new()
        } else {
            c.UserName.to_string().unwrap_or_default()
        };
        let mut password = Zeroizing::new(String::new());
        if c.CredentialBlobSize > 0 && !c.CredentialBlob.is_null() {
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            let mut units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect();
            *password = String::from_utf16_lossy(&units);
            units.zeroize();
        }
        CredFree(p as *const _);
        Some(Credential {
            label: label.to_string(),
            username,
            password,
        })
    }
}

pub fn save(label: &str, username: &str, password: &str) -> Result<()> {
    if label.trim().is_empty() {
        bail!("account label is empty");
    }
    let mut target: Vec<u16> = format!("{}{label}", prefix())
        .encode_utf16()
        .chain([0])
        .collect();
    let mut user: Vec<u16> = username.encode_utf16().chain([0]).collect();
    let mut blob: Zeroizing<Vec<u8>> = Zeroizing::new(
        password
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect(),
    );
    let cred = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_mut_ptr()),
        Comment: PWSTR::null(),
        LastWritten: FILETIME::default(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: PWSTR::null(),
        UserName: PWSTR(user.as_mut_ptr()),
    };
    unsafe { CredWriteW(&cred, 0) }.context("CredWrite failed")?;
    Ok(())
}

pub fn delete(label: &str) -> Result<()> {
    let target = HSTRING::from(format!("{}{label}", prefix()));
    unsafe { CredDeleteW(&target, CRED_TYPE_GENERIC, None) }.context("CredDelete failed")?;
    Ok(())
}

pub fn exists(label: &str) -> bool {
    let target = HSTRING::from(format!("{}{label}", prefix()));
    let mut p: *mut CREDENTIALW = std::ptr::null_mut();
    unsafe {
        if CredReadW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None, &mut p).is_ok() {
            CredFree(p as *const _);
            true
        } else {
            false
        }
    }
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    (s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix))
        .then(|| &s[prefix.len()..])
}
