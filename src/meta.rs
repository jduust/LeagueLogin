//! Per-account usage metadata (`accounts.json`), compatible with the C# app.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(rename_all = "PascalCase", default)]
pub struct Entry {
    pub last_used_utc: Option<DateTime<Utc>>,
    pub launch_count: u32,
}

#[derive(Default)]
pub struct Meta {
    map: BTreeMap<String, Entry>,
}

fn path() -> std::path::PathBuf {
    crate::paths::data_dir().join("accounts.json")
}

impl Meta {
    pub fn load() -> Self {
        let map = std::fs::read_to_string(path())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self { map }
    }

    fn save(&self) {
        if let Ok(t) = serde_json::to_string_pretty(&self.map) {
            let _ = std::fs::write(path(), t);
        }
    }

    fn key(&self, label: &str) -> Option<String> {
        self.map
            .keys()
            .find(|k| k.eq_ignore_ascii_case(label))
            .cloned()
    }

    pub fn get(&self, label: &str) -> Entry {
        self.key(label)
            .and_then(|k| self.map.get(&k).cloned())
            .unwrap_or_default()
    }

    pub fn record_launch(&mut self, label: &str) {
        let k = self.key(label).unwrap_or_else(|| label.to_string());
        let e = self.map.entry(k).or_default();
        e.last_used_utc = Some(Utc::now());
        e.launch_count += 1;
        self.save();
    }

    pub fn rename(&mut self, old: &str, new: &str) {
        if let Some(k) = self.key(old)
            && let Some(e) = self.map.remove(&k)
        {
            self.map.insert(new.to_string(), e);
            self.save();
        }
    }

    pub fn remove(&mut self, label: &str) {
        if let Some(k) = self.key(label) {
            self.map.remove(&k);
            self.save();
        }
    }
}

/// "just now", "3 min ago", "2 days ago"… (same wording as the C# app).
pub fn relative(t: DateTime<Utc>) -> String {
    let d = Utc::now() - t;
    let secs = d.num_seconds() as f64;
    let mins = secs / 60.0;
    let hours = mins / 60.0;
    let days = hours / 24.0;
    if secs < 0.0 {
        "in the future".into()
    } else if secs < 45.0 {
        "just now".into()
    } else if mins < 1.5 {
        "1 min ago".into()
    } else if mins < 60.0 {
        format!("{} min ago", mins as i64)
    } else if hours < 1.5 {
        "1 hr ago".into()
    } else if hours < 24.0 {
        format!("{} hr ago", hours as i64)
    } else if days < 1.5 {
        "yesterday".into()
    } else if days < 30.0 {
        format!("{} days ago", days as i64)
    } else if days < 60.0 {
        "1 month ago".into()
    } else if days < 365.0 {
        format!("{} months ago", (days / 30.0) as i64)
    } else {
        format!("{} yr ago", (days / 365.0) as i64)
    }
}
