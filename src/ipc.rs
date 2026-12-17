//! Single-instance messaging. The running app listens on a named pipe; a
//! second launch (desktop shortcut, jump list, Run key) sends its request
//! there and exits instead of starting another copy.
//!
//! The pipe is per Windows user and local-only. Windows' default pipe DACL
//! gives other users read access at most, and this pipe is inbound-only, so
//! other accounts on the PC can't send it commands.

use std::io::Write;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{PIPE_ACCESS_INBOUND, ReadFile};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::core::HSTRING;

use crate::logf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Show,
    Account(String),
    /// Quit (sent by the installer before it replaces the exe).
    Exit,
}

fn pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    let safe: String = user.chars().filter(|c| c.is_alphanumeric()).collect();
    let test = if crate::paths::test_mode() {
        ".test"
    } else {
        ""
    };
    format!(r"\\.\pipe\LeagueLogin.{safe}{test}")
}

fn encode(c: &Command) -> String {
    match c {
        Command::Show => "show\n".into(),
        Command::Exit => "exit\n".into(),
        Command::Account(a) => format!("account\t{a}\n"),
    }
}

fn decode(line: &str) -> Option<Command> {
    let line = line.trim_end_matches(['\r', '\n']);
    if line == "show" {
        return Some(Command::Show);
    }
    if line == "exit" {
        return Some(Command::Exit);
    }
    line.strip_prefix("account\t")
        .filter(|a| !a.is_empty() && a.len() < 256)
        .map(|a| Command::Account(a.to_string()))
}

/// Sends a command to the running instance. Returns false if none answered.
pub fn send(cmd: &Command) -> bool {
    for _ in 0..10 {
        match std::fs::OpenOptions::new().write(true).open(pipe_name()) {
            Ok(mut f) => return f.write_all(encode(cmd).as_bytes()).is_ok(),
            // ERROR_PIPE_BUSY (231): the server is between connections.
            Err(e) if e.raw_os_error() == Some(231) => {
                std::thread::sleep(Duration::from_millis(100))
            }
            Err(_) => return false,
        }
    }
    false
}

/// Listens for commands on a background thread for the life of the process.
pub fn serve(handler: impl Fn(Command) + Send + 'static) {
    std::thread::spawn(move || {
        let name = HSTRING::from(pipe_name());
        loop {
            let h = unsafe {
                CreateNamedPipeW(
                    &name,
                    PIPE_ACCESS_INBOUND,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    1,
                    0,
                    1024,
                    0,
                    None,
                )
            };
            if h == INVALID_HANDLE_VALUE {
                logf!("IPC: could not create pipe.");
                return;
            }
            unsafe {
                // ERROR_PIPE_CONNECTED means the client beat us to it — still fine.
                let _ = ConnectNamedPipe(h, None);
                let mut buf = [0u8; 1024];
                let mut n = 0u32;
                if ReadFile(h, Some(&mut buf), Some(&mut n), None).is_ok() {
                    let text = String::from_utf8_lossy(&buf[..n as usize]);
                    for line in text.lines() {
                        if let Some(c) = decode(line) {
                            handler(c);
                        }
                    }
                }
                let _ = DisconnectNamedPipe(h);
                let _ = CloseHandle(h);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        for c in [Command::Show, Command::Exit, Command::Account("Smurf 1".into())] {
            assert_eq!(decode(&encode(&c)), Some(c));
        }
        assert_eq!(decode("account\t"), None);
        assert_eq!(decode("rm -rf"), None);
    }
}
