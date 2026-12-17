//! Command-line front-end for the League Login core.
//!
//!   leaguelogin list
//!   leaguelogin login <account> [--restart] [--no-kill] [--no-play] [--no-remember-device]
//!   leaguelogin add <account> <username>           (prompts for password)
//!   leaguelogin remove <account>
//!   leaguelogin export <file.llbackup> [account...] (prompts for passphrase)
//!   leaguelogin import <file.llbackup> [--overwrite]
//!   leaguelogin status                              (Riot Client API state)
//!   leaguelogin dump-ui                             (print Riot Client UI tree)

use std::io::{BufRead, Write};
use std::sync::mpsc;

use anyhow::{Result, anyhow, bail};
use leaguelogin::login::{LoginOptions, LoginUi};
use leaguelogin::{backup, creds, logf, login, riot_api, uia};

struct CliUi {
    rx: Option<mpsc::Receiver<String>>,
    last_status: String,
    asked_retry: bool,
}

impl LoginUi for CliUi {
    fn status(&mut self, msg: &str) {
        if msg != self.last_status {
            println!("» {msg}");
            self.last_status = msg.to_string();
        }
    }

    fn poll_mfa_code(&mut self, email_hint: Option<&str>, retry: bool) -> Option<String> {
        if retry && !self.asked_retry {
            self.asked_retry = true;
            self.rx = None; // ask again
            println!("That code was not accepted.");
        }
        if self.rx.is_none() {
            let (tx, rx) = mpsc::channel();
            let hint = email_hint
                .map(|e| format!(" (sent to {e})"))
                .unwrap_or_default();
            print!("Enter the verification code{hint}, or type it in the Riot Client: ");
            let _ = std::io::stdout().flush();
            std::thread::spawn(move || {
                let mut line = String::new();
                if std::io::stdin().lock().read_line(&mut line).is_ok() {
                    let _ = tx.send(line.trim().to_string());
                }
            });
            self.rx = Some(rx);
        }
        let code = self.rx.as_ref()?.try_recv().ok();
        if code.is_some() {
            self.asked_retry = false;
        }
        code.filter(|c| !c.is_empty())
    }

    fn mfa_done(&mut self) {
        self.rx = None;
    }
}

fn main() {
    if let Err(e) = run() {
        logf!("Error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    let positional: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let cmd = positional.first().map(|s| s.as_str()).unwrap_or("help");

    match cmd {
        "list" => {
            for a in creds::list_accounts() {
                println!("{a}");
            }
        }

        "login" => {
            let label = positional
                .get(1)
                .ok_or_else(|| anyhow!("usage: login <account>"))?;
            let cred = creds::get(label).ok_or_else(|| anyhow!("account '{label}' not found"))?;
            logf!("Launching account: {label}");
            let mut ui = CliUi {
                rx: None,
                last_status: String::new(),
                asked_retry: false,
            };
            let opts = login::SwitchOptions {
                login: LoginOptions {
                    remember_device: !flag("--no-remember-device"),
                    ..Default::default()
                },
                play: !flag("--no-play"),
                force_restart: flag("--restart"),
                never_kill: flag("--no-kill"),
            };
            login::switch_to(&cred, &opts, &mut ui)?;
        }

        "add" => {
            let label = positional
                .get(1)
                .ok_or_else(|| anyhow!("usage: add <account> <username>"))?;
            let user = positional
                .get(2)
                .ok_or_else(|| anyhow!("usage: add <account> <username>"))?;
            let pw = rpassword::prompt_password("Password: ")?;
            creds::save(label, user, &pw)?;
            println!("Saved {label}.");
        }

        "remove" => {
            let label = positional
                .get(1)
                .ok_or_else(|| anyhow!("usage: remove <account>"))?;
            creds::delete(label)?;
            println!("Removed {label}.");
        }

        "export" => {
            let path = positional
                .get(1)
                .ok_or_else(|| anyhow!("usage: export <file> [account...]"))?;
            let labels: Vec<String> = positional[2..].iter().map(|s| s.to_string()).collect();
            let payload = backup::collect((!labels.is_empty()).then_some(labels.as_slice()));
            if payload.accounts.is_empty() {
                bail!("no accounts to export");
            }
            let p1 = zeroize::Zeroizing::new(rpassword::prompt_password(format!(
                "Choose a passphrase (min {} chars): ",
                backup::MIN_PASSPHRASE_LEN
            ))?);
            let p2 = zeroize::Zeroizing::new(rpassword::prompt_password("Repeat passphrase: ")?);
            if *p1 != *p2 {
                bail!("passphrases do not match");
            }
            let text = backup::encrypt(&payload, &p1)?;
            std::fs::write(path, text)?;
            println!("Exported {} account(s) to {path}.", payload.accounts.len());
        }

        "import" => {
            let path = positional
                .get(1)
                .ok_or_else(|| anyhow!("usage: import <file> [--overwrite]"))?;
            let text = std::fs::read_to_string(path)?;
            let pass = zeroize::Zeroizing::new(rpassword::prompt_password("Backup passphrase: ")?);
            let payload = backup::decrypt(&text, &pass)?;
            let conflict = if flag("--overwrite") {
                backup::Conflict::Overwrite
            } else {
                backup::Conflict::Skip
            };
            let r = backup::apply(&payload, conflict)?;
            println!(
                "Imported: {} added, {} overwritten, {} skipped (already exist{}).",
                r.added.len(),
                r.overwritten.len(),
                r.skipped.len(),
                if r.skipped.is_empty() {
                    ""
                } else {
                    "; use --overwrite to replace"
                }
            );
        }

        "status" => match riot_api::RiotApi::connect() {
            None => println!("Riot Client API not available (client not running?)"),
            Some(api) => {
                println!("auth:  {:?}", api.auth_state());
                println!("patch: {:?}", api.patch_state());
                println!("eligible: {:?}", api.launch_eligibility());
            }
        },

        "dump-ui" => {
            let u = uia::Uia::new()?;
            let h = uia::Uia::find_riot_window()
                .ok_or_else(|| anyhow!("Riot Client window not found"))?;
            let t = std::time::Instant::now();
            let fast = u.snapshot_fast(h)?;
            let took_fast = t.elapsed();
            let t = std::time::Instant::now();
            let s = u.snapshot_walk(h)?;
            let took = t.elapsed();
            let sig = |s: &uia::Snapshot| {
                s.nodes
                    .iter()
                    .map(|n| format!("{}|{}|{}|{}", n.depth, n.ctype, n.name, n.aid))
                    .collect::<Vec<_>>()
            };
            println!(
                "fast: {} nodes in {:?}; walk: {} nodes in {:?}; identical = {}",
                fast.nodes.len(),
                took_fast,
                s.nodes.len(),
                took,
                sig(&fast) == sig(&s)
            );
            print!("{}", uia::format_tree(&s, "manual"));
            let screen = match login::classify(&s) {
                login::Screen::Login { .. } => "login",
                login::Screen::Mfa { .. } => "2fa",
                login::Screen::Other => "other",
            };
            println!("{} nodes in {:?}; screen = {screen}", s.nodes.len(), took);
        }

        _ => {
            println!(
                "leaguelogin {}\n\nCommands:\n  list\n  login <account> [--restart] [--no-kill] [--no-play] [--no-remember-device]\n  add <account> <username>\n  remove <account>\n  export <file> [account...]\n  import <file> [--overwrite]\n  status\n  dump-ui",
                env!("CARGO_PKG_VERSION")
            );
        }
    }
    Ok(())
}
