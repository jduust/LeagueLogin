//! Per-user install, no admin rights ("LeagueLogin-Setup.exe").
//!
//! The setup *is* the app: run under a name containing "setup" (or with
//! `--install`), it shows a small install window instead of the app.
//! Installing:
//! - copies the exe to `%LocalAppData%\Programs\LeagueLogin\LeagueLogin.exe`;
//! - adds Start menu (and optionally desktop) shortcuts;
//! - adds an Apps & Features entry under HKCU, whose Uninstall runs
//!   `LeagueLogin.exe --uninstall`;
//! - adds the optional "start with Windows" entry.
//!
//! Updates work as for the MSI install: verified versions are downloaded to
//! `%LocalAppData%\LeagueLogin\app\<ver>`, and the installed exe hands over to
//! the newest one (see `update.rs`).
//!
//! An older all-users install (the 1.x/2.0 MSI in Program Files) can be
//! removed first (`legacy_install` / `remove_legacy`); that's the only step
//! needing admin rights, and Windows asks once.
//!
//! Test mode (`LEAGUELOGIN_TEST_DIR`) keeps everything inside the test folder
//! and a test registry key, and never touches the Run entry or real MSI
//! installs.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RegDeleteTreeW, RegGetValueW, RRF_RT_REG_SZ,
    RegSetKeyValueW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath,
    ShellLink,
};
use windows::core::{HSTRING, Interface, PWSTR};

use crate::{logf, paths};

/// UpgradeCode of the 1.x MSI and the 2.0 bridge MSI (all-users installs).
const MSI_UPGRADE_CODE: &str = "{A1B2C3D4-E5F6-7890-ABCD-EF1234567890}";
const SHORTCUT: &str = "League Login.lnk";

/// Launched as the installer? (file name contains "setup", e.g.
/// "LeagueLogin-Setup (1).exe" from a browser, or `--install`)
pub fn setup_requested() -> bool {
    std::env::args().any(|a| a == "--install")
        || std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()))
            .is_some_and(|n| n.contains("setup"))
}

pub fn uninstall_requested() -> bool {
    std::env::args().any(|a| a == "--uninstall")
}

pub fn install_dir() -> PathBuf {
    match paths::test_dir() {
        Some(t) => t.join("Programs").join("LeagueLogin"),
        None => local_app_data().join("Programs").join("LeagueLogin"),
    }
}

pub fn installed_exe() -> PathBuf {
    install_dir().join("LeagueLogin.exe")
}

/// Version of the per-user install, if there is one.
pub fn installed_version() -> Option<String> {
    if !installed_exe().is_file() {
        return None;
    }
    reg_get(&uninstall_key(), "DisplayVersion").or(Some(String::from("?")))
}

fn local_app_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\Default\AppData\Local"))
}

fn uninstall_key() -> String {
    if paths::test_mode() {
        r"Software\LeagueLoginTest\Uninstall\LeagueLogin".into()
    } else {
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LeagueLogin".into()
    }
}

fn known_folder(id: &windows::core::GUID, test_name: &str) -> Result<PathBuf> {
    if let Some(t) = paths::test_dir() {
        return Ok(t.join(test_name));
    }
    unsafe {
        let p = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None)?;
        let s = p.to_string()?;
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        Ok(PathBuf::from(s))
    }
}

fn start_menu_shortcut() -> Result<PathBuf> {
    Ok(known_folder(&FOLDERID_Programs, "StartMenu")?.join(SHORTCUT))
}

fn desktop_shortcut() -> Result<PathBuf> {
    Ok(known_folder(&FOLDERID_Desktop, "Desktop")?.join(SHORTCUT))
}

/// Is there a League Login shortcut on the desktop? (keeps the choice on reinstall)
pub fn desktop_shortcut_exists() -> bool {
    desktop_shortcut().is_ok_and(|p| p.exists())
}

#[derive(Clone, Debug)]
pub struct Options {
    pub start_with_windows: bool,
    pub desktop_shortcut: bool,
}

/// Installs (or reinstalls/updates) the running exe for the current user.
/// Returns the installed exe. Any running copy is closed first.
pub fn install(opts: &Options) -> Result<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let src = std::env::current_exe()?;
    let dir = install_dir();
    let exe = installed_exe();
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    close_running_app(false);

    if src != exe {
        // A copy still running can't be overwritten, but it can be renamed
        // out of the way (removed on a later start, see `remove_stale`).
        if exe.exists() && std::fs::remove_file(&exe).is_err() {
            let old = dir.join(format!("LeagueLogin.exe.{}.old", std::process::id()));
            std::fs::rename(&exe, &old).context("replace the installed League Login")?;
        }
        std::fs::copy(&src, &exe).context("copy League Login")?;
    }

    make_shortcut(&start_menu_shortcut()?, &exe)?;
    let desk = desktop_shortcut()?;
    if opts.desktop_shortcut {
        make_shortcut(&desk, &exe)?;
    } else {
        let _ = std::fs::remove_file(&desk);
    }
    register_uninstall(&exe)?;
    shell_changed();

    let mut s = crate::settings::Settings::load();
    s.start_at_startup = opts.start_with_windows;
    s.save();
    s.apply_startup_with(&exe);

    logf!("Installed {} to {}.", env!("CARGO_PKG_VERSION"), dir.display());
    Ok(exe)
}

/// Starts the installed app (unelevated, detached from setup).
pub fn launch_installed() -> Result<()> {
    std::process::Command::new(installed_exe())
        .current_dir(install_dir())
        .spawn()
        .context("start League Login")?;
    Ok(())
}

/// Removes the per-user install. `remove_data` also deletes saved accounts
/// (Credential Manager) and settings. The install folder itself is deleted
/// by a short-lived `cmd` after this process exits (it runs from there).
pub fn uninstall(remove_data: bool) -> Result<()> {
    close_running_app(false);
    let dir = install_dir();
    let _ = std::fs::remove_file(start_menu_shortcut()?);
    let _ = std::fs::remove_file(desktop_shortcut()?);
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(uninstall_key()));
    }
    shell_changed();
    // Startup entry, only if it's ours (an all-users install may own it).
    if !paths::test_mode() {
        let mut s = crate::settings::Settings::load();
        if crate::settings::run_value().is_some_and(|v| v.to_lowercase().contains(&dir.to_string_lossy().to_lowercase())) {
            s.start_at_startup = false;
            s.apply_startup_with(&installed_exe());
        }
    }
    let _ = std::fs::remove_dir_all(crate::update::app_root());
    logf!("Uninstalling (data removed: {remove_data}).");
    if remove_data {
        for a in crate::creds::list_accounts() {
            let _ = crate::creds::delete(&a);
        }
        // Entry by entry, so one locked file doesn't stop the rest (and the
        // install folder, which the test layout nests in here, is skipped).
        if let Ok(rd) = std::fs::read_dir(paths::data_dir()) {
            for e in rd.flatten() {
                let p = e.path();
                if dir.starts_with(&p) {
                    continue;
                }
                let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            }
        }
        let _ = std::fs::remove_dir(paths::data_dir());
    }
    // The running exe can't delete itself: hand that to cmd, after we exit.
    let tmp = std::env::temp_dir();
    let cmd = format!("ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{}\"", dir.display());
    use std::os::windows::process::CommandExt;
    std::process::Command::new("cmd.exe")
        // Passed verbatim: Rust's argument quoting (\") isn't cmd syntax.
        .raw_arg(format!("/c {cmd}"))
        .current_dir(&tmp)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn()
        .context("schedule folder removal")?;
    Ok(())
}

/// Leftovers of replaced exes (`*.old`) next to the running exe.
pub fn remove_stale() {
    let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) else {
        return;
    };
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().ends_with(".old") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

fn make_shortcut(lnk: &Path, exe: &Path) -> Result<()> {
    if let Some(p) = lnk.parent() {
        std::fs::create_dir_all(p)?;
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let exe_h = HSTRING::from(exe.as_os_str());
        link.SetPath(&exe_h)?;
        link.SetIconLocation(&exe_h, 0)?;
        if let Some(d) = exe.parent() {
            link.SetWorkingDirectory(&HSTRING::from(d.as_os_str()))?;
        }
        link.SetDescription(&HSTRING::from("Switch League of Legends accounts"))?;
        let file: IPersistFile = link.cast()?;
        file.Save(&HSTRING::from(lnk.as_os_str()), true)?;
    }
    Ok(())
}

/// Tells Explorer that shortcuts and installed programs changed, so the
/// Start menu, search and Apps & Features pick them up.
fn shell_changed() {
    use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_FLUSH, SHCNF_IDLIST, SHChangeNotify};
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST | SHCNF_FLUSH, None, None) };
}

fn register_uninstall(exe: &Path) -> Result<()> {
    let key = uninstall_key();
    let exe_s = exe.display().to_string();
    let size_kb = std::fs::metadata(exe).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
    let strings = [
        ("DisplayName", "League Login".to_string()),
        ("DisplayVersion", env!("CARGO_PKG_VERSION").to_string()),
        ("Publisher", "LeagueLogin".to_string()),
        ("DisplayIcon", exe_s.clone()),
        ("InstallLocation", install_dir().display().to_string()),
        ("UninstallString", format!("\"{exe_s}\" --uninstall")),
        ("URLInfoAbout", "https://github.com/jduust/LeagueLogin".to_string()),
    ];
    for (name, value) in strings {
        reg_set_sz(&key, name, &value)?;
    }
    for (name, value) in [("NoModify", 1u32), ("NoRepair", 1), ("EstimatedSize", size_kb)] {
        unsafe {
            let r = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key.as_str()),
                &HSTRING::from(name),
                REG_DWORD.0,
                Some(&value as *const u32 as *const _),
                4,
            );
            if r != ERROR_SUCCESS {
                bail!("registry {name}: {r:?}");
            }
        }
    }
    Ok(())
}

fn reg_set_sz(key: &str, name: &str, value: &str) -> Result<()> {
    let wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
    unsafe {
        let r = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from(name),
            REG_SZ.0,
            Some(wide.as_ptr() as *const _),
            (wide.len() * 2) as u32,
        );
        if r != ERROR_SUCCESS {
            bail!("registry {name}: {r:?}");
        }
    }
    Ok(())
}

fn reg_get(key: &str, name: &str) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut size = (buf.len() * 2) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    let n = (size as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..n]))
}

// ── Running copies ────────────────────────────────────────────────────────

/// Paths of running League Login processes (other than this one).
fn running_app_pids(filter: impl Fn(&str) -> bool) -> Vec<u32> {
    let me = std::process::id();
    crate::process::pids_named("LeagueLogin.exe")
        .into_iter()
        .filter(|&pid| pid != me && image_path(pid).is_some_and(|p| filter(&p.to_lowercase())))
        .collect()
}

fn image_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Closes the running app: politely first (tray icon removed properly), then
/// by force after 4 s. Only League Login itself, matched by its exe paths:
/// the per-user install and downloaded updates, plus — only when replacing
/// the all-users install (`legacy`) — the Program Files copy. In test mode
/// nothing outside the test folder is ever matched.
fn close_running_app(legacy: bool) {
    let dir = install_dir().to_string_lossy().to_lowercase();
    let app = crate::update::app_root().to_string_lossy().to_lowercase();
    let test = paths::test_mode();
    let ours = |p: &str| {
        p.starts_with(&dir)
            || p.starts_with(&app)
            || (legacy && !test && p.contains(r"\program files\leaguelogin\"))
            // A copy that was running while an MSI removed or replaced it:
            // Windows Installer moved its exe to its rollback folder.
            || (legacy && !test && p.contains(r"\config.msi\"))
    };
    if running_app_pids(ours).is_empty() {
        return;
    }
    let _ = crate::ipc::send(&crate::ipc::Command::Exit);
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(4) {
        if running_app_pids(ours).is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    for pid in running_app_pids(ours) {
        logf!("Closing League Login (pid {pid}) by force.");
        unsafe {
            if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                let _ = TerminateProcess(h, 0);
                let _ = CloseHandle(h);
            }
        }
    }
    std::thread::sleep(Duration::from_millis(300));
}

// ── Older all-users (MSI) install ─────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct Legacy {
    pub product_code: String,
    pub version: String,
}

/// The 1.x / 2.0 MSI install in Program Files, if present.
pub fn legacy_install() -> Option<Legacy> {
    if paths::test_mode() {
        // Lets tests exercise the UI without touching a real install.
        return std::env::var("LEAGUELOGIN_TEST_LEGACY").ok().map(|v| Legacy {
            product_code: "{TEST}".into(),
            version: v,
        });
    }
    use windows::Win32::System::ApplicationInstallationAndServicing::{
        MsiEnumRelatedProductsW, MsiGetProductInfoW,
    };
    unsafe {
        let mut code = [0u16; 39];
        if MsiEnumRelatedProductsW(&HSTRING::from(MSI_UPGRADE_CODE), None, 0, PWSTR(code.as_mut_ptr())) != 0 {
            return None;
        }
        let product_code = String::from_utf16_lossy(&code[..38]);
        let mut ver = [0u16; 64];
        let mut len = ver.len() as u32;
        let version = if MsiGetProductInfoW(
            &HSTRING::from(product_code.as_str()),
            windows::core::w!("VersionString"),
            Some(PWSTR(ver.as_mut_ptr())),
            Some(&mut len),
        ) == 0
        {
            String::from_utf16_lossy(&ver[..len as usize])
        } else {
            "?".into()
        };
        Some(Legacy { product_code, version })
    }
}

/// Uninstalls the MSI install (Windows asks for admin rights once). Accounts
/// and settings are untouched: they live in the user profile.
pub fn remove_legacy(l: &Legacy) -> Result<()> {
    close_running_app(true);
    if paths::test_mode() {
        std::thread::sleep(Duration::from_millis(800));
        return Ok(());
    }
    logf!("Removing the all-users install {} ({}).", l.version, l.product_code);
    let status = std::process::Command::new("msiexec.exe")
        .args(["/x", &l.product_code, "/passive", "/norestart"])
        .status()
        .context("start Windows Installer")?;
    match status.code() {
        Some(0) | Some(1605) | Some(3010) => Ok(()), // done / not installed / reboot later
        Some(1602) => bail!("Removing the old version was cancelled."),
        c => bail!("Windows Installer failed (code {c:?})."),
    }
}

#[cfg(test)]
mod tests {
    /// Reads (never changes) the machine's MSI installs: `cargo test -- --ignored legacy`.
    #[test]
    #[ignore]
    fn legacy_detection() {
        println!("legacy install: {:?}", super::legacy_install());
    }
}
