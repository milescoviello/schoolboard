use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;

use anyhow::{anyhow, Context, Result};
use chrono_tz::Tz;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::timetable::Schedule;
use crate::util::root;

#[derive(Deserialize, Clone)]
#[serde(default)]
pub struct Config {
    pub port: u16,
    pub bind: String,
    pub bind_tailnet: bool,
    pub public_port: Option<u16>,
    pub auth: Auth,
    pub timezone: String,
    pub refresh_seconds: u32,
    pub sync_minutes: u64,
    pub due_soon_days: u64,
    pub walk_minutes: i64,
    pub theme: String,
    pub canvas: CanvasSettings,
    pub course_sites: Vec<Site>,
    pub course_site_refresh_hours: f64,
    pub dining: Dining,
    pub scribe_index: String,
    pub scribe_pod: String,
    pub desk: Desk,
    pub ics_feeds: Vec<Feed>,
    pub notify: Notify,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Auth {
    pub password_hash: String,
    pub session_secret: String,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct CanvasSettings {
    pub base_url: String,
    pub token: String,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Desk {
    pub log_dir: String,
    pub live_file: String,
    pub since: f64,
}

#[derive(Deserialize, Clone)]
pub struct Site {
    pub course: String,
    pub url: String,
}

#[derive(Deserialize, Clone)]
pub struct Feed {
    pub name: Option<String>,
    pub url: Option<String>,
}

#[derive(Deserialize, Clone)]
#[serde(default)]
pub struct Dining {
    pub name: String,
    pub site_id: String,
    pub location_id: String,
    pub url: String,
    pub days: u64,
    pub refresh_hours: f64,
    pub meal_from: BTreeMap<String, String>,
    pub marks: serde_json::Map<String, Value>,
}

#[derive(Deserialize, Clone)]
#[serde(default)]
pub struct Notify {
    pub enabled: bool,
    pub telegram_env: String,
    pub class_lead_minutes: i64,
    pub due_thresholds_hours: Vec<f64>,
    pub digest_hour: Option<u32>,
    pub weekly_hour: Option<u32>,
    pub quiet_start: Option<u32>,
    pub quiet_end: Option<u32>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            port: 8888,
            bind: "127.0.0.1".into(),
            bind_tailnet: true,
            public_port: Some(8889),
            auth: Auth::default(),
            timezone: String::new(),
            refresh_seconds: 60,
            sync_minutes: 15,
            due_soon_days: 10,
            walk_minutes: 10,
            theme: "light".into(),
            canvas: CanvasSettings::default(),
            course_sites: vec![],
            course_site_refresh_hours: 6.0,
            dining: Dining::default(),
            scribe_index: "~/Notes/.scribe/index.json".into(),
            scribe_pod: "~/scribe-pod".into(),
            desk: Desk::default(),
            ics_feeds: vec![],
            notify: Notify::default(),
        }
    }
}

impl Default for Dining {
    fn default() -> Self {
        let pairs = |list: [(&str, &str); 2]| list.map(|(k, v)| (k.to_string(), v.to_string()));
        Dining {
            name: String::new(),
            site_id: String::new(),
            location_id: String::new(),
            url: String::new(),
            days: 3,
            refresh_hours: 3.0,
            meal_from: pairs([("lunch", "10:30"), ("dinner", "16:30")]).into(),
            marks: pairs([("Vegan", "vg"), ("Vegetarian", "v")]).map(|(k, v)| (k, v.into())).into_iter().collect(),
        }
    }
}

impl Default for Notify {
    fn default() -> Self {
        Notify {
            enabled: true,
            telegram_env: "~/.config/schoolboard/telegram.env".into(),
            class_lead_minutes: 15,
            due_thresholds_hours: vec![24.0, 3.0],
            digest_hour: Some(8),
            weekly_hour: Some(18),
            quiet_start: Some(22),
            quiet_end: Some(7),
        }
    }
}

impl CanvasSettings {
    pub fn ready(&self) -> bool {
        !self.token.is_empty() && !self.base_url.is_empty()
    }
}

impl Config {
    pub fn load() -> Result<Config> {
        let mut config: Config = match fs::read_to_string(root().join("config.json")) {
            Ok(text) => serde_json::from_str(&text).context("config.json")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::default(),
            Err(e) => return Err(e).context("config.json"),
        };
        if let Ok(token) = std::env::var("SCHOOLBOARD_CANVAS_TOKEN") {
            config.canvas.token = token;
        }
        Ok(config)
    }

    pub fn tz(&self, schedule: &Schedule) -> Result<Tz> {
        let names = [Some(self.timezone.as_str()), schedule.timezone.as_deref()];
        let name = names.into_iter().flatten().find(|name| !name.is_empty()).unwrap_or("UTC");
        name.parse().map_err(|_| anyhow!("unknown timezone {name}"))
    }
}

pub fn save(section: &str, key: &str, value: &str) -> Result<()> {
    let path = root().join("config.json");
    let mut file: Value = match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).context("config.json")?,
        Err(_) => json!({}),
    };
    file[section][key] = value.into();
    let temp = root().join(".config.json.tmp");
    let mut out = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temp)?;
    writeln!(out, "{}", serde_json::to_string_pretty(&file)?)?;
    Ok(fs::rename(temp, path)?)
}

pub fn load_schedule() -> Result<Schedule> {
    let text = fs::read_to_string(root().join("schedule.json")).context("schedule.json")?;
    serde_json::from_str(&text).context("schedule.json")
}
