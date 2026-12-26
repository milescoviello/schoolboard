use chrono::Utc;
use serde_json::Value;

use crate::config::Config;
use crate::store::Store;
use crate::util::{load_json, parse_utc};

pub struct Source {
    pub name: &'static str,
    age: Option<f64>,
    pub stale: bool,
    pub note: String,
}

fn age(stamp: Option<String>) -> Option<f64> {
    Some((Utc::now() - parse_utc(&stamp?)?).as_seconds_f64())
}

fn file_age(name: &str, key: &str) -> Option<f64> {
    age(load_json(name)?.get(key).and_then(Value::as_str).map(String::from))
}

impl Source {
    pub fn label(&self) -> String {
        let Some(minutes) = self.age.map(|age| (age / 60.0).floor() as i64) else { return "never".into() };
        match minutes {
            i64::MIN..1 => "just now".into(),
            1..90 => format!("{minutes} min ago"),
            90..2880 => format!("{}h ago", minutes / 60),
            _ => format!("{}d ago", minutes / 1440),
        }
    }
}

pub fn sources(config: &Config, store: &Store) -> Vec<Source> {
    let older = |age: Option<f64>, hours: f64| age.is_some_and(|age| age > hours * 3600.0);
    let canvas = age(store.meta("canvas_ok_at"));
    let error: String = store.meta("last_sync_error").unwrap_or_default();
    let mail = file_age("mail.json", "generated_at");
    let site = file_age("coursesite.json", "fetched_at");
    let mut out = vec![
        Source {
            name: "Canvas",
            age: canvas,
            stale: older(canvas, config.sync_minutes as f64 / 20.0) || (canvas.is_none() && !error.is_empty()),
            note: error,
        },
        Source {
            name: "Mail",
            age: mail,
            stale: mail.is_none() || older(mail, 3.0),
            note: if mail.is_none() { "pushed from the mail host".into() } else { String::new() },
        },
        Source {
            name: "Course site",
            age: site,
            stale: older(site, config.course_site_refresh_hours * 3.0),
            note: String::new(),
        },
    ];
    if !config.dining.location_id.is_empty() {
        let dining = file_age("dining.json", "fetched_at");
        out.push(Source { name: "Dining", age: dining, stale: older(dining, 24.0), note: String::new() });
    }
    if !config.ics_feeds.is_empty() {
        let ics = age(store.meta("ics_at"));
        out.push(Source { name: "Calendar", age: ics, stale: ics.is_none() || older(ics, 6.0), note: String::new() });
    }
    out.sort_by(|a, b| {
        let rank = |s: &Source| (s.stale, s.age.unwrap_or(f64::INFINITY));
        let (a, b) = (rank(a), rank(b));
        b.0.cmp(&a.0).then(b.1.total_cmp(&a.1))
    });
    out
}
