//! Tiny append-only logger writing to the same debug.log as the C# app.

use std::io::Write;
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());

pub fn write(msg: &str) {
    let line = format!(
        "[{}] {}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
        msg
    );
    let _g = LOCK.lock();
    eprint!("{line}");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crate::paths::log_path())
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Appends a raw multi-line block (used for UI tree dumps).
pub fn write_block(block: &str) {
    let _g = LOCK.lock();
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crate::paths::log_path())
    {
        let _ = f.write_all(block.as_bytes());
    }
}

#[macro_export]
macro_rules! logf {
    ($($arg:tt)*) => { $crate::log::write(&format!($($arg)*)) };
}
