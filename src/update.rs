//! Self-update.
//!
//! Upgrading from 1.x: the old app installs the release's `.msi`, which
//! replaces it in `Program Files` (same UpgradeCode).
//!
//! 2.x updates happen in the background without admin rights:
//! 1. Once a day the app asks GitHub for the latest release.
//! 2. If it is newer, `LeagueLogin-x64.exe` and its `.sig` are downloaded to
//!    `%LocalAppData%\LeagueLogin\app\<version>\`.
//! 3. The download must carry a valid Ed25519 signature from the release key
//!    (public half compiled in), bound to the version, or it is deleted.
//! 4. The app restarts into it. From then on the `Program Files` exe acts as a
//!    launcher: on start it re-verifies the newest local copy and hands over
//!    to it ([`forward_if_newer`]). Shortcuts, the Run key and jump list keep
//!    pointing at the stable `Program Files` path ([`launcher_exe`]).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};

use crate::{logf, paths};

pub const EXE_ASSET: &str = "LeagueLogin-x64.exe";
pub const SIG_ASSET: &str = "LeagueLogin-x64.exe.sig";
const API_URL: &str = "https://api.github.com/repos/jduust/LeagueLogin/releases/latest";
const RELEASES_PAGE: &str = "https://github.com/jduust/LeagueLogin/releases/latest";
const MAX_EXE: u64 = 64 * 1024 * 1024;

/// Release signing public key (base64, 32 bytes). Private half lives off-repo.
const PUBLIC_KEY_B64: &str = include_str!("../update-signing.pub");

pub type Version = (u32, u32, u32);

pub fn parse_version(s: &str) -> Option<Version> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let s = s.split(['-', '+']).next()?;
    let mut it = s.split('.').map(|p| p.parse::<u32>());
    let v = (it.next()?.ok()?, it.next().unwrap_or(Ok(0)).ok()?, it.next().unwrap_or(Ok(0)).ok()?);
    Some(v)
}

pub fn fmt(v: Version) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

pub fn current() -> Version {
    parse_version(env!("CARGO_PKG_VERSION")).unwrap_or((0, 0, 0))
}

#[derive(Clone, Debug)]
pub struct Release {
    pub version: Version,
    pub title: String,
    pub page: String,
    pub exe_url: Option<String>,
    pub sig_url: Option<String>,
}

impl Release {
    /// Can be installed in the background (signed exe present).
    pub fn auto_installable(&self) -> bool {
        self.exe_url.is_some() && self.sig_url.is_some()
    }
}

fn agent(timeout: u64) -> ureq::Agent {
    // Windows' own TLS (SChannel) and certificate store — the only TLS
    // provider compiled in; without this ureq panics on any https URL.
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(timeout)))
        .user_agent(format!("LeagueLogin/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn api_url() -> String {
    // Tests point this at a local server; never honoured outside test mode.
    if paths::test_mode()
        && let Ok(u) = std::env::var("LEAGUELOGIN_UPDATE_URL")
    {
        return u;
    }
    API_URL.into()
}

/// Asks GitHub for the latest release. `Ok(None)` = nothing newer.
pub fn check() -> Result<Option<Release>> {
    let v: serde_json::Value = agent(20)
        .get(&api_url())
        .header("Accept", "application/vnd.github+json")
        .call()
        .context("update check")?
        .body_mut()
        .read_json()?;
    let tag = v["tag_name"].as_str().unwrap_or_default();
    let version = parse_version(tag).ok_or_else(|| anyhow!("bad release tag '{tag}'"))?;
    if version <= current() {
        return Ok(None);
    }
    let asset = |name: &str| -> Option<String> {
        v["assets"].as_array()?.iter().find_map(|a| {
            (a["name"].as_str()? == name).then(|| a["browser_download_url"].as_str().map(String::from))?
        })
    };
    Ok(Some(Release {
        version,
        title: v["name"].as_str().unwrap_or(tag).to_string(),
        page: v["html_url"].as_str().unwrap_or(RELEASES_PAGE).to_string(),
        exe_url: asset(EXE_ASSET),
        sig_url: asset(SIG_ASSET),
    }))
}

// ── Signatures ────────────────────────────────────────────────────────────

/// The signed message: binds the binary's hash to its version so an old
/// (validly signed) release can't be served as a "newer" one.
pub fn signed_message(version: Version, exe_sha256: &[u8]) -> Vec<u8> {
    let mut m = b"LeagueLogin update v1\n".to_vec();
    m.extend_from_slice(fmt(version).as_bytes());
    m.push(b'\n');
    m.extend_from_slice(exe_sha256);
    m
}

pub fn sha256_file(p: &Path) -> Result<[u8; 32]> {
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().into())
}

fn public_key() -> Result<VerifyingKey> {
    let raw = base64::engine::general_purpose::STANDARD.decode(PUBLIC_KEY_B64.trim())?;
    let bytes: [u8; 32] = raw.try_into().map_err(|_| anyhow!("bad public key"))?;
    Ok(VerifyingKey::from_bytes(&bytes)?)
}

pub fn verify(exe: &Path, sig_b64: &str, version: Version) -> Result<()> {
    let sig = base64::engine::general_purpose::STANDARD.decode(sig_b64.trim())?;
    let sig = Signature::from_slice(&sig)?;
    let msg = signed_message(version, &sha256_file(exe)?);
    public_key()?.verify(&msg, &sig).map_err(|_| anyhow!("signature check failed"))
}

// ── Local versions ────────────────────────────────────────────────────────

pub fn app_root() -> PathBuf {
    paths::data_dir().join("app")
}

/// Installed (downloaded) versions, newest first. Not verified.
fn local_versions() -> Vec<(Version, PathBuf)> {
    let mut v: Vec<(Version, PathBuf)> = std::fs::read_dir(app_root())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let ver = parse_version(&e.file_name().to_string_lossy())?;
            let exe = e.path().join("LeagueLogin.exe");
            exe.exists().then_some((ver, exe))
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v
}

fn verify_installed(ver: Version, exe: &Path) -> Result<()> {
    let sig = std::fs::read_to_string(exe.with_extension("exe.sig"))?;
    verify(exe, &sig, ver)
}

fn running_from_app_root() -> bool {
    let exe = std::env::current_exe().unwrap_or_default();
    let root = app_root();
    let (exe, root) = (
        exe.to_string_lossy().to_lowercase(),
        root.to_string_lossy().to_lowercase(),
    );
    exe.starts_with(&root)
}

/// The path shortcuts, the Run key and the jump list should use: the
/// installed exe, even when this process is a downloaded update.
pub fn launcher_exe() -> PathBuf {
    if let Some(p) = std::env::var_os("LEAGUELOGIN_LAUNCHER").map(PathBuf::from)
        && p.exists()
    {
        return p;
    }
    std::env::current_exe().unwrap_or_default()
}

/// Called first thing at startup. If a verified newer copy has been
/// downloaded, starts it with the same arguments and returns true (the caller
/// exits). Takes ~20 ms (hashing the copy).
pub fn forward_if_newer() -> bool {
    if running_from_app_root() {
        return false;
    }
    for (ver, exe) in local_versions() {
        if ver <= current() {
            break;
        }
        if let Err(e) = verify_installed(ver, &exe) {
            logf!("Update {} failed verification ({e}); removing it.", fmt(ver));
            let _ = std::fs::remove_dir_all(exe.parent().unwrap_or(&exe));
            continue;
        }
        let me = std::env::current_exe().unwrap_or_default();
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX);
        }
        match std::process::Command::new(&exe)
            .args(std::env::args_os().skip(1))
            .env("LEAGUELOGIN_LAUNCHER", &me)
            .spawn()
        {
            Ok(_) => return true,
            Err(e) => logf!("Couldn't start update {}: {e}", fmt(ver)),
        }
    }
    false
}

/// Deletes downloaded versions that are older than what's running.
pub fn cleanup() {
    let cur = current();
    let me = std::env::current_exe().unwrap_or_default();
    for (ver, exe) in local_versions() {
        if ver < cur && exe != me {
            let _ = std::fs::remove_dir_all(exe.parent().unwrap_or(&exe));
        }
    }
    let _ = std::fs::remove_dir_all(app_root().join("partial"));
    remove_legacy_installers();
}

/// 1.x kept every installer it downloaded in `<data>\Updates`
/// (`LeagueLogin-<ver>-x64.msi`). 2.x never uses them. Only those files go;
/// the folder too once empty. One still locked by a running msiexec is
/// simply left for the next start.
fn remove_legacy_installers() {
    let dir = paths::data_dir().join("Updates");
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    let mut removed = 0;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("leaguelogin-")
            && name.ends_with(".msi")
            && e.path().is_file()
            && std::fs::remove_file(e.path()).is_ok()
        {
            removed += 1;
        }
    }
    if removed > 0 {
        logf!("Removed {removed} old installer(s) left by League Login 1.x.");
    }
    let _ = std::fs::remove_dir(&dir); // only succeeds when empty
}

// ── Download ──────────────────────────────────────────────────────────────

fn download_to(url: &str, dest: &Path, mut progress: impl FnMut(f32)) -> Result<()> {
    let resp = agent(600).get(url).call().with_context(|| format!("download {url}"))?;
    let total: Option<u64> = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    if total.is_some_and(|t| t > MAX_EXE) {
        bail!("download too large");
    }
    let mut reader = resp.into_body().into_with_config().limit(MAX_EXE).reader();
    let mut f = std::fs::File::create(dest)?;
    let mut buf = vec![0u8; 128 * 1024];
    let mut got = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n])?;
        got += n as u64;
        if let Some(t) = total {
            progress(got as f32 / t as f32);
        }
    }
    f.sync_all()?;
    Ok(())
}

/// Downloads + verifies a release into `app\<version>\`. Returns the exe path.
pub fn install(rel: &Release, progress: impl FnMut(f32)) -> Result<PathBuf> {
    let (Some(exe_url), Some(sig_url)) = (&rel.exe_url, &rel.sig_url) else {
        bail!("release has no signed update");
    };
    // Already downloaded earlier (e.g. app wasn't restarted yet)?
    let existing = app_root().join(fmt(rel.version)).join("LeagueLogin.exe");
    if existing.exists() && verify_installed(rel.version, &existing).is_ok() {
        return Ok(existing);
    }
    let staging = app_root().join("partial");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let exe = staging.join("LeagueLogin.exe");
    let sig_text = agent(30).get(sig_url).call()?.body_mut().read_to_string()?;
    download_to(exe_url, &exe, progress)?;
    if let Err(e) = verify(&exe, &sig_text, rel.version) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e.context("the download isn't signed by the League Login release key"));
    }
    std::fs::write(exe.with_extension("exe.sig"), sig_text.trim())?;
    let dest = app_root().join(fmt(rel.version));
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&staging, &dest)?;
    logf!("Update {} downloaded and verified.", fmt(rel.version));
    Ok(dest.join("LeagueLogin.exe"))
}

/// Restarts into the newest version: launches the launcher (which forwards),
/// telling it to wait for this process to exit first.
pub fn restart(minimized: bool) -> Result<()> {
    let mut cmd = std::process::Command::new(launcher_exe());
    cmd.arg("--wait-pid").arg(std::process::id().to_string()).arg("--updated");
    if minimized {
        cmd.arg("--minimized");
    }
    // The launcher forwards to the downloaded copy; make sure it knows where
    // it came from even if we are the downloaded copy ourselves.
    cmd.env("LEAGUELOGIN_LAUNCHER", launcher_exe());
    cmd.spawn()?;
    Ok(())
}

/// Blocks until process `pid` exits (max `timeout`).
pub fn wait_for_pid(pid: u32, timeout: Duration) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(h, timeout.as_millis() as u32);
            let _ = CloseHandle(h);
        }
    }
}

pub fn releases_page() -> &'static str {
    RELEASES_PAGE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v2.0.1"), Some((2, 0, 1)));
        assert_eq!(parse_version("1.1"), Some((1, 1, 0)));
        assert_eq!(parse_version("2.1.0-beta"), Some((2, 1, 0)));
        assert_eq!(parse_version("x"), None);
        assert!(parse_version("2.0.10") > parse_version("2.0.9"));
    }

    /// Real network: GitHub API + a release-asset download (which redirects
    /// to another host) over HTTPS. `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn github_https() {
        let rel: serde_json::Value = agent(20).get(API_URL).call().unwrap().body_mut().read_json().unwrap();
        assert!(rel["tag_name"].as_str().unwrap().starts_with('v'));
        let url = "https://github.com/jduust/LeagueLogin/releases/download/v1.1.2/LeagueLogin-1.1.2-x64.msi";
        let mut resp = agent(30).get(url).header("Range", "bytes=0-7").call().unwrap();
        let mut head = Vec::new();
        std::io::Read::read_to_end(&mut resp.body_mut().as_reader(), &mut head).unwrap();
        assert_eq!(&head[..4], &[0xD0, 0xCF, 0x11, 0xE0]); // MSI (OLE) signature
        // Certificates are really checked.
        assert!(agent(20).get("https://self-signed.badssl.com/").call().is_err());
    }

    #[test]
    fn public_key_parses() {
        public_key().unwrap();
    }
}
