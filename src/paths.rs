use std::path::PathBuf;

/// Test mode: `LEAGUELOGIN_TEST_DIR` points settings/logs at a scratch
/// folder, credentials at a separate prefix, and disables registry/jump-list
/// writes — so UI tests never touch real accounts or startup entries.
pub fn test_dir() -> Option<PathBuf> {
    std::env::var_os("LEAGUELOGIN_TEST_DIR").map(PathBuf::from)
}

pub fn test_mode() -> bool {
    test_dir().is_some()
}

/// `%LocalAppData%\LeagueLogin` — shared with the C# version so settings,
/// account metadata and debug.log carry over on upgrade.
pub fn data_dir() -> PathBuf {
    if let Some(d) = test_dir() {
        let _ = std::fs::create_dir_all(&d);
        return d;
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("LeagueLogin");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn log_path() -> PathBuf {
    data_dir().join("debug.log")
}

/// Riot Client's local API lockfile (`name:pid:port:password:protocol`).
pub fn riot_lockfile() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_default();
    base.join("Riot Games")
        .join("Riot Client")
        .join("Config")
        .join("lockfile")
}
