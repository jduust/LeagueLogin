//! Riot Client local REST API (the same API the client's own UI talks to).
//!
//! Connection details come from `%LocalAppData%\Riot Games\Riot Client\Config\lockfile`
//! (`name:pid:port:password:protocol`). The server only listens on 127.0.0.1
//! and uses a self-signed certificate; the lockfile password is only readable
//! by the current Windows user, so skipping certificate verification for this
//! loopback connection does not widen the attack surface.
//!
//! What we use it for:
//! * auth state (`/rso-authenticator/v1/authentication`) — detects 2FA etc.
//! * patch state (`/patch-proxy/v2/patch-states/...`) — no button text parsing
//! * launching League (`POST /product-launcher/v1/products/...`) — no Play click,
//!   so we can never hit a video's play button by mistake.

use std::time::Duration;

use anyhow::{Result, anyhow};
use base64::Engine;
use serde_json::Value;
use ureq::tls::{TlsConfig, TlsProvider};

pub const PRODUCT: &str = "league_of_legends";
pub const PATCHLINE: &str = "live";

pub struct RiotApi {
    agent: ureq::Agent,
    /// POSTs like product-launch only reply once the action is underway.
    agent_slow: ureq::Agent,
    base: String,
    auth: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthState {
    /// Login form showing / credentials expected.
    NeedsCredentials,
    /// Riot asked for an emailed / authenticator code.
    Multifactor {
        method: String,
        email: Option<String>,
    },
    /// Logged in.
    LoggedIn,
    Other(String),
}

#[derive(Debug, Clone)]
pub struct PatchState {
    pub state: String,
    pub launchable: bool,
    pub progress: f64,
    pub phase: String,
}

impl RiotApi {
    /// Connects using the current lockfile, if the client is up.
    pub fn connect() -> Option<Self> {
        let text = std::fs::read_to_string(crate::paths::riot_lockfile()).ok()?;
        let parts: Vec<&str> = text.trim().split(':').collect();
        if parts.len() < 5 {
            return None;
        }
        let port: u16 = parts[2].parse().ok()?;
        let password = parts[3];
        let proto = parts[4];

        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .disable_verification(true)
            .build();
        let make = |secs: u64| -> ureq::Agent {
            ureq::Agent::config_builder()
                .tls_config(tls.clone())
                .timeout_global(Some(Duration::from_secs(secs)))
                .http_status_as_error(false)
                .build()
                .into()
        };
        let agent = make(5);
        let agent_slow = make(45);
        let auth = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("riot:{password}"))
        );
        Some(Self {
            agent,
            agent_slow,
            base: format!("{proto}://127.0.0.1:{port}"),
            auth,
        })
    }

    fn get(&self, path: &str) -> Result<(u16, Value)> {
        let mut resp = self
            .agent
            .get(format!("{}{}", self.base, path))
            .header("Authorization", &self.auth)
            .header("Accept", "application/json")
            .call()?;
        let status = resp.status().as_u16();
        let body = resp.body_mut().read_json::<Value>().unwrap_or(Value::Null);
        Ok((status, body))
    }

    fn post_empty(&self, path: &str) -> Result<(u16, Value)> {
        let mut resp = self
            .agent_slow
            .post(format!("{}{}", self.base, path))
            .header("Authorization", &self.auth)
            .header("Accept", "application/json")
            .send_empty()?;
        let status = resp.status().as_u16();
        let body = resp.body_mut().read_json::<Value>().unwrap_or(Value::Null);
        Ok((status, body))
    }

    fn delete(&self, path: &str) -> Result<u16> {
        let resp = self
            .agent_slow
            .delete(format!("{}{}", self.base, path))
            .header("Authorization", &self.auth)
            .call()?;
        Ok(resp.status().as_u16())
    }

    /// Riot login name of the signed-in account (`preferred_username`).
    pub fn logged_in_username(&self) -> Option<String> {
        match self.get("/riot-client-auth/v1/userinfo") {
            Ok((200, v)) => v
                .get("preferred_username")
                .and_then(Value::as_str)
                .map(str::to_string),
            _ => None,
        }
    }

    /// Signs the current account out (back to the login screen).
    pub fn logout(&self) -> Result<()> {
        let s = self.delete("/rso-auth/v1/session")?;
        if (200..300).contains(&s) {
            Ok(())
        } else {
            Err(anyhow!("logout http {s}"))
        }
    }

    pub fn is_logged_in(&self) -> bool {
        matches!(self.get("/player-account/aliases/v1/active"), Ok((200, _)))
            || matches!(self.get("/rso-auth/v1/authorization"), Ok((200, _)))
    }

    pub fn auth_state(&self) -> Result<AuthState> {
        if self.is_logged_in() {
            return Ok(AuthState::LoggedIn);
        }
        let (status, v) = self.get("/rso-authenticator/v1/authentication")?;
        if status != 200 {
            return Ok(AuthState::Other(format!("http {status}")));
        }
        let ty = v.get("type").and_then(Value::as_str).unwrap_or("");
        Ok(match ty {
            "multifactor" => {
                let mf = v.get("multifactor").cloned().unwrap_or(Value::Null);
                AuthState::Multifactor {
                    method: mf
                        .get("method")
                        .and_then(Value::as_str)
                        .unwrap_or("email")
                        .to_string(),
                    email: mf.get("email").and_then(Value::as_str).map(str::to_string),
                }
            }
            "success" | "healthy" => AuthState::LoggedIn,
            "auth" | "" => AuthState::NeedsCredentials,
            other => AuthState::Other(other.to_string()),
        })
    }

    pub fn patch_state(&self) -> Result<PatchState> {
        let (status, v) = self.get(&format!(
            "/patch-proxy/v2/patch-states/products/{PRODUCT}/patchlines/{PATCHLINE}"
        ))?;
        if status != 200 {
            return Err(anyhow!("patch state http {status}"));
        }
        let progress = v.get("progress").cloned().unwrap_or(Value::Null);
        Ok(PatchState {
            state: v
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            launchable: v
                .get("launchable")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            progress: progress
                .get("overallProgress")
                .and_then(Value::as_f64)
                .unwrap_or(0.0),
            phase: progress
                .get("phase")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        })
    }

    /// Ok(()) if eligible; Err(reason code) otherwise (e.g. eula_not_accepted).
    pub fn launch_eligibility(&self) -> Result<(), String> {
        match self.get(&format!(
            "/product-launcher/v1/products/{PRODUCT}/patchlines/{PATCHLINE}/eligibility"
        )) {
            Ok((200, _)) => Ok(()),
            Ok((s, v)) => Err(v
                .get("errorCode")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("http {s}"))),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Asks Riot Client to launch League — the same action as its Play button.
    pub fn launch_league(&self) -> Result<()> {
        let (status, v) = self.post_empty(&format!(
            "/product-launcher/v1/products/{PRODUCT}/patchlines/{PATCHLINE}"
        ))?;
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(anyhow!("launch failed: http {status} {v}"))
        }
    }
}
