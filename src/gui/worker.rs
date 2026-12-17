//! Runs an account switch on a background thread and exposes its progress
//! (status text, 2FA requests, result) to the UI thread.

use std::sync::{Arc, Mutex};

use leaguelogin::login::{self, LoginUi, SwitchOptions};
use leaguelogin::{creds, logf};

#[derive(Clone, Debug)]
pub struct MfaAsk {
    pub email: Option<String>,
    pub retry: bool,
}

#[derive(Default)]
pub struct Job {
    pub label: String,
    pub status: String,
    pub running: bool,
    pub mfa: Option<MfaAsk>,
    /// Set by the UI when the user submits a code; taken by the worker.
    pub mfa_code: Option<String>,
    pub cancel: bool,
    pub started: Option<std::time::Instant>,
    /// Some(Ok) / Some(Err(msg)) once finished; taken by the UI.
    pub outcome: Option<Result<(), String>>,
}

pub type Shared = Arc<Mutex<Job>>;

struct Bridge {
    shared: Shared,
    ctx: egui::Context,
}

impl LoginUi for Bridge {
    fn status(&mut self, msg: &str) {
        if let Ok(mut j) = self.shared.lock() {
            j.status = msg.to_string();
        }
        self.ctx.request_repaint();
    }

    fn poll_mfa_code(&mut self, email_hint: Option<&str>, retry: bool) -> Option<String> {
        let mut j = self.shared.lock().ok()?;
        let changed = j.mfa.as_ref().is_none_or(|m| m.retry != retry);
        if changed {
            j.mfa = Some(MfaAsk {
                email: email_hint.map(str::to_string),
                retry,
            });
            drop(j);
            self.ctx.request_repaint();
            return None;
        }
        j.mfa_code.take()
    }

    fn mfa_done(&mut self) {
        if let Ok(mut j) = self.shared.lock() {
            j.mfa = None;
            j.mfa_code = None;
        }
        self.ctx.request_repaint();
    }

    fn cancelled(&self) -> bool {
        self.shared.lock().map(|j| j.cancel).unwrap_or(false)
    }
}

/// Starts a switch to `label`. Returns false if a job is already running.
pub fn start(shared: &Shared, ctx: &egui::Context, label: &str, opts: SwitchOptions) -> bool {
    {
        let mut j = shared.lock().unwrap();
        if j.running {
            return false;
        }
        *j = Job {
            label: label.to_string(),
            running: true,
            status: "Starting...".into(),
            started: Some(std::time::Instant::now()),
            ..Default::default()
        };
    }
    let shared = shared.clone();
    let ctx = ctx.clone();
    let label = label.to_string();
    std::thread::spawn(move || {
        logf!("Launching account: {label}");
        let result = match creds::get(&label) {
            None => Err(format!(
                "Account '{label}' not found in Credential Manager."
            )),
            Some(cred) => {
                let mut bridge = Bridge {
                    shared: shared.clone(),
                    ctx: ctx.clone(),
                };
                login::switch_to(&cred, &opts, &mut bridge).map_err(|e| format!("{e:#}"))
            }
        };
        if let Err(e) = &result {
            logf!("Launch failed: {e}");
        }
        if let Ok(mut j) = shared.lock() {
            j.running = false;
            j.mfa = None;
            j.status = match &result {
                Ok(()) => format!("Logged in as {label}."),
                Err(e) if e == "Cancelled" => "Cancelled.".into(),
                Err(e) => format!("Failed: {e}"),
            };
            j.outcome = Some(result);
        }
        ctx.request_repaint();
    });
    true
}
