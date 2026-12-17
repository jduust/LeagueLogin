//! The installer window ("LeagueLogin-Setup.exe") and the uninstall prompts.
//! The work itself is in `leaguelogin::install`.

use std::sync::{Arc, Mutex};

use eframe::egui::{self, Align, Frame, Id, Layout, Margin, RichText, Sense, Ui, vec2};
use leaguelogin::install::{self, Legacy, Options};
use leaguelogin::{logf, paths};

use crate::icons::{self, Icon};
use crate::theme::*;
use crate::widgets::{self as w, Kind};

#[derive(Clone)]
enum State {
    Ready,
    Working(String),
    Failed(String),
    Done,
}

struct Setup {
    state: Arc<Mutex<State>>,
    opts: Options,
    legacy: Option<Legacy>,
    existing: Option<String>,
    logo: Option<egui::TextureHandle>,
    hwnd: Option<windows::Win32::Foundation::HWND>,
    frames: u32,
}

pub fn run() {
    logf!("Setup {} started.", env!("CARGO_PKG_VERSION"));
    let legacy = install::legacy_install();
    let existing = install::installed_version();
    let height = if legacy.is_some() || existing.is_some() { 540.0 } else { 470.0 };
    let mut vp = egui::ViewportBuilder::default()
        .with_title("League Login Setup")
        .with_inner_size([400.0, height])
        .with_resizable(false)
        .with_decorations(false);
    if let Some(icon) = crate::load_icon() {
        vp = vp.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions { viewport: vp, centered: true, ..Default::default() };
    let _ = eframe::run_native(
        "League Login Setup",
        options,
        Box::new(move |cc| {
            let hwnd = apply_style(cc);
            let logo = crate::load_icon().map(|i| {
                let img = egui::ColorImage::from_rgba_unmultiplied([i.width as usize, i.height as usize], &i.rgba);
                cc.egui_ctx.load_texture("logo", img, egui::TextureOptions::LINEAR)
            });
            Ok(Box::new(Setup {
                state: Arc::new(Mutex::new(State::Ready)),
                // Fresh installs default to the 1.x installer's choices.
                opts: Options {
                    start_with_windows: true,
                    // Replacing an install keeps its choice; fresh installs default on.
                    desktop_shortcut: (existing.is_none() && legacy.is_none()) || install::desktop_shortcut_exists(),
                },
                legacy,
                existing,
                logo,
                hwnd,
                frames: 0,
            }))
        }),
    );
}

fn apply_style(cc: &eframe::CreationContext) -> Option<windows::Win32::Foundation::HWND> {
    crate::theme::apply(&cc.egui_ctx);
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(h) = cc.window_handle()
        && let RawWindowHandle::Win32(h) = h.as_raw()
    {
        let hwnd = windows::Win32::Foundation::HWND(h.hwnd.get() as *mut _);
        leaguelogin::win::style_window(hwnd);
        return Some(hwnd);
    }
    None
}


impl Setup {
    fn start(&self, ctx: &egui::Context) {
        let state = self.state.clone();
        let opts = self.opts.clone();
        let legacy = self.legacy.clone();
        let ctx = ctx.clone();
        *state.lock().unwrap() = State::Working("Preparing…".into());
        std::thread::spawn(move || {
            let set = |s: State| {
                *state.lock().unwrap() = s;
                ctx.request_repaint();
            };
            let r = (|| -> anyhow::Result<()> {
                if let Some(l) = &legacy {
                    set(State::Working(format!("Removing League Login {} (all users)…", l.version)));
                    install::remove_legacy(l)?;
                }
                set(State::Working("Installing…".into()));
                install::install(&opts)?;
                set(State::Working("Starting League Login…".into()));
                install::launch_installed()?;
                Ok(())
            })();
            match r {
                Ok(()) => set(State::Done),
                Err(e) => {
                    logf!("Setup failed: {e:#}");
                    set(State::Failed(format!("{e:#}")));
                }
            }
        });
    }

    fn title_bar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        egui::Panel::top("title")
            .exact_size(44.0)
            .frame(Frame::NONE.fill(BG_DEEP).inner_margin(Margin { left: 12, right: 4, top: 4, bottom: 0 }))
            .show(ui, |ui| {
                let bar = ui.interact(ui.max_rect(), Id::unique("drag"), Sense::click_and_drag());
                if bar.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                ui.horizontal_centered(|ui| {
                    if let Some(logo) = &self.logo {
                        ui.add(egui::Image::new(logo).fit_to_exact_size(vec2(20.0, 20.0)));
                    }
                    ui.label(RichText::new("League Login Setup").family(semibold()).size(14.0).color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let busy = matches!(*self.state.lock().unwrap(), State::Working(_));
                        ui.add_enabled_ui(!busy, |ui| {
                            if w::chrome_button(ui, Icon::Close, "Close", true).clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        });
                    });
                });
            });
    }

    fn note(ui: &mut Ui, icon: Icon, color: egui::Color32, text: &str) {
        Frame::NONE
            .fill(BG_ELEV)
            .corner_radius(10)
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                    icons::paint(ui.painter(), r, icon, color);
                    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(TEXT)).wrap());
                });
            });
    }

    fn body(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let state = self.state.lock().unwrap().clone();
        let version = env!("CARGO_PKG_VERSION");
        ui.add_space(10.0);
        ui.vertical_centered(|ui| {
            if let Some(logo) = &self.logo {
                ui.add(egui::Image::new(logo).fit_to_exact_size(vec2(56.0, 56.0)));
            }
            ui.add_space(6.0);
            ui.label(RichText::new(format!("League Login {version}")).family(semibold()).size(20.0).color(TEXT));
            ui.label(RichText::new("Switch League of Legends accounts in one click.").size(12.5).color(MUTED));
        });
        ui.add_space(10.0);

        let working = matches!(state, State::Working(_) | State::Done);
        ui.add_enabled_ui(!working, |ui| {
            w::group(ui, "OPTIONS", |ui| {
                w::setting_row(ui, &mut self.opts.start_with_windows, "Start with Windows", "Runs quietly in the tray when you sign in.");
                w::divider(ui);
                w::setting_row(ui, &mut self.opts.desktop_shortcut, "Desktop shortcut", "A Start menu shortcut is always added.");
            });
        });
        ui.add_space(8.0);
        if let Some(l) = &self.legacy {
            Self::note(
                ui,
                Icon::Shield,
                ACCENT,
                &format!(
                    "Replaces League Login {} (installed for all users). Windows asks for permission once. Your accounts and settings are kept.",
                    l.version
                ),
            );
        } else if let Some(v) = &self.existing {
            Self::note(ui, Icon::Check, OK, &format!("League Login {v} is installed. Installing again updates it and keeps your accounts."));
        }

        // Action, then where it goes.
        ui.add_space(16.0);
        ui.vertical_centered(|ui| {
            match &state {
                State::Ready | State::Failed(_) => {
                    let label = match (&state, &self.existing) {
                        (State::Failed(_), _) => "Try again",
                        (_, Some(_)) => "Reinstall",
                        _ => "Install",
                    };
                    if w::button(ui, Kind::Primary, Some(Icon::Download), label).clicked()
                        || ctx.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        self.start(ctx);
                    }
                    if let State::Failed(e) = &state {
                        ui.add_space(6.0);
                        ui.add(egui::Label::new(RichText::new(e).size(12.0).color(DANGER_HOVER)).wrap());
                    }
                }
                State::Working(s) => {
                    ui.horizontal(|ui| {
                        let width = 16.0 + 8.0 + ui.painter().layout_no_wrap(s.clone(), egui::FontId::proportional(13.0), TEXT).size().x;
                        ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
                        w::spinner(ui, 16.0, ACCENT);
                        ui.label(RichText::new(s).size(13.0).color(TEXT));
                    });
                }
                State::Done => {
                    ui.label(RichText::new("Installed.").size(13.0).color(OK));
                }
            }
            ui.add_space(10.0);
            ui.label(
                RichText::new(format!("Installs for your Windows user only, no admin rights needed.\n{}", tidy(&install::install_dir())))
                    .size(11.0)
                    .color(MUTED),
            );
        });
    }
}

/// `%LocalAppData%\…` reads better than the full user path.
fn tidy(p: &std::path::Path) -> String {
    let s = p.display().to_string();
    match std::env::var("LOCALAPPDATA") {
        Ok(l) if !paths::test_mode() && s.starts_with(&l) => format!("%LocalAppData%{}", &s[l.len()..]),
        _ => s,
    }
}

impl eframe::App for Setup {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Come to the front once shown (a launch from another program, e.g.
        // a browser's download list, may otherwise open behind it).
        self.frames += 1;
        if self.frames == 2
            && let Some(h) = self.hwnd
        {
            leaguelogin::win::show_and_focus(h);
        }
        if self.frames < 3 {
            ctx.request_repaint();
        }
        if matches!(*self.state.lock().unwrap(), State::Done) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if matches!(*self.state.lock().unwrap(), State::Working(_)) {
            ctx.request_repaint_after(std::time::Duration::from_millis(33));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.title_bar(ui, &ctx);
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG_DEEP).inner_margin(Margin { left: 18, right: 18, top: 4, bottom: 16 }))
            .show(ui, |ui| self.body(ui, &ctx));
    }
}

// ── Uninstall (from Apps & Features) ──────────────────────────────────────

pub fn run_uninstall() {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDNO, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_YESNO, MB_YESNOCANCEL, MessageBoxW,
    };
    use windows::core::HSTRING;
    let ask = |text: &str, flags| unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from("League Login"), flags) };

    // Tests answer through an env var instead of dialogs.
    let test = paths::test_mode().then(|| std::env::var("LEAGUELOGIN_TEST_UNINSTALL").unwrap_or_default());
    let remove_data = match test.as_deref() {
        Some("remove") => true,
        Some(_) => false,
        None => match ask(
            "Uninstall League Login?\n\nKeep your saved accounts and settings in case you reinstall later?\n\n\
             Yes: uninstall, keep accounts\nNo: uninstall and delete saved accounts and settings",
            MB_YESNOCANCEL | MB_ICONQUESTION,
        ) {
            IDYES => false,
            IDNO => {
                if ask(
                    "Delete all saved accounts and passwords from this PC?\n\nThis can't be undone.",
                    MB_YESNO | MB_ICONQUESTION,
                ) != IDYES
                {
                    return;
                }
                true
            }
            _ => return,
        },
    };
    let r = install::uninstall(remove_data);
    if test.is_some() {
        return;
    }
    match r {
        Ok(()) => ask("League Login was uninstalled.", MB_ICONINFORMATION),
        Err(e) => ask(&format!("Uninstall didn't finish: {e:#}"), MB_ICONERROR),
    };
}
