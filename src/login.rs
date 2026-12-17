//! Login + launch orchestration.
//!
//! Login uses UI Automation on the Riot Client window (the only path that
//! passes Riot's hCaptcha-protected sign-in). Everything after login —
//! detecting 2FA, patch state, launching League — prefers the Riot Client's
//! local API and only falls back to UI clicks if the API is unavailable.

use std::time::{Duration, Instant};

use anyhow::{Result, bail};

use crate::creds::Credential;
use crate::logf;
use crate::process;
use crate::riot_api::{AuthState, RiotApi};
use crate::uia::{self, BUTTON, CHECKBOX, EDIT, Node, Snapshot, Uia};

/// What the login flow needs from the front-end (GUI or CLI).
pub trait LoginUi {
    fn status(&mut self, msg: &str);
    /// Called repeatedly while Riot shows the 2FA screen. Return `Some(code)`
    /// once the user has entered one; `None` to keep waiting. The user may
    /// also simply type the code into the Riot Client — we detect that too.
    /// `retry` is true if a previously submitted code was not accepted.
    fn poll_mfa_code(&mut self, email_hint: Option<&str>, retry: bool) -> Option<String>;
    /// Called once the 2FA screen is gone (accepted, or typed in Riot directly).
    fn mfa_done(&mut self) {}
    /// Return true to abort the flow (GUI Cancel button).
    fn cancelled(&self) -> bool {
        false
    }
}

#[derive(Clone, Debug)]
pub struct LoginOptions {
    /// Tick "Remember this app for 30 days" on the 2FA screen.
    pub remember_device: bool,
    /// How long to wait for the login screen + sign-in.
    pub login_timeout: Duration,
    /// How long to wait for a 2FA code once asked.
    pub mfa_timeout: Duration,
}

impl Default for LoginOptions {
    fn default() -> Self {
        Self {
            remember_device: true,
            login_timeout: Duration::from_secs(120),
            mfa_timeout: Duration::from_secs(10 * 60),
        }
    }
}

// ── Screen classification ─────────────────────────────────────────────────

pub enum Screen {
    Login {
        user: Node,
        pass: Node,
    },
    Mfa {
        boxes: Vec<Node>,
        remember: Option<Node>,
        submit: Option<Node>,
    },
    Other,
}

/// Classifies a snapshot using structure and automation IDs rather than
/// English text, so it survives localisation and most redesigns.
pub fn classify(snap: &Snapshot) -> Screen {
    if let (Some(u), Some(p)) = (snap.by_aid("username"), snap.by_aid("password")) {
        return Screen::Login {
            user: u.clone(),
            pass: p.clone(),
        };
    }

    // 2FA: a row of ≥4 single-character edits under one parent (Riot uses 6),
    // usually accompanied by a `trust-device` checkbox.
    let mut by_parent: std::collections::HashMap<Option<usize>, Vec<&Node>> = Default::default();
    for n in snap.of_type(EDIT) {
        by_parent.entry(n.parent).or_default().push(n);
    }
    let trust = snap.by_aid("trust-device").filter(|n| n.ctype == CHECKBOX);
    if let Some((parent, mut boxes)) = by_parent.into_iter().max_by_key(|(_, v)| v.len())
        && (boxes.len() >= 4 || (trust.is_some() && !boxes.is_empty()))
    {
        boxes.sort_by_key(|n| (n.rect.top / 10, n.rect.left));
        let submit = parent.and_then(|p| {
            snap.children(p)
                .map(|i| &snap.nodes[i])
                .find(|n| n.ctype == BUTTON && n.name.trim().is_empty())
                .cloned()
        });
        return Screen::Mfa {
            boxes: boxes.into_iter().cloned().collect(),
            remember: trust.cloned(),
            submit,
        };
    }
    Screen::Other
}

/// The sign-in button: the unique nameless, enabled button with a default
/// action (same heuristic that proved reliable in the C# version).
fn find_signin_button(snap: &Snapshot) -> Option<Node> {
    let c: Vec<&Node> = snap
        .of_type(BUTTON)
        .filter(|n| n.name.trim().is_empty() && n.enabled)
        .filter(|n| !uia::default_action(&n.el).is_empty())
        .collect();
    (c.len() == 1).then(|| c[0].clone())
}

pub fn dump_tree(uia: &Uia, reason: &str) {
    if let Some(h) = Uia::find_riot_window()
        && let Ok(s) = uia.snapshot(h)
    {
        crate::log::write_block(&uia::format_tree(&s, reason));
        logf!("UI tree appended to debug.log (reason: {reason}).");
    }
}

// ── Login ─────────────────────────────────────────────────────────────────

pub fn login(cred: &Credential, opts: &LoginOptions, ui: &mut dyn LoginUi) -> Result<()> {
    let uia = Uia::new()?;
    let mut deadline = Instant::now() + opts.login_timeout;
    let mut fill_attempts = 0u32;
    let mut last_fill: Option<Instant> = None;
    let mut button_fallback_done = false;
    let mut in_mfa = false;
    let mut mfa_submit: Option<(Instant, u32)> = None; // (when, attempt)
    let mut mfa_rejected = false;
    let mut last_wait_log = Instant::now() - Duration::from_secs(60);
    let mut signed_out_other = false;

    ui.status("Waiting for Riot Client sign-in screen...");

    loop {
        if ui.cancelled() {
            bail!("Cancelled");
        }
        if Instant::now() > deadline {
            dump_tree(&uia, "login-timeout");
            bail!("Timed out waiting for login");
        }

        let api = RiotApi::connect();
        if let Some(api) = &api
            && api.is_logged_in()
        {
            match api.logged_in_username() {
                Some(u) if !u.eq_ignore_ascii_case(&cred.username) => {
                    // "Stay signed in" (or a previous session) put the wrong
                    // account in — sign it out and continue to the login form.
                    if !signed_out_other {
                        logf!("Client is signed in as a different account; signing out.");
                        ui.status("Signing out the previous account...");
                        signed_out_other = true;
                        if let Err(e) = api.logout() {
                            logf!("Logout failed: {e}");
                        }
                    }
                    std::thread::sleep(Duration::from_millis(600));
                    continue;
                }
                _ => {}
            }
            if in_mfa {
                ui.mfa_done();
            }
            logf!("Logged in (confirmed via Riot Client API).");
            return Ok(());
        }

        let Some(hwnd) = Uia::find_riot_window() else {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        };
        let snap = match uia.snapshot(hwnd) {
            Ok(s) => s,
            Err(e) => {
                logf!("Snapshot failed: {e}");
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
        };

        match classify(&snap) {
            Screen::Login { user, pass } => {
                if in_mfa {
                    // Back on the login form after 2FA = code flow was cancelled.
                    in_mfa = false;
                    ui.mfa_done();
                }
                let since = last_fill.map(|t| t.elapsed());
                if since.is_none_or(|d| d > Duration::from_secs(8)) {
                    if fill_attempts >= 4 {
                        dump_tree(&uia, "login-not-accepted");
                        bail!("Riot did not accept the sign-in after {fill_attempts} attempts");
                    }
                    fill_attempts += 1;
                    ui.status(&format!(
                        "Filling in credentials (attempt {fill_attempts})..."
                    ));
                    if let Err(e) = uia::set_value(&user.el, &cred.username) {
                        logf!("Setting username failed: {e}");
                        std::thread::sleep(Duration::from_millis(500));
                        continue;
                    }
                    std::thread::sleep(Duration::from_millis(120));
                    if let Err(e) = uia::set_value(&pass.el, &cred.password) {
                        logf!("Setting password failed: {e}");
                        std::thread::sleep(Duration::from_millis(500));
                        continue;
                    }
                    std::thread::sleep(Duration::from_millis(150));
                    uia::post_enter(snap.hwnd);
                    logf!("Credentials filled, Enter posted.");
                    last_fill = Some(Instant::now());
                    button_fallback_done = false;
                } else if !button_fallback_done && since.is_some_and(|d| d > Duration::from_secs(3))
                {
                    // Enter didn't submit — press the sign-in button instead.
                    button_fallback_done = true;
                    if let Some(btn) = find_signin_button(&snap) {
                        logf!("Enter did not submit; invoking sign-in button.");
                        let _ = uia::invoke(&btn.el);
                    } else {
                        logf!("Enter did not submit and sign-in button not found.");
                    }
                }
            }

            Screen::Mfa {
                boxes,
                remember,
                submit,
            } => {
                if !in_mfa {
                    in_mfa = true;
                    deadline = Instant::now() + opts.mfa_timeout;
                    logf!(
                        "2FA verification screen detected ({} code boxes).",
                        boxes.len()
                    );
                    dump_tree(&uia, "mfa");
                }
                let email = match api.as_ref().and_then(|a| a.auth_state().ok()) {
                    Some(AuthState::Multifactor { email, .. }) => email,
                    _ => None,
                };

                // A submitted code is still on screen after a few seconds → rejected.
                if let Some((t, _)) = mfa_submit
                    && t.elapsed() > Duration::from_secs(6)
                {
                    mfa_submit = None;
                    mfa_rejected = true;
                    logf!("2FA code not accepted (still on verification screen).");
                }

                if mfa_submit.is_none() {
                    ui.status(
                        "Riot sent a verification code to your email — enter it to continue.",
                    );
                    if let Some(code) = ui.poll_mfa_code(email.as_deref(), mfa_rejected) {
                        let code: String =
                            code.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
                        if code.len() != boxes.len() {
                            logf!(
                                "2FA code has {} characters, expected {}.",
                                code.len(),
                                boxes.len()
                            );
                            ui.status(&format!("That code should be {} characters.", boxes.len()));
                        } else {
                            ui.status("Submitting verification code...");
                            submit_mfa(
                                &uia,
                                snap.hwnd,
                                &boxes,
                                remember.as_ref(),
                                submit.as_ref(),
                                &code,
                                opts.remember_device,
                            );
                            mfa_submit = Some((Instant::now(), 1));
                        }
                    }
                }
            }

            Screen::Other => {
                if in_mfa {
                    in_mfa = false;
                    ui.mfa_done();
                    ui.status("Verification accepted.");
                }
                if last_wait_log.elapsed() > Duration::from_secs(10) {
                    logf!(
                        "Waiting for login screen ({} UI nodes)...",
                        snap.nodes.len()
                    );
                    last_wait_log = Instant::now();
                }
            }
        }

        std::thread::sleep(Duration::from_millis(400));
    }
}

fn submit_mfa(
    uia: &Uia,
    hwnd: windows::Win32::Foundation::HWND,
    boxes: &[Node],
    remember: Option<&Node>,
    submit: Option<&Node>,
    code: &str,
    remember_device: bool,
) {
    // 1. Riot's boxes behave like a paste target: setting the whole code on
    //    the first box distributes it (verified live). Per-box filling loses
    //    characters because the boxes auto-advance focus while being set.
    let read = || {
        boxes
            .iter()
            .filter_map(|b| uia::value(&b.el))
            .collect::<String>()
    };
    let _ = uia::set_value(&boxes[0].el, code);
    std::thread::sleep(Duration::from_millis(250));
    if !read().eq_ignore_ascii_case(code) {
        logf!("Paste-style fill didn't stick; filling box by box.");
        for (b, ch) in boxes.iter().zip(code.chars()) {
            let _ = uia::set_value(&b.el, &ch.to_string());
            std::thread::sleep(Duration::from_millis(80));
        }
        std::thread::sleep(Duration::from_millis(250));
        if !read().eq_ignore_ascii_case(code) {
            logf!("Box-by-box fill failed too; typing characters in the background.");
            for b in boxes {
                let _ = uia::set_value(&b.el, "");
            }
            let _ = uia::invoke(&boxes[0].el);
            uia::post_chars(hwnd, code);
        }
    }

    // 3. Remember this device.
    if remember_device
        && let Some(cb) = remember
        && uia::is_checked(&cb.el) == Some(false)
    {
        let _ = uia::toggle(&cb.el);
        logf!("Ticked 'remember this device'.");
    }

    // 4. Submit: the nameless arrow button once enabled, else Enter.
    std::thread::sleep(Duration::from_millis(300));
    let fresh_submit = Uia::find_riot_window()
        .and_then(|h| uia.snapshot(h).ok())
        .and_then(|s| match classify(&s) {
            Screen::Mfa { submit, .. } => submit,
            _ => None,
        })
        .or_else(|| submit.cloned());
    match fresh_submit {
        Some(b) if b.enabled => {
            logf!("Invoking 2FA submit button.");
            let _ = uia::invoke(&b.el);
        }
        _ => {
            logf!("2FA submit button not enabled; posting Enter.");
            uia::post_enter(hwnd);
        }
    }
}

// ── Launch League ─────────────────────────────────────────────────────────

pub fn launch_league(ui: &mut dyn LoginUi) -> Result<()> {
    let mut deadline = Instant::now() + Duration::from_secs(90);
    let mut patching = false;
    let mut api_attempts = 0u32;
    let mut last_api_launch: Option<Instant> = None;
    let mut ui_fallback_at: Option<Instant> = None;
    let mut last_progress_log = Instant::now() - Duration::from_secs(60);
    let mut not_launchable_since: Option<Instant> = None;

    ui.status("Launching League of Legends...");
    loop {
        if ui.cancelled() {
            bail!("Cancelled");
        }
        if process::league_running() {
            logf!("LeagueClient is running — launch successful.");
            ui.status("League of Legends is starting.");
            return Ok(());
        }
        if Instant::now() > deadline {
            if let Ok(u) = Uia::new() {
                dump_tree(
                    &u,
                    if patching {
                        "patch-timeout"
                    } else {
                        "launch-timeout"
                    },
                );
            }
            bail!("League did not start in time");
        }

        let Some(api) = RiotApi::connect() else {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };

        match api.patch_state() {
            Ok(ps) if ps.launchable => {
                not_launchable_since = None;
                if patching {
                    patching = false;
                    logf!("Patch finished.");
                }
                let due = last_api_launch.is_none_or(|t| t.elapsed() > Duration::from_secs(15));
                if due && api_attempts < 3 {
                    match api.launch_eligibility() {
                        Ok(()) => {}
                        Err(reason) => logf!("Launch eligibility: {reason}"),
                    }
                    api_attempts += 1;
                    logf!("Requesting launch via Riot Client API...");
                    match api.launch_league() {
                        Ok(()) => {
                            logf!("Launch requested via Riot Client API (attempt {api_attempts}).")
                        }
                        Err(e) => logf!("API launch failed: {e}"),
                    }
                    last_api_launch = Some(Instant::now());
                    deadline = deadline.max(Instant::now() + Duration::from_secs(90));
                } else if api_attempts >= 3
                    && ui_fallback_at.is_none_or(|t| t.elapsed() > Duration::from_secs(10))
                {
                    ui_fallback_at = Some(Instant::now());
                    click_play_fallback();
                }
            }
            Ok(ps) => {
                let since = *not_launchable_since.get_or_insert_with(Instant::now);
                let busy = ps.phase != "none" && !ps.phase.is_empty();
                if busy || ps.state.to_ascii_lowercase().contains("patch") {
                    if !patching {
                        patching = true;
                        logf!(
                            "Patch in progress — waiting (state={}, phase={}).",
                            ps.state,
                            ps.phase
                        );
                    }
                    deadline = Instant::now() + Duration::from_secs(30 * 60); // rolling: as long as it progresses
                    if last_progress_log.elapsed() > Duration::from_secs(10) {
                        ui.status(&format!("Updating League: {:.0}%", ps.progress * 100.0));
                        logf!("Patch {}: {:.1}%", ps.phase, ps.progress * 100.0);
                        last_progress_log = Instant::now();
                    }
                } else if since.elapsed() > Duration::from_secs(8)
                    && ui_fallback_at.is_none_or(|t| t.elapsed() > Duration::from_secs(10))
                {
                    // Update needed but not started on its own: press the Update button.
                    logf!(
                        "Not launchable (state={}) — trying the client's Update button.",
                        ps.state
                    );
                    ui_fallback_at = Some(Instant::now());
                    click_update_fallback();
                    deadline = Instant::now() + Duration::from_secs(5 * 60);
                }
            }
            Err(e) => {
                if last_progress_log.elapsed() > Duration::from_secs(10) {
                    logf!("Patch state unavailable: {e}");
                    last_progress_log = Instant::now();
                }
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// UI fallback for Play. Only an *enabled button named exactly "Play"* is a
/// candidate (video tiles are "Watch Now" / "Video On" / unnamed), and if
/// several exist we take the biggest one — the launch button dwarfs
/// any media control.
fn click_play_fallback() {
    let Ok(uia) = Uia::new() else { return };
    let Some(h) = Uia::find_riot_window() else {
        return;
    };
    let Ok(snap) = uia.snapshot(h) else { return };
    let best = snap
        .of_type(BUTTON)
        .filter(|n| n.enabled && n.name.trim().eq_ignore_ascii_case("play"))
        .max_by_key(|n| n.area());
    match best {
        Some(b) => {
            logf!(
                "UI fallback: invoking Play button ({}x{}).",
                b.rect.right - b.rect.left,
                b.rect.bottom - b.rect.top
            );
            let _ = uia::invoke(&b.el);
        }
        None => {
            logf!("UI fallback: no enabled Play button found.");
            crate::log::write_block(&uia::format_tree(&snap, "play-fallback"));
        }
    }
}

fn click_update_fallback() {
    let Ok(uia) = Uia::new() else { return };
    let Some(h) = Uia::find_riot_window() else {
        return;
    };
    let Ok(snap) = uia.snapshot(h) else { return };
    let words = ["UPDATE", "INSTALL", "RETRY"];
    let hit = snap.of_type(BUTTON).filter(|n| n.enabled).find(|n| {
        let up = n.name.to_uppercase();
        !up.contains("VIDEO")
            && !up.contains("WATCH")
            && up
                .split_whitespace()
                .map(|t| t.trim_end_matches(['.', ',', ':', ';', '!', '?']))
                .any(|t| words.contains(&t))
    });
    match hit {
        Some(b) => {
            logf!("UI fallback: invoking '{}'.", b.name);
            let _ = uia::invoke(&b.el);
        }
        None => crate::log::write_block(&uia::format_tree(&snap, "update-fallback")),
    }
}

// ── Full account switch ───────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct SwitchOptions {
    pub login: LoginOptions,
    /// Start League after logging in.
    pub play: bool,
    /// Always kill + restart Riot Client (the C# app's behaviour).
    pub force_restart: bool,
    /// Never kill anything (boot login: nothing should be running anyway).
    pub never_kill: bool,
}

impl Default for SwitchOptions {
    fn default() -> Self {
        Self {
            login: LoginOptions::default(),
            play: true,
            force_restart: false,
            never_kill: false,
        }
    }
}

/// Logs into `cred` and (optionally) starts League, choosing the fastest safe path:
///
/// * already signed in as that account → straight to launch
/// * Riot Client up, League not running → switch account in place
///   (signs the other account out via the API; ~2x faster than a restart),
///   falling back to a full restart if that doesn't work out
/// * otherwise → kill Riot/League, start the client, log in
pub fn switch_to(cred: &Credential, opts: &SwitchOptions, ui: &mut dyn LoginUi) -> Result<()> {
    let started = Instant::now();
    let api = RiotApi::connect();
    let same_account = api.as_ref().is_some_and(|a| {
        a.is_logged_in()
            && a.logged_in_username()
                .is_some_and(|u| u.eq_ignore_ascii_case(&cred.username))
    });

    let mut logged_in = false;
    if same_account && !opts.force_restart {
        logf!("Already signed in as {} — skipping login.", cred.label);
        ui.status("Already signed in.");
        logged_in = true;
    } else if !opts.force_restart
        && api.is_some()
        && process::riot_running()
        && !process::league_running()
    {
        logf!("Riot Client running — switching account in place.");
        let quick = LoginOptions {
            login_timeout: Duration::from_secs(25),
            ..opts.login.clone()
        };
        match login(cred, &quick, ui) {
            Ok(()) => logged_in = true,
            Err(e) if e.to_string() == "Cancelled" => return Err(e),
            Err(e) => logf!("In-place switch failed ({e}); restarting Riot Client."),
        }
    }

    if ui.cancelled() {
        bail!("Cancelled");
    }
    if !logged_in {
        if !opts.never_kill {
            ui.status("Stopping Riot / League...");
            process::kill_league_processes();
        }
        if !process::riot_running() {
            ui.status("Starting Riot Client...");
            process::launch_riot_client()?;
        }
        login(cred, &opts.login, ui)?;
    }
    logf!(
        "Logged in as {} ({:.1}s).",
        cred.label,
        started.elapsed().as_secs_f32()
    );
    ui.status(&format!("Logged in as {}.", cred.label));

    if ui.cancelled() {
        bail!("Cancelled");
    }
    if opts.play {
        launch_league(ui)?;
    }
    Ok(())
}
