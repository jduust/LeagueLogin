use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{
    Align, Color32, CornerRadius, Frame, Id, Key, Layout, Margin, RichText, Role, Sense, Stroke,
    StrokeKind, Ui, WidgetInfo, vec2,
};
use leaguelogin::login::{LoginOptions, SwitchOptions};
use leaguelogin::meta::{self, Meta};
use leaguelogin::settings::Settings;
use leaguelogin::{backup, creds, logf, process, win};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use zeroize::Zeroizing;

use crate::Launch;
use crate::icons::{self, Icon};
use crate::theme::*;
use crate::widgets::{self as w, Field, Kind};
use crate::updater::{State as UpdState, Updater};
use crate::worker::{self, Job, Shared};

enum TrayMsg {
    Show,
    Exit,
    Account(String),
}

#[derive(Default)]
struct EditState {
    original: Option<String>,
    label: String,
    username: String,
    password: Zeroizing<String>,
    show_password: bool,
    error: String,
    focus_once: bool,
}

struct ExportState {
    selected: Vec<(String, bool)>,
    pass1: Zeroizing<String>,
    pass2: Zeroizing<String>,
    show: bool,
    error: String,
}

struct ImportState {
    path: Option<std::path::PathBuf>,
    pass: Zeroizing<String>,
    show: bool,
    overwrite: bool,
    error: String,
}

enum Page {
    Accounts,
    Settings,
    Edit(EditState),
    Export(ExportState),
    Import(ImportState),
}

impl Page {
    fn title(&self) -> &'static str {
        match self {
            Page::Accounts => "League Login",
            Page::Settings => "Settings",
            Page::Edit(s) if s.original.is_some() => "Edit account",
            Page::Edit(_) => "Add account",
            Page::Export(_) => "Export accounts",
            Page::Import(_) => "Import accounts",
        }
    }
}

struct Toast {
    text: String,
    error: bool,
    at: Instant,
}

pub struct App {
    settings: Settings,
    meta: Meta,
    accounts: Vec<String>,
    job: Shared,
    page: Page,
    confirm_remove: Option<String>,
    search: String,
    mfa_input: String,
    mfa_focus: bool,
    mfa_last_submitted: String,
    toast: Option<Toast>,
    tray: Option<TrayIcon>,
    tray_rx: Receiver<TrayMsg>,
    tray_tx: Sender<TrayMsg>,
    visible: bool,
    quit: bool,
    pending: Option<String>,
    updater: Updater,
    update_dismissed: bool,
    /// User clicked "Download & install": restart as soon as it's ready.
    install_requested: bool,
    logo: Option<egui::TextureHandle>,
    resize_seen: Option<([f32; 2], Instant)>,
    /// Started hidden: window is parked off-screen until first shown.
    offscreen: bool,
    /// Frames left in which to re-assert "hidden" (eframe shows the window
    /// after its first frame).
    hide_frames: u8,
    hwnd: Option<windows::Win32::Foundation::HWND>,
    riot_path: Option<String>,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        launch: Launch,
        settings: Settings,
        hidden: bool,
    ) -> Self {
        crate::theme::apply(&cc.egui_ctx);
        let mut hwnd = None;
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(h) = cc.window_handle()
                && let RawWindowHandle::Win32(w32) = h.as_raw()
            {
                let h = windows::Win32::Foundation::HWND(w32.hwnd.get() as *mut _);
                win::style_window(h);
                hwnd = Some(h);
            }
        }
        let logo = crate::load_icon().map(|i| {
            let img = egui::ColorImage::from_rgba_unmultiplied(
                [i.width as usize, i.height as usize],
                &i.rgba,
            );
            cc.egui_ctx
                .load_texture("logo", img, egui::TextureOptions::LINEAR)
        });
        let (tx, rx) = channel();
        let mut app = Self {
            settings,
            meta: Meta::load(),
            accounts: vec![],
            job: Arc::new(Mutex::new(Job::default())),
            page: Page::Accounts,
            confirm_remove: None,
            search: String::new(),
            mfa_input: String::new(),
            mfa_focus: false,
            mfa_last_submitted: String::new(),
            toast: None,
            tray: None,
            tray_rx: rx,
            tray_tx: tx,
            visible: !hidden,
            quit: false,
            pending: None,
            updater: Updater::new(),
            update_dismissed: false,
            install_requested: false,
            logo,
            resize_seen: None,
            offscreen: hidden,
            hide_frames: if hidden { 20 } else { 0 },
            hwnd: None,
            riot_path: None,
        };
        app.hwnd = hwnd;
        app.refresh_accounts();
        app.install_tray(&cc.egui_ctx);
        app.debug_preview();
        // Updated since last run? (`--updated` from the in-app updater, or a
        // version change from the MSI / 1.x — 1.x settings have no
        // LastVersion, but do have accounts.)
        let now = env!("CARGO_PKG_VERSION");
        if app.settings.last_version.as_deref() != Some(now) {
            let upgraded = launch.updated || app.settings.last_version.is_some() || !app.accounts.is_empty();
            if upgraded {
                logf!("Now running {now} (was {}).", app.settings.last_version.as_deref().unwrap_or("1.x"));
                app.toast(format!("Updated to League Login {now}"));
            }
            app.settings.last_version = Some(now.to_string());
            app.settings.save();
        }
        std::thread::spawn(|| {
            leaguelogin::update::cleanup();
            leaguelogin::install::remove_stale();
        });
        app.maybe_check_updates(&cc.egui_ctx);

        // Requests from later launches of LeagueLogin.exe.
        let tx = app.tray_tx.clone();
        let c = cc.egui_ctx.clone();
        leaguelogin::ipc::serve(move |cmd| {
            let msg = match cmd {
                leaguelogin::ipc::Command::Show => TrayMsg::Show,
                leaguelogin::ipc::Command::Account(a) => TrayMsg::Account(a),
                leaguelogin::ipc::Command::Exit => TrayMsg::Exit,
            };
            let _ = tx.send(msg);
            c.request_repaint();
        });

        if let Some(acc) = launch.account {
            app.launch(&cc.egui_ctx, &acc, false);
        } else if launch.boot_login {
            match app.settings.preferred_account.clone() {
                Some(p)
                    if !p.is_empty() && !process::riot_window_open() && !process::league_running() =>
                {
                    logf!("--boot-login: logging in as {p}.");
                    app.launch(&cc.egui_ctx, &p, true);
                }
                Some(_) => logf!("--boot-login: Riot Client or League already open, skipping."),
                None => logf!("--boot-login: no preferred account set, skipping."),
            }
        }
        app
    }

    // ── Accounts ───────────────────────────────────────────────────────

    fn refresh_accounts(&mut self) {
        let mut accs = creds::list_accounts();
        let pref = self.settings.preferred_account.clone().unwrap_or_default();
        accs.sort_by(|a, b| {
            let pa = a.eq_ignore_ascii_case(&pref);
            let pb = b.eq_ignore_ascii_case(&pref);
            pb.cmp(&pa)
                .then_with(|| {
                    self.meta
                        .get(b)
                        .last_used_utc
                        .cmp(&self.meta.get(a).last_used_utc)
                })
                .then_with(|| a.to_lowercase().cmp(&b.to_lowercase()))
        });
        self.accounts = accs;
        if let Err(e) = win::update_jump_list(&self.accounts) {
            logf!("Jump list update failed: {e}");
        }
        self.rebuild_tray_menu();
    }

    /// Starts a login, or — if one is already running — cancels it and
    /// queues this one (clicking an account always does what you'd expect).
    fn launch(&mut self, ctx: &egui::Context, label: &str, boot: bool) {
        let (running, current, age) = {
            let j = self.job.lock().unwrap();
            (j.running, j.label.clone(), j.started.map(|t| t.elapsed()))
        };
        if !running {
            self.start_job(ctx, label, boot, false);
            return;
        }
        if current.eq_ignore_ascii_case(label) && age.is_some_and(|d| d < Duration::from_secs(2)) {
            return; // double-click
        }
        logf!("New request for {label} while logging in as {current} — restarting.");
        {
            let mut j = self.job.lock().unwrap();
            j.cancel = true;
            j.mfa_code = None;
            j.status = format!("Stopping, then switching to {label}...");
        }
        self.pending = Some(label.to_string());
        ctx.request_repaint();
    }

    fn start_job(&mut self, ctx: &egui::Context, label: &str, boot: bool, force_restart: bool) {
        let opts = SwitchOptions {
            login: LoginOptions {
                remember_device: self.settings.remember_device,
                ..Default::default()
            },
            play: self.settings.auto_play,
            // Default: always a clean restart (as 1.x). "Fast account
            // switching" reuses a running client — except when an interrupted
            // attempt may have left Riot mid-flow (e.g. another account's 2FA
            // screen).
            force_restart: force_restart || !self.settings.fast_switch || boot,
            // At boot nothing of ours is running, but the Riot Client's own
            // startup entry may have started it in background mode: then
            // restart it cleanly rather than reusing it.
            never_kill: boot && !process::riot_running(),
        };
        self.mfa_last_submitted.clear();
        worker::start(&self.job, ctx, label, opts);
    }

    fn toast(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            error: false,
            at: Instant::now(),
        });
    }

    fn toast_err(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            error: true,
            at: Instant::now(),
        });
    }

    fn is_preferred(&self, label: &str) -> bool {
        self.settings
            .preferred_account
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case(label))
    }

    fn set_preferred(&mut self, label: Option<String>) {
        self.settings.preferred_account = label;
        self.settings.save();
        if self.settings.start_at_startup {
            self.settings.apply_startup();
        }
        self.refresh_accounts();
    }

    fn open_edit(&mut self, label: Option<&str>) {
        self.page = Page::Edit(match label.and_then(creds::get) {
            Some(c) => EditState {
                original: Some(c.label.clone()),
                label: c.label.clone(),
                username: c.username.clone(),
                focus_once: true,
                ..Default::default()
            },
            None => EditState {
                focus_once: true,
                ..Default::default()
            },
        });
    }

    /// Dev aid: LEAGUELOGIN_PREVIEW=settings|add|export|import|mfa|busy opens
    /// that view at startup (used for screenshots).
    fn debug_preview(&mut self) {
        match std::env::var("LEAGUELOGIN_PREVIEW").as_deref() {
            Ok("settings") => self.page = Page::Settings,
            Ok("add") => self.open_edit(None),
            Ok("export") => self.page = self.export_page(),
            Ok("import") => {
                self.page = Page::Import(ImportState {
                    path: None,
                    pass: Default::default(),
                    show: false,
                    overwrite: false,
                    error: String::new(),
                })
            }
            Ok("mfa") | Ok("busy") => {
                let mut j = self.job.lock().unwrap();
                j.label = self
                    .accounts
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "Main".into());
                j.running = true;
                j.started = Some(Instant::now());
                j.status = "Filling in credentials...".into();
                if std::env::var("LEAGUELOGIN_PREVIEW").as_deref() == Ok("mfa") {
                    j.status = "Waiting for verification code...".into();
                    j.mfa = Some(worker::MfaAsk {
                        email: Some("jak**@****.dk".into()),
                        retry: false,
                    });
                }
            }
            _ => {}
        }
    }

    fn export_page(&self) -> Page {
        Page::Export(ExportState {
            selected: self.accounts.iter().map(|a| (a.clone(), true)).collect(),
            pass1: Default::default(),
            pass2: Default::default(),
            show: false,
            error: String::new(),
        })
    }

    // ── Tray ───────────────────────────────────────────────────────────

    fn install_tray(&mut self, ctx: &egui::Context) {
        win::enable_dark_menus();
        let Some(icon) = crate::load_icon()
            .and_then(|i| tray_icon::Icon::from_rgba(i.rgba, i.width, i.height).ok())
        else {
            return;
        };
        let tx = self.tray_tx.clone();
        let c = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                let _ = tx.send(TrayMsg::Show);
                c.request_repaint();
            }
        }));
        let tx = self.tray_tx.clone();
        let c = ctx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            let msg = match e.id.0.as_str() {
                "show" => TrayMsg::Show,
                "exit" => TrayMsg::Exit,
                other => match other.strip_prefix("acc:") {
                    Some(a) => TrayMsg::Account(a.to_string()),
                    None => return,
                },
            };
            let _ = tx.send(msg);
            c.request_repaint();
        })));
        match TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip(win::window_title())
            .with_menu(Box::new(self.tray_menu()))
            .with_menu_on_left_click(false)
            .build()
        {
            Ok(t) => self.tray = Some(t),
            Err(e) => logf!("Tray icon failed: {e}"),
        }
    }

    /// Native (instant) tray menu, dark via `win::enable_dark_menus`; each
    /// account gets a dot in its avatar colour.
    fn tray_menu(&self) -> Menu {
        use tray_icon::menu::IconMenuItem;
        let menu = Menu::new();
        for a in &self.accounts {
            let text = if self.is_preferred(a) { format!("{a}   ★") } else { a.clone() };
            let _ = menu.append(&IconMenuItem::with_id(format!("acc:{a}"), text, true, Some(dot_icon(w::avatar_color(a))), None));
        }
        if !self.accounts.is_empty() {
            let _ = menu.append(&PredefinedMenuItem::separator());
        }
        let app_icon = crate::load_icon().and_then(|i| tray_icon::menu::Icon::from_rgba(i.rgba, i.width, i.height).ok());
        let _ = menu.append(&IconMenuItem::with_id("show", "Open League Login", true, app_icon, None));
        let _ = menu.append(&MenuItem::with_id("exit", "Exit", true, None));
        menu
    }

    fn rebuild_tray_menu(&self) {
        if let Some(t) = &self.tray {
            t.set_menu(Some(Box::new(self.tray_menu())));
        }
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.visible = true;
        self.hide_frames = 0;
        if std::mem::take(&mut self.offscreen) {
            // First show after a hidden start: centre on the primary monitor.
            let (mon, size) = ctx.input(|i| {
                (i.viewport().monitor_size, i.viewport().outer_rect.map(|r| r.size()))
            });
            if let (Some(m), Some(sz)) = (mon, size) {
                let pos = ((m - sz) / 2.0).max(egui::Vec2::ZERO);
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos.to_pos2()));
            }
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        // winit skips Visible(true) if it never saw the start-up hide (done
        // with Win32 above), so show it the same way.
        if let Some(h) = self.hwnd {
            win::show_and_focus(h);
        }
        ctx.request_repaint();
    }

    fn hide_window(&mut self, ctx: &egui::Context) {
        self.visible = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    /// Daily update check (when enabled). Cheap to call every frame.
    fn maybe_check_updates(&mut self, ctx: &egui::Context) {
        if !self.settings.auto_update_check || self.updater.busy() {
            return;
        }
        let due = leaguelogin::paths::test_mode()
            && std::env::var_os("LEAGUELOGIN_UPDATE_URL").is_some()
            && self.updater.get() == UpdState::Idle
            || self
                .settings
                .last_update_check_utc
                .is_none_or(|t| chrono::Utc::now() - t > chrono::TimeDelta::hours(20));
        if due {
            self.settings.last_update_check_utc = Some(chrono::Utc::now());
            self.settings.save();
            self.updater.check(ctx, self.settings.auto_install_updates);
        }
    }

    /// A verified update is ready. Switch to it when the user asked for it
    /// ("Download & install" / "Restart"), or — only with auto-install on —
    /// when nobody is looking (window hidden). Never during a login.
    fn apply_ready_update(&mut self, ctx: &egui::Context, force: bool) {
        let UpdState::Ready { version } = self.updater.get() else { return };
        if self.quit {
            return; // already restarting
        }
        let busy = {
            let j = self.job.lock().unwrap();
            j.running || j.mfa.is_some()
        };
        let allowed = force || self.install_requested || (self.settings.auto_install_updates && !self.visible);
        if busy || !allowed {
            return;
        }
        logf!("Restarting into {version}.");
        match leaguelogin::update::restart(!self.visible) {
            Ok(()) => self.quit = true,
            Err(e) => self.toast_err(format!("Couldn't restart: {e}")),
        }
        ctx.request_repaint();
    }

    /// Remembers the window size once a resize has settled for a second.
    fn track_window_size(&mut self, ctx: &egui::Context) {
        let Some(r) = ctx.input(|i| i.viewport().inner_rect) else { return };
        let size = [r.width().round(), r.height().round()];
        if !self.visible || size[0] < 100.0 || Some(size) == self.settings.window_size {
            self.resize_seen = None;
            return;
        }
        match self.resize_seen {
            Some((s, t)) if s == size && t.elapsed() > Duration::from_secs(1) => {
                self.settings.window_size = Some(size);
                self.settings.save();
                self.resize_seen = None;
            }
            Some((s, _)) if s == size => ctx.request_repaint_after(Duration::from_millis(300)),
            _ => {
                self.resize_seen = Some((size, Instant::now()));
                ctx.request_repaint_after(Duration::from_millis(1100));
            }
        }
    }

    fn close_clicked(&mut self, ctx: &egui::Context) {
        if self.settings.minimize_on_close && self.tray.is_some() {
            self.hide_window(ctx);
        } else {
            self.quit = true;
        }
    }
}

// ── Frame logic (also runs while hidden in the tray) ──────────────────────

impl eframe::App for App {
    /// egui-winit's clipboard is disabled (its crate can't be resolved), so
    /// clipboard shortcuts arrive as plain keys; map them to the Win32 clipboard.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        let mut extra = vec![];
        raw.events.retain(|e| match e {
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if modifiers.command_only() => match key {
                Key::V => {
                    if let Some(t) = win::read_clipboard() {
                        extra.push(egui::Event::Paste(t.replace("\r\n", "\n")));
                    }
                    false
                }
                Key::C => {
                    extra.push(egui::Event::Copy);
                    false
                }
                Key::X => {
                    extra.push(egui::Event::Cut);
                    false
                }
                _ => true,
            },
            _ => true,
        });
        raw.events.extend(extra);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // eframe makes the window visible after its first paint; while we
        // mean to be hidden, undo that (checked over the first frames).
        if self.hide_frames > 0 {
            self.hide_frames -= 1;
            if !self.visible
                && let Some(h) = self.hwnd
            {
                win::hide_if_visible(h);
            }
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        self.track_window_size(ctx);
        while let Ok(m) = self.tray_rx.try_recv() {
            match m {
                TrayMsg::Show => self.show_window(ctx),
                TrayMsg::Exit => self.quit = true,
                TrayMsg::Account(a) => self.launch(ctx, &a, false),
            }
        }

        let (running, status, mfa, outcome, label) = {
            let mut j = self.job.lock().unwrap();
            (
                j.running,
                j.status.clone(),
                j.mfa.clone(),
                j.outcome.take(),
                j.label.clone(),
            )
        };
        if let Some(t) = &self.tray {
            let tip = if running {
                format!("League Login — {label}: {status}")
            } else {
                "League Login".into()
            };
            let _ = t.set_tooltip(Some(tip.chars().take(120).collect::<String>()));
        }
        if mfa.is_some() && !self.visible {
            self.show_window(ctx);
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
            self.mfa_focus = true;
        }
        if mfa.is_none() {
            self.mfa_input.clear();
        }
        if let Some(res) = outcome {
            match &res {
                Ok(()) => {
                    self.meta.record_launch(&label);
                    self.refresh_accounts();
                    let what = if self.settings.auto_play {
                        "League is starting"
                    } else {
                        "Logged in"
                    };
                    self.toast(format!("{what} — {label}"));
                }
                Err(e) if e == "Cancelled" => {}
                Err(e) => self.toast_err(format!("{label}: {e}")),
            }
            if let Some(next) = self.pending.take() {
                self.start_job(ctx, &next, false, true);
            }
        }
        if running {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.maybe_check_updates(ctx);
        self.apply_ready_update(ctx, false);
        // Wake up hourly even when idle in the tray, for the daily check.
        ctx.request_repaint_after(Duration::from_secs(3600));

        if ctx.input(|i| i.viewport().close_requested())
            && !self.quit
            && self.settings.minimize_on_close
            && self.tray.is_some()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_window(ctx);
        }
        if self.quit {
            if let Ok(mut j) = self.job.lock() {
                j.cancel = true;
            }
            self.tray = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Esc goes back from sub-pages.
        if !matches!(self.page, Page::Accounts)
            && self.confirm_remove.is_none()
            && ctx.input(|i| i.key_pressed(Key::Escape))
        {
            self.page = if matches!(self.page, Page::Export(_) | Page::Import(_)) {
                Page::Settings
            } else {
                Page::Accounts
            };
        }

        self.title_bar(ui, &ctx);
        self.progress_footer(ui);
        self.update_banner(ui, &ctx);
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG_DEEP).inner_margin(Margin {
                left: 16,
                right: 16,
                top: 4,
                bottom: 8,
            }))
            .show(ui, |ui| match self.page {
                Page::Accounts => self.accounts_page(ui, &ctx),
                Page::Settings => self.settings_page(ui),
                Page::Edit(_) => self.edit_page(ui),
                Page::Export(_) => self.export_page_ui(ui),
                Page::Import(_) => self.import_page_ui(ui),
            });
        self.remove_modal(&ctx);
        self.draw_toast(&ctx);
        w::resize_grip(ui);

        // Window outline (borderless window on Windows 10 has no frame).
        let r = ctx.content_rect();
        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            Id::unique("outline"),
        ))
        .rect_stroke(r, 0.0, Stroke::new(1.0, LINE), StrokeKind::Inside);

        // Clipboard output (Ctrl+C in fields) → Win32 clipboard.
        let copied: Vec<String> = ctx.output_mut(|o| {
            let mut out = vec![];
            o.commands.retain(|c| match c {
                egui::OutputCommand::CopyText(t) => {
                    out.push(t.clone());
                    false
                }
                _ => true,
            });
            out
        });
        if let Some(t) = copied.last() {
            let _ = win::copy_to_clipboard(t);
        }
    }
}

// ── Chrome ────────────────────────────────────────────────────────────────

impl App {
    fn title_bar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        egui::Panel::top("title")
            .exact_size(48.0)
            .frame(Frame::NONE.fill(BG_DEEP).inner_margin(Margin {
                left: 12,
                right: 4,
                top: 4,
                bottom: 0,
            }))
            .show(ui, |ui| {
                let bar = ui.interact(ui.max_rect(), Id::unique("drag"), Sense::click_and_drag());
                if bar.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                ui.horizontal_centered(|ui| {
                    if matches!(self.page, Page::Accounts) {
                        if let Some(logo) = &self.logo {
                            ui.add(egui::Image::new(logo).fit_to_exact_size(vec2(22.0, 22.0)));
                        }
                        ui.add_space(2.0);
                    } else if w::icon_button(ui, Icon::Back, "Back", 32.0, TEXT).clicked() {
                        self.page = if matches!(self.page, Page::Export(_) | Page::Import(_)) {
                            Page::Settings
                        } else {
                            Page::Accounts
                        };
                    }
                    ui.label(
                        RichText::new(self.page.title())
                            .family(semibold())
                            .size(15.0)
                            .color(TEXT),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        if w::chrome_button(ui, Icon::Close, "Close", true).clicked() {
                            self.close_clicked(ctx);
                        }
                        if w::chrome_button(ui, Icon::Minimize, "Minimize", false).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                        if matches!(self.page, Page::Accounts)
                            && w::chrome_button(ui, Icon::Gear, "Settings", false).clicked()
                        {
                            self.riot_path =
                                process::find_riot_client().map(|p| p.display().to_string());
                            self.page = Page::Settings;
                        }
                    });
                });
            });
    }

    /// Slim bar at the bottom while a login runs: status + Cancel.
    fn progress_footer(&mut self, ui: &mut Ui) {
        let (running, status, label, cancel) = {
            let j = self.job.lock().unwrap();
            (j.running, j.status.clone(), j.label.clone(), j.cancel)
        };
        if !running {
            return;
        }
        egui::Panel::bottom("progress")
            .frame(Frame::NONE.fill(BG_CARD).inner_margin(Margin {
                left: 16,
                right: 10,
                top: 8,
                bottom: 8,
            }))
            .show(ui, |ui| {
                let top = ui.max_rect().top() - 8.0;
                let strip = egui::Rect::from_min_max(
                    egui::pos2(ui.max_rect().left() - 16.0, top),
                    egui::pos2(ui.max_rect().right() + 10.0, top + 2.0),
                );
                w::progress_strip(ui, strip);
                ui.horizontal(|ui| {
                    w::spinner(ui, 14.0, ACCENT);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(RichText::new(&label).size(12.5).family(semibold()));
                        ui.add(
                            egui::Label::new(RichText::new(&status).size(11.5).color(MUTED))
                                .truncate(),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(!cancel, |ui| {
                            if w::button(ui, Kind::Secondary, None, "Cancel").clicked() {
                                self.job.lock().unwrap().cancel = true;
                            }
                        });
                    });
                });
            });
    }

    /// Bottom banner: update available / downloading / ready.
    fn update_banner(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let st = self.updater.get();
        let offered = |v: &str| !self.update_dismissed && self.settings.skipped_version.as_deref() != Some(v);
        let (text, button, dismiss) = match &st {
            UpdState::Available { version } if offered(version) => {
                (format!("Update {version} available"), Some("Download & install"), true)
            }
            UpdState::Manual { version, .. } if offered(version) => {
                (format!("Update {version} available"), Some("Download"), true)
            }
            UpdState::Downloading { version, progress } if self.install_requested => {
                (format!("Downloading {version}… {:.0}%", progress * 100.0), None, false)
            }
            UpdState::Ready { version } => (format!("Update {version} is ready"), Some("Restart"), false),
            UpdState::Failed(e) if self.install_requested => (e.clone(), None, true),
            _ => return,
        };
        egui::Panel::bottom("update")
            .frame(Frame::NONE.fill(BG_ELEV).inner_margin(Margin { left: 14, right: 8, top: 7, bottom: 7 }))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(36.0);
                    if matches!(st, UpdState::Downloading { .. }) {
                        w::spinner(ui, 16.0, ACCENT);
                    } else {
                        let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                        let failed = matches!(st, UpdState::Failed(_));
                        icons::paint(ui.painter(), r, if failed { Icon::Alert } else { Icon::Download }, if failed { DANGER_HOVER } else { ACCENT });
                    }
                    ui.label(RichText::new(text).size(12.5));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if dismiss && w::icon_button(ui, Icon::Close, "Dismiss update", 26.0, MUTED).clicked() {
                            self.update_dismissed = true;
                            self.install_requested = false;
                            if let UpdState::Available { version } | UpdState::Manual { version, .. } = &st {
                                self.settings.skipped_version = Some(version.clone());
                                self.settings.save();
                            }
                        }
                        if let Some(b) = button
                            && w::button(ui, Kind::Primary, None, b).clicked()
                        {
                            match &st {
                                UpdState::Available { .. } => {
                                    self.install_requested = true;
                                    self.updater.install(ctx);
                                }
                                UpdState::Ready { .. } => self.apply_ready_update(ctx, true),
                                UpdState::Manual { page, .. } => {
                                    let _ = std::process::Command::new("explorer.exe").arg(page).spawn();
                                }
                                _ => {}
                            }
                        }
                    });
                });
            });
    }

    fn draw_toast(&mut self, ctx: &egui::Context) {
        let Some(t) = &self.toast else { return };
        let age = t.at.elapsed().as_secs_f32();
        let life = if t.error { 6.0 } else { 3.2 };
        if age > life {
            self.toast = None;
            return;
        }
        let alpha = ((life - age) / 0.3).min(age / 0.15).min(1.0);
        let (text, err) = (t.text.clone(), t.error);
        let bottom = if self.job.lock().unwrap().running {
            70.0
        } else {
            18.0
        };
        egui::Area::new(Id::unique("toast"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -bottom))
            .interactable(false)
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                Frame::NONE
                    .fill(BG_ELEV)
                    .stroke(Stroke::new(1.0, if err { DANGER } else { LINE }))
                    .corner_radius(20)
                    .inner_margin(Margin::symmetric(14, 9))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 4],
                        blur: 14,
                        spread: 0,
                        color: Color32::from_black_alpha(140),
                    })
                    .show(ui, |ui| {
                        ui.set_max_width(320.0);
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                            icons::paint(
                                ui.painter(),
                                r,
                                if err { Icon::Alert } else { Icon::Check },
                                if err { DANGER_HOVER } else { OK },
                            );
                            ui.add(egui::Label::new(RichText::new(&text).size(12.5)).wrap());
                        });
                    });
            });
        ctx.request_repaint_after(Duration::from_millis(50));
    }
}

// ── Accounts page ─────────────────────────────────────────────────────────

enum RowAction {
    Launch(String),
    TogglePreferred(String),
    CopyUser(String),
    Edit(String),
    Remove(String),
}

impl App {
    fn accounts_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        ui.add_space(4.0);
        let mfa = self.job.lock().unwrap().mfa.clone();
        if let Some(m) = mfa {
            self.mfa_card(ui, &m);
            ui.add_space(10.0);
        }

        let show_search = self.accounts.len() >= 6;
        let mut enter_launch = false;
        if show_search {
            let r = Frame::NONE
                .fill(BG_INPUT)
                .stroke(Stroke::new(1.0, LINE_SOFT))
                .corner_radius(8)
                .inner_margin(Margin {
                    left: 10,
                    right: 10,
                    top: 2,
                    bottom: 2,
                })
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_min_height(34.0);
                        ui.set_width(ui.available_width());
                        let (ir, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                        icons::paint(ui.painter(), ir, Icon::Search, MUTED);
                        let te = ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .id(Id::unique("search"))
                                .frame(Frame::NONE)
                                .hint_text(RichText::new("Search accounts").color(MUTED))
                                .desired_width(ui.available_width() - 24.0)
                                .align(egui::Align2::LEFT_CENTER),
                        );
                        te.widget_info(|| {
                            WidgetInfo::labeled(Role::TextInput, true, "Search accounts")
                        });
                        if !self.search.is_empty()
                            && w::icon_button(ui, Icon::Close, "Clear search", 22.0, MUTED)
                                .clicked()
                        {
                            self.search.clear();
                        }
                        te
                    })
                    .inner
                })
                .inner;
            enter_launch = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.add_space(8.0);
        }

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("ACCOUNTS · {}", self.accounts.len()))
                    .size(11.0)
                    .color(MUTED)
                    .strong(),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !self.accounts.is_empty() && w::button(ui, Kind::Ghost, Some(Icon::Plus), "Add account").clicked() {
                    self.open_edit(None);
                }
            });
        });
        ui.add_space(2.0);

        if self.accounts.is_empty() {
            self.empty_state(ui);
            return;
        }

        let q = self.search.trim().to_lowercase();
        let visible: Vec<String> = self
            .accounts
            .iter()
            .filter(|a| q.is_empty() || a.to_lowercase().contains(&q))
            .cloned()
            .collect();
        if enter_launch && let Some(first) = visible.first() {
            let first = first.clone();
            self.launch(ctx, &first, false);
        }

        let (running, running_label) = {
            let j = self.job.lock().unwrap();
            (j.running, j.label.clone())
        };
        let mut action: Option<RowAction> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if visible.is_empty() {
                    ui.add_space(30.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("No accounts match your search.").color(MUTED))
                    });
                }
                for acc in &visible {
                    let active = running && acc.eq_ignore_ascii_case(&running_label);
                    if let Some(a) = self.account_card(ui, acc, active) {
                        action = Some(a);
                    }
                    ui.add_space(6.0);
                }
            });

        match action {
            Some(RowAction::Launch(a)) => self.launch(ctx, &a, false),
            Some(RowAction::TogglePreferred(a)) => {
                let set = !self.is_preferred(&a);
                self.set_preferred(set.then(|| a.clone()));
                self.toast(if set {
                    format!("{a} is now your preferred account")
                } else {
                    "Preferred account cleared".into()
                });
            }
            Some(RowAction::CopyUser(a)) => {
                if let Some(c) = creds::get(&a) {
                    match win::copy_to_clipboard(&c.username) {
                        Ok(()) => self.toast(format!("Copied username of {a}")),
                        Err(e) => self.toast_err(format!("Copy failed: {e}")),
                    }
                }
            }
            Some(RowAction::Edit(a)) => self.open_edit(Some(&a)),
            Some(RowAction::Remove(a)) => self.confirm_remove = Some(a),
            None => {}
        }
    }

    fn empty_state(&mut self, ui: &mut Ui) {
        ui.add_space(50.0);
        ui.vertical_centered(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 22.0, BG_CARD);
            icons::paint(ui.painter(), r.shrink(11.0), Icon::Plus, ACCENT);
            ui.add_space(10.0);
            ui.label(
                RichText::new("No accounts yet")
                    .size(15.0)
                    .family(semibold()),
            );
            ui.label(
                RichText::new("Add your Riot accounts to switch between\nthem with one click.")
                    .color(MUTED)
                    .size(12.5),
            );
            ui.add_space(12.0);
            if w::button(ui, Kind::Primary, Some(Icon::Plus), "Add account").clicked() {
                self.open_edit(None);
            }
            ui.add_space(4.0);
            if w::button(ui, Kind::Ghost, Some(Icon::Download), "Import a backup").clicked() {
                self.page = Page::Import(ImportState {
                    path: None,
                    pass: Default::default(),
                    show: false,
                    overwrite: false,
                    error: String::new(),
                });
            }
        });
    }

    fn account_card(&self, ui: &mut Ui, acc: &str, active: bool) -> Option<RowAction> {
        let mut action = None;
        let preferred = self.is_preferred(acc);
        let e = self.meta.get(acc);
        let subtitle = if active {
            self.job.lock().unwrap().status.clone()
        } else {
            match e.last_used_utc {
                Some(t) => format!("{} · {} launches", meta::relative(t), e.launch_count),
                None => "Never launched".to_string(),
            }
        };

        // Hover/press state from last frame (the card's response is only known
        // after its contents are laid out).
        let id = Id::unique(("card", acc));
        let (hovered, pressed) = ui
            .ctx()
            .data(|d| d.get_temp::<(bool, bool)>(id))
            .unwrap_or_default();
        let menu_open = egui::Popup::is_id_open(ui.ctx(), Id::unique(("more", acc)));
        let t = ui
            .ctx()
            .animate_bool_with_time(id, hovered || menu_open, 0.12);
        let fill = if pressed {
            BG_PRESS
        } else {
            BG_CARD.lerp_to_gamma(BG_HOVER, t)
        };
        let stroke = if active {
            Stroke::new(1.0, ACCENT_DIM)
        } else {
            Stroke::new(1.0, LINE_SOFT.lerp_to_gamma(LINE, t))
        };

        // The card's click sense is registered *under* its children, so the
        // star and ⋯ buttons get their own clicks.
        let scope = ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt(("card", acc))
                .sense(Sense::click()),
            |ui| {
                Frame::NONE
                    .fill(fill)
                    .stroke(stroke)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin {
                        left: 12,
                        right: 8,
                        top: 9,
                        bottom: 9,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let row = ui.horizontal(|ui| {
                            ui.set_min_height(36.0);
                            // Reserve the avatar's column; it's painted once the
                            // row has its final height (see below).
                            let (slot, _) = ui.allocate_exact_size(vec2(36.0, 0.0), Sense::hover());
                            ui.add_space(4.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    ui.label(
                                        RichText::new(acc)
                                            .family(semibold())
                                            .size(14.5)
                                            .color(TEXT),
                                    );

                                });
                                let col = if active { ACCENT } else { MUTED };
                                ui.add(
                                    egui::Label::new(RichText::new(subtitle).size(11.5).color(col))
                                        .truncate(),
                                );
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                let more = w::icon_button(
                                    ui,
                                    Icon::More,
                                    &format!("More options for {acc}"),
                                    30.0,
                                    MUTED,
                                );
                                egui::Popup::menu(&more)
                                    .id(Id::unique(("more", acc)))
                                    .show(|ui| {
                                        ui.set_min_width(170.0);
                                        menu_items(ui, acc, preferred, &mut action);
                                    });
                                if hovered || preferred || menu_open {
                                    let (icon, name) = if preferred {
                                        (Icon::StarFilled, format!("Unset {acc} as preferred"))
                                    } else {
                                        (Icon::Star, format!("Set {acc} as preferred"))
                                    };
                                    if w::icon_button(
                                        ui,
                                        icon,
                                        &name,
                                        30.0,
                                        if preferred { ACCENT } else { MUTED },
                                    )
                                    .clicked()
                                    {
                                        action = Some(RowAction::TogglePreferred(acc.to_string()));
                                    }
                                }
                                if active {
                                    w::spinner(ui, 16.0, ACCENT);
                                } else if t > 0.01 {
                                    let (r, _) =
                                        ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                                    ui.painter().circle_filled(
                                        r.center(),
                                        13.0,
                                        ACCENT.gamma_multiply(t),
                                    );
                                    icons::paint(
                                        ui.painter(),
                                        r.shrink(8.0),
                                        Icon::Play,
                                        BG_DEEP.gamma_multiply(t),
                                    );
                                }
                            });
                            slot
                        });
                        // Centred on the row's final height (the two-line name
                        // block makes it taller after the avatar was placed).
                        let c = egui::pos2(row.inner.center().x, row.response.rect.center().y);
                        w::paint_avatar(ui.painter(), egui::Rect::from_center_size(c, vec2(36.0, 36.0)), acc);
                    });
            },
        );
        let resp = scope.response;
        ui.ctx().data_mut(|d| {
            d.insert_temp(
                id,
                (resp.contains_pointer(), resp.is_pointer_button_down_on()),
            )
        });
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Log in as {acc}")));
        if resp.clicked() && action.is_none() {
            action = Some(RowAction::Launch(acc.to_string()));
        }
        resp.context_menu(|ui| {
            ui.set_min_width(170.0);
            menu_items(ui, acc, preferred, &mut action);
        });
        action
    }

    fn mfa_card(&mut self, ui: &mut Ui, m: &worker::MfaAsk) {
        Frame::NONE
            .fill(BG_CARD)
            .stroke(Stroke::new(1.5, ACCENT))
            .corner_radius(10)
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                    icons::paint(ui.painter(), r, Icon::Shield, ACCENT);
                    ui.label(
                        RichText::new("Verification code")
                            .family(semibold())
                            .size(15.0)
                            .color(TEXT),
                    );
                });
                let to = m
                    .email
                    .as_deref()
                    .map(|e| format!("Riot emailed a 6-digit code to {e}."))
                    .unwrap_or_else(|| "Riot sent you a verification code.".into());
                ui.label(RichText::new(to).size(12.0).color(MUTED));
                if m.retry {
                    ui.label(
                        RichText::new("That code wasn't accepted — check it and try again.")
                            .color(DANGER_HOVER)
                            .size(12.0),
                    );
                }
                ui.add_space(6.0);
                let mut submit = false;
                ui.horizontal(|ui| {
                    let r = Frame::NONE
                        .fill(BG_INPUT)
                        .stroke(Stroke::new(1.5, ACCENT_DIM))
                        .corner_radius(8)
                        .inner_margin(Margin::symmetric(12, 0))
                        .show(ui, |ui| {
                            ui.set_height(36.0);
                            let te = ui.add(
                                egui::TextEdit::singleline(&mut self.mfa_input)
                                    .id(Id::unique("mfa"))
                                    .frame(Frame::NONE)
                                    .hint_text(RichText::new("000000").color(LINE))
                                    .desired_width(110.0)
                                    .align(egui::Align2::CENTER_CENTER)
                                    .font(egui::FontId::monospace(20.0))
                                    .char_limit(8),
                            );
                            te.widget_info(|| {
                                WidgetInfo::labeled(Role::TextInput, true, "Verification code")
                            });
                            te
                        })
                        .inner;
                    if self.mfa_focus {
                        r.request_focus();
                        self.mfa_focus = false;
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        submit = true;
                    }
                    let clean: String = self
                        .mfa_input
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric())
                        .collect();
                    // Auto-submit once a full code is typed or pasted (once per code).
                    if clean.len() == 6 && clean != self.mfa_last_submitted {
                        submit = true;
                    }
                    ui.add_enabled_ui(clean.len() >= 6, |ui| {
                        if w::button(ui, Kind::Primary, None, "Verify").clicked() {
                            submit = true;
                        }
                    });
                });
                ui.label(
                    RichText::new("You can also type it straight into the Riot Client.")
                        .size(11.0)
                        .color(MUTED),
                );
                if submit {
                    let clean: String = self
                        .mfa_input
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric())
                        .collect();
                    if !clean.is_empty() {
                        self.mfa_last_submitted = clean.clone();
                        self.job.lock().unwrap().mfa_code = Some(clean);
                    }
                }
            });
    }
}

fn menu_items(ui: &mut Ui, acc: &str, preferred: bool, action: &mut Option<RowAction>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    if w::menu_item(ui, Icon::Play, "Log in", TEXT).clicked() {
        ui.close();
        *action = Some(RowAction::Launch(acc.into()));
    }
    if w::menu_item(ui, Icon::Copy, "Copy username", TEXT).clicked() {
        ui.close();
        *action = Some(RowAction::CopyUser(acc.into()));
    }
    let (icon, text) = if preferred { (Icon::Star, "Unset preferred") } else { (Icon::StarFilled, "Set as preferred") };
    if w::menu_item(ui, icon, text, TEXT).clicked() {
        ui.close();
        *action = Some(RowAction::TogglePreferred(acc.into()));
    }
    if w::menu_item(ui, Icon::Pencil, "Edit", TEXT).clicked() {
        ui.close();
        *action = Some(RowAction::Edit(acc.into()));
    }
    ui.add_space(3.0);
    w::divider(ui);
    ui.add_space(3.0);
    if w::menu_item(ui, Icon::Trash, "Remove", DANGER_HOVER).clicked() {
        ui.close();
        *action = Some(RowAction::Remove(acc.into()));
    }
}

// ── Edit page ─────────────────────────────────────────────────────────────

impl App {
    fn edit_page(&mut self, ui: &mut Ui) {
        let Page::Edit(mut s) = std::mem::replace(&mut self.page, Page::Accounts) else {
            return;
        };
        let editing = s.original.is_some();
        let mut done = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(6.0);
            ui.label(
                RichText::new(if editing {
                    "Change the label, username or password. Leave the password empty to keep the current one."
                } else {
                    "Saved in Windows Credential Manager, encrypted for your Windows account."
                })
                .size(12.0)
                .color(MUTED),
            );
            ui.add_space(10.0);
            let focus = std::mem::take(&mut s.focus_once);
            let f1 = Field::new("Name in League Login").hint("e.g. Main or Smurf").focus(focus).show(ui, &mut s.label);
            ui.add_space(6.0);
            let f2 = Field::new("Riot username").hint("Riot ID sign-in name").show(ui, &mut s.username);
            ui.add_space(6.0);
            let hint = if editing { "Unchanged" } else { "" };
            let mut show = s.show_password;
            let pw = Field::new("Password").hint(hint).password(&mut show).show(ui, &mut s.password);
            s.show_password = show;
            if f1.changed() || f2.changed() || pw.changed() {
                s.error.clear();
            }
            if !s.error.is_empty() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                    icons::paint(ui.painter(), r, Icon::Alert, DANGER_HOVER);
                    ui.label(RichText::new(&s.error).color(DANGER_HOVER).size(12.0));
                });
            }
            ui.add_space(14.0);
            let enter = (f1.lost_focus() || f2.lost_focus() || pw.lost_focus()) && ui.input(|i| i.key_pressed(Key::Enter));
            ui.horizontal(|ui| {
                if w::button(ui, Kind::Primary, Some(Icon::Check), if editing { "Save changes" } else { "Add account" }).clicked() || enter {
                    match self.save_account(&s) {
                        Ok(()) => done = true,
                        Err(e) => s.error = e,
                    }
                }
                if w::button(ui, Kind::Secondary, None, "Cancel").clicked() {
                    done = true;
                }
            });
            if let Some(orig) = s.original.clone() {
                ui.add_space(24.0);
                w::divider(ui);
                ui.add_space(8.0);
                if w::button(ui, Kind::DangerGhost, Some(Icon::Trash), "Remove account").clicked() {
                    self.confirm_remove = Some(orig);
                }
            }
        });
        if !done && matches!(self.page, Page::Accounts) {
            self.page = Page::Edit(s);
        }
    }

    fn save_account(&mut self, s: &EditState) -> Result<(), String> {
        let label = s.label.trim();
        let user = s.username.trim();
        if label.is_empty() {
            return Err("Give the account a name.".into());
        }
        if user.is_empty() {
            return Err("Enter the Riot username.".into());
        }
        if label.contains(['"', '\\']) {
            return Err("The name can't contain quotes or backslashes.".into());
        }
        let renamed = s
            .original
            .as_deref()
            .is_some_and(|o| !o.eq_ignore_ascii_case(label));
        if (s.original.is_none() || renamed) && creds::exists(label) {
            return Err(format!("An account named '{label}' already exists."));
        }
        let password: Zeroizing<String> = if s.password.is_empty() {
            match s.original.as_deref().and_then(creds::get) {
                Some(c) => c.password.clone(),
                None => return Err("Enter the password.".into()),
            }
        } else {
            s.password.clone()
        };
        creds::save(label, user, &password).map_err(|e| e.to_string())?;
        if renamed && let Some(o) = &s.original {
            let _ = creds::delete(o);
            self.meta.rename(o, label);
            if self.is_preferred(o) {
                self.settings.preferred_account = Some(label.to_string());
                self.settings.save();
                if self.settings.start_at_startup {
                    self.settings.apply_startup();
                }
            }
        }
        self.refresh_accounts();
        self.toast(if s.original.is_some() {
            format!("Saved {label}")
        } else {
            format!("Added {label}")
        });
        Ok(())
    }

    fn remove_modal(&mut self, ctx: &egui::Context) {
        let Some(acc) = self.confirm_remove.clone() else {
            return;
        };
        let mut close = false;
        let r = egui::Modal::new(Id::unique("remove"))
            .frame(
                Frame::NONE
                    .fill(BG_CARD)
                    .stroke(Stroke::new(1.0, LINE))
                    .corner_radius(12)
                    .inner_margin(Margin::same(18)),
            )
            .backdrop_color(Color32::from_black_alpha(170))
            .show(ctx, |ui| {
                ui.set_width(290.0);
                ui.label(
                    RichText::new(format!("Remove {acc}?"))
                        .family(semibold())
                        .size(15.0),
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new(
                        "Its saved password is deleted from this PC. This can't be undone.",
                    )
                    .size(12.5)
                    .color(MUTED),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if w::button(ui, Kind::Danger, Some(Icon::Trash), "Remove").clicked() {
                        let _ = creds::delete(&acc);
                        self.meta.remove(&acc);
                        if self.is_preferred(&acc) {
                            self.set_preferred(None);
                        }
                        self.refresh_accounts();
                        self.page = Page::Accounts;
                        self.toast(format!("Removed {acc}"));
                        close = true;
                    }
                    if w::button(ui, Kind::Secondary, None, "Cancel").clicked() {
                        close = true;
                    }
                });
            });
        if close || r.should_close() {
            self.confirm_remove = None;
        }
    }
}

// ── Settings page ─────────────────────────────────────────────────────────

impl App {
    fn settings_page(&mut self, ui: &mut Ui) {
        let before = self.settings.clone();
        let mut open: Option<Page> = None;
        let upd = self.updater.clone();
        let mut check_now = false;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let pref = self.settings.preferred_account.clone();
                let s = &mut self.settings;
                w::group(ui, "STARTUP", |ui| {
                    w::setting_row(
                        ui,
                        &mut s.start_at_startup,
                        "Start with Windows",
                        "Runs quietly in the tray when you sign in.",
                    );
                    w::divider(ui);
                    w::setting_row(
                        ui,
                        &mut s.start_minimized,
                        "Start in the tray",
                        "Don't show the window when the app starts.",
                    );
                    w::divider(ui);
                    let desc = match &pref {
                        Some(p) => format!("Logs into ★ {p} when Windows starts."),
                        None => "Star an account first to choose which one.".to_string(),
                    };
                    ui.add_enabled_ui(s.start_at_startup && pref.is_some(), |ui| {
                        w::setting_row(ui, &mut s.auto_login_on_boot, "Log in on startup", &desc);
                    });
                });
                w::group(ui, "LOGIN", |ui| {
                    w::setting_row(
                        ui,
                        &mut s.auto_play,
                        "Launch League after login",
                        "Starts the game client right after signing in.",
                    );
                    w::divider(ui);
                    w::setting_row(
                        ui,
                        &mut s.remember_device,
                        "Remember this PC on 2FA",
                        "Ticks Riot's \"remember this app for 30 days\".",
                    );
                    w::divider(ui);
                    w::setting_row(
                        ui,
                        &mut s.fast_switch,
                        "Fast account switching",
                        "Reuses an open Riot Client instead of restarting it. Quicker, but Riot can occasionally get stuck. Off: always closes Riot and League first.",
                    );
                });
                w::group(ui, "WINDOW", |ui| {
                    w::setting_row(
                        ui,
                        &mut s.minimize_on_close,
                        "Close to tray",
                        "The close button hides the window instead of exiting.",
                    );
                });
                w::group(ui, "UPDATES", |ui| {
                    w::setting_row(
                        ui,
                        &mut s.auto_update_check,
                        "Check for updates",
                        "Looks for a new version once a day and offers it to you.",
                    );
                    w::divider(ui);
                    ui.add_enabled_ui(s.auto_update_check, |ui| {
                        w::setting_row(
                            ui,
                            &mut s.auto_install_updates,
                            "Install updates automatically",
                            "Downloads signed updates in the background and switches over while the app is in the tray.",
                        );
                    });
                    w::divider(ui);
                    ui.horizontal(|ui| {
                        ui.set_min_height(40.0);
                        let status = match upd.get() {
                            UpdState::Idle => format!("Version {}", env!("CARGO_PKG_VERSION")),
                            UpdState::Checking => "Checking…".into(),
                            UpdState::UpToDate => format!("Up to date ({})", env!("CARGO_PKG_VERSION")),
                            UpdState::Downloading { version, progress } => {
                                format!("Downloading {version}… {:.0}%", progress * 100.0)
                            }
                            UpdState::Ready { version } => format!("{version} ready — restart to finish"),
                            UpdState::Manual { version, .. } => format!("{version} available on GitHub"),
                            UpdState::Available { version } => format!("{version} available"),
                            UpdState::Failed(e) => e,
                        };
                        ui.add(egui::Label::new(RichText::new(status).size(12.5).color(MUTED)).truncate());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_enabled_ui(!upd.busy(), |ui| {
                                if w::button(ui, Kind::Secondary, None, "Check now").clicked() {
                                    check_now = true;
                                }
                            });
                        });
                    });
                });
                w::group(ui, "BACKUP", |ui| {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Move your accounts to another PC in a passphrase-encrypted file.",
                        )
                        .size(12.0)
                        .color(MUTED),
                    );
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if w::button(ui, Kind::Secondary, Some(Icon::Upload), "Export").clicked() {
                            open = Some(self.export_page());
                        }
                        if w::button(ui, Kind::Secondary, Some(Icon::Download), "Import").clicked()
                        {
                            open = Some(Page::Import(ImportState {
                                path: None,
                                pass: Default::default(),
                                show: false,
                                overwrite: false,
                                error: String::new(),
                            }));
                        }
                    });
                    ui.add_space(8.0);
                });
                w::group(ui, "ABOUT", |ui| {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("League Login {}", env!("CARGO_PKG_VERSION")))
                                .size(13.0),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if w::button(ui, Kind::Ghost, Some(Icon::Doc), "Open log").clicked() {
                                let _ = std::process::Command::new("notepad.exe")
                                    .arg(leaguelogin::paths::log_path())
                                    .spawn();
                            }
                        });
                    });
                    let rc = self
                        .riot_path
                        .clone()
                        .unwrap_or_else(|| "Riot Client not found".into());
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Riot Client: {rc}"))
                                .size(11.0)
                                .color(MUTED),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                });
                ui.add_space(12.0);
            });

        let s = &self.settings;
        if s.start_at_startup != before.start_at_startup
            || s.auto_login_on_boot != before.auto_login_on_boot
        {
            s.apply_startup();
        }
        if format!("{s:?}") != format!("{before:?}") {
            s.save();
        }
        if check_now {
            // A manual check offers the update again even if it was skipped.
            self.update_dismissed = false;
            self.settings.skipped_version = None;
            self.settings.last_update_check_utc = Some(chrono::Utc::now());
            self.settings.save();
            self.updater.check(ui.ctx(), self.settings.auto_install_updates);
        }
        if let Some(p) = open {
            self.page = p;
        }
    }

    // ── Export / import ────────────────────────────────────────────────

    fn export_page_ui(&mut self, ui: &mut Ui) {
        let Page::Export(mut s) = std::mem::replace(&mut self.page, Page::Settings) else {
            return;
        };
        let mut done = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(6.0);
            ui.label(RichText::new("Encrypted with a passphrase you choose (Argon2id + XChaCha20-Poly1305). Without it the file can't be opened, so don't lose it.").size(12.0).color(MUTED));
            w::group(ui, "ACCOUNTS", |ui| {
                let all = s.selected.iter().all(|(_, on)| *on);
                ui.horizontal(|ui| {
                    let n = s.selected.iter().filter(|(_, on)| *on).count();
                    ui.label(RichText::new(format!("{n} of {} selected", s.selected.len())).size(12.0).color(MUTED));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.link(RichText::new(if all { "Select none" } else { "Select all" }).size(12.0)).clicked() {
                            for (_, on) in &mut s.selected {
                                *on = !all;
                            }
                        }
                    });
                });
                egui::ScrollArea::vertical().id_salt("exp").max_height(124.0).show(ui, |ui| {
                    for (a, on) in &mut s.selected {
                        ui.horizontal(|ui| {
                            ui.set_min_height(30.0);
                            w::avatar(ui, a, 22.0);
                            ui.label(RichText::new(a.as_str()).size(13.0));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                w::toggle(ui, on, &format!("Include {a}"));
                            });
                        });
                    }
                });
            });
            ui.add_space(10.0);
            let mut show = s.show;
            Field::new("Passphrase").hint(&format!("At least {} characters", backup::MIN_PASSPHRASE_LEN)).password(&mut show).show(ui, &mut s.pass1);
            ui.add_space(6.0);
            let (score, txt) = strength(&s.pass1);
            if !s.pass1.is_empty() {
                w::strength_meter(ui, score, txt);
                ui.add_space(4.0);
            }
            let mismatch = !s.pass2.is_empty() && *s.pass1 != *s.pass2;
            Field::new("Repeat passphrase").password(&mut show).error(mismatch).show(ui, &mut s.pass2);
            s.show = show;
            if mismatch {
                ui.label(RichText::new("Passphrases don't match.").size(12.0).color(DANGER_HOVER));
            }
            if !s.error.is_empty() {
                ui.label(RichText::new(&s.error).color(DANGER_HOVER).size(12.0));
            }
            ui.add_space(12.0);
            let chosen: Vec<String> = s.selected.iter().filter(|(_, on)| *on).map(|(a, _)| a.clone()).collect();
            let ready = !chosen.is_empty() && *s.pass1 == *s.pass2 && s.pass1.chars().count() >= backup::MIN_PASSPHRASE_LEN;
            ui.horizontal(|ui| {
                ui.add_enabled_ui(ready, |ui| {
                    if w::button(ui, Kind::Primary, Some(Icon::Upload), "Export…").clicked() {
                        let target = test_path("LEAGUELOGIN_TEST_SAVE").or_else(|| {
                            rfd::FileDialog::new()
                                .add_filter("League Login backup", &["llbackup"])
                                .set_file_name("league-accounts.llbackup")
                                .save_file()
                        });
                        if let Some(path) = target {
                            let mut payload = backup::collect(Some(&chosen));
                            payload.preferred = self.settings.preferred_account.clone();
                            match backup::encrypt(&payload, &s.pass1).and_then(|t| std::fs::write(&path, t).map_err(Into::into)) {
                                Ok(()) => {
                                    logf!("Exported {} account(s).", payload.accounts.len());
                                    self.toast(format!("Exported {} account(s) to {}", payload.accounts.len(), path.file_name().unwrap_or_default().to_string_lossy()));
                                    done = true;
                                }
                                Err(e) => s.error = e.to_string(),
                            }
                        }
                    }
                });
                if w::button(ui, Kind::Secondary, None, "Cancel").clicked() {
                    done = true;
                }
            });
        });
        if !done && matches!(self.page, Page::Settings) {
            self.page = Page::Export(s);
        }
    }

    fn import_page_ui(&mut self, ui: &mut Ui) {
        let Page::Import(mut s) = std::mem::replace(&mut self.page, Page::Settings) else {
            return;
        };
        let mut done = false;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Restore accounts from a .llbackup file made with Export.")
                        .size(12.0)
                        .color(MUTED),
                );
                ui.add_space(10.0);
                // File picker card.
                let card = Frame::NONE
                    .fill(BG_CARD)
                    .stroke(Stroke::new(
                        1.0,
                        if s.path.is_some() { ACCENT_DIM } else { LINE },
                    ))
                    .corner_radius(10)
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                            icons::paint(
                                ui.painter(),
                                r,
                                Icon::Doc,
                                if s.path.is_some() { ACCENT } else { MUTED },
                            );
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                match &s.path {
                                    Some(p) => {
                                        ui.label(
                                            RichText::new(
                                                p.file_name().unwrap_or_default().to_string_lossy(),
                                            )
                                            .family(semibold())
                                            .size(13.0),
                                        );
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(
                                                    p.parent()
                                                        .map(|d| d.display().to_string())
                                                        .unwrap_or_default(),
                                                )
                                                .size(11.0)
                                                .color(MUTED),
                                            )
                                            .truncate(),
                                        );
                                    }
                                    None => {
                                        ui.label(
                                            RichText::new("Choose a backup file")
                                                .family(semibold())
                                                .size(13.0),
                                        );
                                        ui.label(
                                            RichText::new("Click to browse")
                                                .size(11.0)
                                                .color(MUTED),
                                        );
                                    }
                                }
                            });
                        });
                    });
                let pick = ui.interact(card.response.rect, Id::unique("pick"), Sense::click());
                pick.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Choose backup file"));
                if pick.clicked()
                    && let Some(p) = test_path("LEAGUELOGIN_TEST_OPEN").or_else(|| {
                        rfd::FileDialog::new()
                            .add_filter("League Login backup", &["llbackup"])
                            .set_title("Import accounts")
                            .pick_file()
                    })
                {
                    s.path = Some(p);
                    s.error.clear();
                }
                ui.add_space(10.0);
                let mut show = s.show;
                let te = Field::new("Backup passphrase")
                    .password(&mut show)
                    .show(ui, &mut s.pass);
                s.show = show;
                ui.add_space(4.0);
                w::setting_row(
                    ui,
                    &mut s.overwrite,
                    "Replace existing accounts",
                    "Otherwise accounts with the same name are skipped.",
                );
                if !s.error.is_empty() {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                        icons::paint(ui.painter(), r, Icon::Alert, DANGER_HOVER);
                        ui.label(RichText::new(&s.error).color(DANGER_HOVER).size(12.0));
                    });
                }
                ui.add_space(12.0);
                let enter = te.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(s.path.is_some() && !s.pass.is_empty(), |ui| {
                        if w::button(ui, Kind::Primary, Some(Icon::Download), "Import").clicked()
                            || (enter && s.path.is_some())
                        {
                            match self.do_import(&s) {
                                Ok(msg) => {
                                    self.toast(msg);
                                    done = true;
                                }
                                Err(e) => s.error = e,
                            }
                        }
                    });
                    if w::button(ui, Kind::Secondary, None, "Cancel").clicked() {
                        done = true;
                    }
                });
            });
        if done {
            self.page = Page::Accounts;
        } else if matches!(self.page, Page::Settings) {
            self.page = Page::Import(s);
        }
    }

    fn do_import(&mut self, s: &ImportState) -> Result<String, String> {
        let path = s.path.as_ref().ok_or("Choose a file first.")?;
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let payload = backup::decrypt(&text, &s.pass).map_err(|e| {
            let m = e.to_string();
            if m.contains("passphrase") {
                "Wrong passphrase, or the file was changed.".to_string()
            } else {
                m
            }
        })?;
        let conflict = if s.overwrite {
            backup::Conflict::Overwrite
        } else {
            backup::Conflict::Skip
        };
        let r = backup::apply(&payload, conflict).map_err(|e| e.to_string())?;
        if self.settings.preferred_account.is_none()
            && let Some(p) = payload.preferred.clone()
            && creds::exists(&p)
        {
            self.settings.preferred_account = Some(p);
            self.settings.save();
        }
        self.refresh_accounts();
        logf!(
            "Imported {} added, {} overwritten, {} skipped.",
            r.added.len(),
            r.overwritten.len(),
            r.skipped.len()
        );
        let mut msg = format!(
            "Imported {} account(s)",
            r.added.len() + r.overwritten.len()
        );
        if !r.skipped.is_empty() {
            msg.push_str(&format!(", skipped {} that already exist", r.skipped.len()));
        }
        Ok(msg)
    }
}

/// Test mode only: a fixed path instead of a file dialog (dialogs can't be
/// driven by the UI tests).
fn test_path(var: &str) -> Option<std::path::PathBuf> {
    leaguelogin::paths::test_mode().then(|| std::env::var_os(var)).flatten().map(Into::into)
}

/// Passphrase feedback: (segments 0..4, text).
fn strength(p: &str) -> (usize, &'static str) {
    let n = p.chars().count();
    let classes = [
        p.chars().any(|c| c.is_lowercase()),
        p.chars().any(|c| c.is_uppercase()),
        p.chars().any(|c| c.is_ascii_digit()),
        p.chars().any(|c| !c.is_alphanumeric()),
    ]
    .iter()
    .filter(|b| **b)
    .count();
    if n < backup::MIN_PASSPHRASE_LEN {
        (1, "Too short")
    } else if n >= 20 || (n >= 14 && classes >= 3) {
        (4, "Strong")
    } else if n >= 14 || classes >= 3 {
        (3, "Good")
    } else {
        (2, "OK — a few random words make it stronger")
    }
}

/// Anti-aliased filled circle for tray menu items (Windows scales it to the
/// menu's icon size).
fn dot_icon(c: Color32) -> tray_icon::menu::Icon {
    const N: u32 = 32;
    let (r0, inner) = (N as f32 / 2.0, N as f32 * 0.34);
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N {
        for x in 0..N {
            let d = ((x as f32 + 0.5 - r0).powi(2) + (y as f32 + 0.5 - r0).powi(2)).sqrt();
            let a = (inner + 0.5 - d).clamp(0.0, 1.0);
            rgba.extend_from_slice(&[c.r(), c.g(), c.b(), (a * 255.0) as u8]);
        }
    }
    tray_icon::menu::Icon::from_rgba(rgba, N, N).expect("valid icon size")
}
