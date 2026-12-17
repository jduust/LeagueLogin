//! Background update checks for the GUI (see `leaguelogin::update`).
//!
//! Checking is separate from installing: by default a found update is only
//! *offered* (banner with "Download & install"); with "Install updates
//! automatically" on, it's downloaded right away and applied when idle.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use leaguelogin::update::{self, Release};
use leaguelogin::logf;

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    /// Signed update found, not downloaded yet (waiting for the user).
    Available { version: String },
    Downloading { version: String, progress: f32 },
    /// Downloaded + verified; restarting switches to it.
    Ready { version: String },
    /// Newer release without a signed update: user installs it by hand.
    Manual { version: String, page: String },
    Failed(String),
}

#[derive(Clone)]
pub struct Updater {
    pub state: Arc<Mutex<State>>,
    release: Arc<Mutex<Option<Release>>>,
}

impl Updater {
    pub fn new() -> Self {
        Self { state: Arc::new(Mutex::new(State::Idle)), release: Arc::new(Mutex::new(None)) }
    }

    pub fn get(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    pub fn busy(&self) -> bool {
        matches!(self.get(), State::Checking | State::Downloading { .. })
    }

    /// Checks GitHub. With `auto_install`, a signed update is downloaded
    /// straight away; otherwise it's left as `Available`.
    pub fn check(&self, ctx: &egui::Context, auto_install: bool) {
        if self.busy() || matches!(self.get(), State::Ready { .. }) {
            return;
        }
        *self.state.lock().unwrap() = State::Checking;
        let this = self.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let rel = match update::check() {
                Ok(Some(r)) => r,
                Ok(None) => return this.set(&ctx, State::UpToDate),
                Err(e) => {
                    logf!("Update check failed: {e:#}");
                    return this.set(&ctx, State::Failed("Couldn't reach GitHub".into()));
                }
            };
            let version = update::fmt(rel.version);
            logf!("Update available: {version}.");
            if !rel.auto_installable() {
                return this.set(&ctx, State::Manual { version, page: rel.page.clone() });
            }
            *this.release.lock().unwrap() = Some(rel.clone());
            if auto_install {
                this.download(&ctx, rel);
            } else {
                this.set(&ctx, State::Available { version });
            }
        });
    }

    /// "Download & install": fetch + verify the release found by `check`.
    pub fn install(&self, ctx: &egui::Context) {
        let Some(rel) = self.release.lock().unwrap().clone() else { return };
        if self.busy() {
            return;
        }
        let this = self.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || this.download(&ctx, rel));
    }

    fn set(&self, ctx: &egui::Context, s: State) {
        *self.state.lock().unwrap() = s;
        ctx.request_repaint();
    }

    fn download(&self, ctx: &egui::Context, rel: Release) {
        let version = update::fmt(rel.version);
        self.set(ctx, State::Downloading { version: version.clone(), progress: 0.0 });
        let mut last = Instant::now();
        let r = update::install(&rel, |p| {
            if last.elapsed() > Duration::from_millis(200) {
                last = Instant::now();
                *self.state.lock().unwrap() = State::Downloading { version: version.clone(), progress: p };
                ctx.request_repaint();
            }
        });
        match r {
            Ok(_) => self.set(ctx, State::Ready { version }),
            Err(e) => {
                logf!("Update {version} failed: {e:#}");
                self.set(ctx, State::Failed(format!("Update {version} failed: {e}")));
            }
        }
    }
}
