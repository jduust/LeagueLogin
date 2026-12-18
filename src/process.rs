//! Process enumeration / termination and Riot Client discovery.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};

use crate::logf;

/// (pid, exe name) of every running process.
pub fn list() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let len = e
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(e.szExeFile.len());
                out.push((
                    e.th32ProcessID,
                    String::from_utf16_lossy(&e.szExeFile[..len]),
                ));
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

pub fn pids_named(exe: &str) -> Vec<u32> {
    list()
        .into_iter()
        .filter(|(_, n)| n.eq_ignore_ascii_case(exe))
        .map(|(p, _)| p)
        .collect()
}

pub fn is_running(exe: &str) -> bool {
    !pids_named(exe).is_empty()
}

pub fn league_running() -> bool {
    is_running("LeagueClient.exe") || is_running("LeagueClientUx.exe")
}

pub fn riot_running() -> bool {
    is_running("Riot Client.exe") || is_running("RiotClientServices.exe")
}

/// The Riot Client window is open. The Riot Client's own startup entry runs
/// only `RiotClientServices.exe --launch-background-mode` (no window), which
/// doesn't mean someone is using it.
pub fn riot_window_open() -> bool {
    is_running("Riot Client.exe")
}

const KILL_LIST: &[&str] = &[
    "LeagueClient.exe",
    "LeagueClientUx.exe",
    "LeagueClientUxRender.exe",
    "RiotClientServices.exe",
    "Riot Client.exe",
    "RiotClientCrashHandler.exe",
];

pub fn kill_league_processes() {
    logf!("Killing Riot/League processes...");
    for (pid, name) in list() {
        if KILL_LIST.iter().any(|k| k.eq_ignore_ascii_case(&name)) {
            unsafe {
                if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                    let _ = TerminateProcess(h, 1);
                    let _ = CloseHandle(h);
                }
            }
        }
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let alive = list()
            .iter()
            .any(|(_, n)| KILL_LIST.iter().any(|k| k.eq_ignore_ascii_case(n)));
        if !alive {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(200));
    logf!("Process cleanup complete.");
}

/// Locates RiotClientServices.exe: Riot's own install manifest first, then
/// the riotclient:// URI handler, then common paths on every drive.
pub fn find_riot_client() -> Option<PathBuf> {
    let program_data = std::env::var_os("ProgramData").map(PathBuf::from)?;
    let manifest = program_data
        .join("Riot Games")
        .join("RiotClientInstalls.json");
    if let Ok(text) = std::fs::read_to_string(&manifest)
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
    {
        for key in ["rc_live", "rc_default", "rc_beta"] {
            if let Some(p) = v.get(key).and_then(|x| x.as_str()) {
                let p = PathBuf::from(p);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }

    if let Some(p) = riotclient_uri_handler()
        && p.is_file()
    {
        return Some(p);
    }

    for drive in b'C'..=b'Z' {
        let root = format!("{}:\\", drive as char);
        for sub in [
            r"Riot Games\Riot Client\RiotClientServices.exe",
            r"Program Files\Riot Games\Riot Client\RiotClientServices.exe",
            r"Program Files (x86)\Riot Games\Riot Client\RiotClientServices.exe",
        ] {
            let p = PathBuf::from(&root).join(sub);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn riotclient_uri_handler() -> Option<PathBuf> {
    // reg query is simpler than pulling in the registry API for one read.
    let out = std::process::Command::new("reg")
        .args(["query", r"HKCR\riotclient\shell\open\command", "/ve"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.contains("REG_SZ"))?;
    let cmd = line.split("REG_SZ").nth(1)?.trim();
    let path = cmd.trim_start_matches('"').split('"').next()?;
    Some(PathBuf::from(path))
}

/// Starts Riot Client for League. `--force-renderer-accessibility` makes
/// Chromium expose its DOM to UI Automation; without it the login fields
/// are invisible to us.
pub fn launch_riot_client() -> anyhow::Result<()> {
    let exe =
        find_riot_client().ok_or_else(|| anyhow::anyhow!("RiotClientServices.exe not found"))?;
    logf!("Launching: {}", exe.display());
    std::process::Command::new(&exe)
        .args([
            "--launch-product=league_of_legends",
            "--launch-patchline=live",
            "--force-renderer-accessibility",
        ])
        .spawn()?;
    Ok(())
}
