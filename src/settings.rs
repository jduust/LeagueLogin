//! App settings in `%LocalAppData%\LeagueLogin\settings.json` — same file and
//! keys as the C# version, so upgrades keep everything.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, w};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "PascalCase", default)]
pub struct Settings {
    pub start_at_startup: bool,
    pub start_minimized: bool,
    pub minimize_on_close: bool,
    pub auto_login_on_boot: bool,
    pub preferred_account: Option<String>,
    pub auto_update_check: bool,
    pub last_update_check_utc: Option<DateTime<Utc>>,
    pub skipped_version: Option<String>,
    /// New in 2.0: version that last ran, to notice updates however they
    /// arrived (in-app, MSI, by hand).
    pub last_version: Option<String>,
    /// New in 2.0: tick "Remember this app for 30 days" on Riot's 2FA screen.
    pub remember_device: bool,
    /// New in 2.0: reuse a running Riot Client (sign out + in, or launch
    /// straight away if already on that account) instead of restarting it.
    /// Off by default: a clean restart is what 1.x always did and avoids
    /// Riot's sign-out quirks.
    pub fast_switch: bool,
    /// New in 2.0: launch League after logging in.
    pub auto_play: bool,
    /// New in 2.0: download + switch to signed updates without asking.
    /// Opt-in; otherwise updates are only offered ("Download & install").
    pub auto_install_updates: bool,
    /// New in 2.0: last window size (logical points).
    pub window_size: Option<[f32; 2]>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            start_at_startup: false,
            start_minimized: false,
            minimize_on_close: true,
            auto_login_on_boot: false,
            preferred_account: None,
            auto_update_check: true,
            last_update_check_utc: None,
            skipped_version: None,
            last_version: None,
            remember_device: true,
            fast_switch: false,
            auto_play: true,
            auto_install_updates: false,
            window_size: None,
        }
    }
}

const RUN_KEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE: windows::core::PCWSTR = w!("LeagueLogin");

fn path() -> std::path::PathBuf {
    crate::paths::data_dir().join("settings.json")
}

impl Settings {
    pub fn load() -> Self {
        let mut s: Settings = std::fs::read_to_string(path())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        if crate::paths::test_mode() {
            return s;
        }
        // The registry is the source of truth for "start with Windows".
        let run = read_run_value();
        s.start_at_startup = run.is_some();
        // MSI upgrades rewrite the Run value without --boot-login; heal it.
        if let Some(v) = run
            && s.wants_boot_flag()
            && !v.contains("--boot-login")
        {
            s.apply_startup();
        }
        s
    }

    pub fn save(&self) {
        if let Ok(t) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path(), t);
        }
    }

    fn wants_boot_flag(&self) -> bool {
        self.auto_login_on_boot
            && self
                .preferred_account
                .as_deref()
                .is_some_and(|p| !p.is_empty())
    }

    /// Writes/removes the HKCU Run entry to match `start_at_startup`.
    pub fn apply_startup(&self) {
        self.apply_startup_with(&crate::update::launcher_exe());
    }

    /// Like `apply_startup`, for a given exe (the installer points it at
    /// the installed copy, not itself).
    pub fn apply_startup_with(&self, exe: &std::path::Path) {
        if crate::paths::test_mode() {
            return;
        }
        unsafe {
            if self.start_at_startup {
                let flag = if self.wants_boot_flag() {
                    " --boot-login"
                } else {
                    ""
                };
                let value = format!("\"{}\"{flag}", exe.display());
                let wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
                let _ = RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    RUN_KEY,
                    RUN_VALUE,
                    REG_SZ.0,
                    Some(wide.as_ptr() as *const _),
                    (wide.len() * 2) as u32,
                );
            } else {
                let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
            }
        }
    }
}

/// The current "start with Windows" command line, if any.
pub fn run_value() -> Option<String> {
    read_run_value()
}

fn read_run_value() -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
    let _ = HSTRING::new(); // keep import used on all cfgs
    Some(String::from_utf16_lossy(&buf[..n]))
}
