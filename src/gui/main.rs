//! League Login — tray GUI.
//!
//! Flags (kept compatible with 1.x):
//!   --account <name>   log in as <name> (taskbar jump list)
//!   --boot-login       log in as the preferred account if Riot isn't running
//!   --minimized        start hidden in the tray
//!   --install          show the installer (also when the exe's name contains "setup")
//!   --uninstall        remove the per-user install (Apps & Features)

#![windows_subsystem = "windows"]

mod app;
mod icons;
mod setup;
mod theme;
mod updater;
mod widgets;
mod worker;

use std::sync::Arc;

use leaguelogin::{logf, win};

#[derive(Clone, Debug, Default)]
pub struct Launch {
    pub account: Option<String>,
    pub boot_login: bool,
    pub minimized: bool,
    /// Restarted by the updater: wait for this (old) process to exit first.
    pub wait_pid: Option<u32>,
    /// Just restarted into a new version.
    pub updated: bool,
}

fn parse_args() -> Launch {
    let mut l = Launch::default();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--account" => l.account = it.next(),
            "--boot-login" => l.boot_login = true,
            "--minimized" => l.minimized = true,
            "--wait-pid" => l.wait_pid = it.next().and_then(|p| p.parse().ok()),
            "--updated" => l.updated = true,
            _ => {}
        }
    }
    l
}

pub fn load_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(include_bytes!("../../Assets/icon.ico")).ok()?;
    let img = img.into_rgba8();
    let (w, h) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width: w,
        height: h,
    })
}

fn main() {
    // Installer / uninstaller (Setup.exe, Apps & Features) — never handed over
    // to a downloaded version, and not subject to the single-instance rule.
    if leaguelogin::install::uninstall_requested() {
        setup::run_uninstall();
        return;
    }
    if leaguelogin::install::setup_requested() {
        setup::run();
        return;
    }
    // A verified, newer downloaded version takes over (see update.rs).
    if leaguelogin::update::forward_if_newer() {
        return;
    }
    let launch = parse_args();
    if let Some(pid) = launch.wait_pid {
        leaguelogin::update::wait_for_pid(pid, std::time::Duration::from_secs(20));
    }
    logf!("──────────────────────────────────────────────────────────");
    logf!("Session started | v{} (Rust)", env!("CARGO_PKG_VERSION"));

    // One app at a time. A second launch (shortcut, jump list, Start menu)
    // hands its request to the running instance and exits.
    if !win::acquire_single_instance() {
        use leaguelogin::ipc::{self, Command};
        // Let the running instance take keyboard focus when it shows itself.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX);
        }
        let cmd = match &launch.account {
            Some(a) => Some(Command::Account(a.clone())),
            None if launch.boot_login || launch.updated => None, // already running: nothing to do
            None => Some(Command::Show),
        };
        if let Some(cmd) = cmd {
            logf!("Already running — forwarding {cmd:?}.");
            if !ipc::send(&cmd)
                && let Some(h) = win::find_app_window()
            {
                win::show_and_focus(h);
            }
        }
        return;
    }

    let settings = leaguelogin::settings::Settings::load();
    // A plain launch right after a version change (the installer restarting
    // us after an upgrade the user started) shows the window once, even with
    // "Start in the tray", so the user sees the update landed.
    let just_upgraded = settings.last_version.as_deref() != Some(env!("CARGO_PKG_VERSION"));
    let start_hidden = launch.minimized
        || launch.boot_login
        || launch.account.is_some()
        || (settings.start_minimized && !just_upgraded);

    let mut vp = egui::ViewportBuilder::default()
        .with_title(win::window_title())
        .with_inner_size(settings.window_size.map(|[w, h]| [w.clamp(340.0, 1200.0), h.clamp(360.0, 1400.0)]).unwrap_or([380.0, 560.0]))
        .with_min_inner_size([340.0, 360.0])
        .with_decorations(false)
        .with_transparent(false)
        .with_visible(!start_hidden);
    if let Some(icon) = load_icon() {
        vp = vp.with_icon(Arc::new(icon));
    }
    // Clipboard shortcuts arrive as plain keys and are mapped to the Win32
    // clipboard in App::raw_input_hook (egui's clipboard backend is off).
    // eframe always shows the window after its first frame (ignoring
    // with_visible(false)), so a hidden start parks it off-screen; the app
    // hides it after that frame and centres it when first shown.
    if start_hidden {
        vp = vp.with_position([-32000.0, -32000.0]);
    }
    let options = eframe::NativeOptions {
        viewport: vp,
        centered: !start_hidden,
        clipboard_shortcuts: false,
        ..Default::default()
    };

    let r = eframe::run_native(
        win::window_title(),
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, launch, settings, start_hidden)))),
    );
    if let Err(e) = r {
        logf!("GUI error: {e}");
    }
}
