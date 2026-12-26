use anyhow::Result;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::config::Site;
use crate::util::{fetch_text, load_json, now_iso, re, save_json, squash, strip_tags};

const CACHE: &str = "coursesite.json";

#[derive(Serialize, Deserialize, Clone)]
pub struct Entry {
    pub date: String,
    pub kind: String,
    pub label: String,
    pub url: Option<String>,
}

fn absolute(base: &str, href: &str) -> String {
    match url::Url::parse(base).and_then(|base| base.join(href)) {
        Ok(url) if href.starts_with('/') => url.into(),
        _ => href.into(),
    }
}

fn parse_calendar(page: &str, base: &str) -> Vec<Entry> {
    let cell = re!(r#"(?s)<td[^>]*data-year="(\d+)"[^>]*data-month="(\w+)"[^>]*data-day="(\d+)"[^>]*>(.*?)</td>"#);
    let mut out = vec![];
    for cell in cell.captures_iter(page) {
        let day = format!("{} {} {}", &cell[1], &cell[2], &cell[3]);
        let Ok(date) = NaiveDate::parse_from_str(&day, "%Y %B %d") else { continue };
        for part in cell[4].split(r#"<div class="day-"#).skip(1) {
            let Some((class, inner)) = part.split_once("\">") else { continue };
            let kind = match class {
                "lecture" => "class",
                "lab" => "lab",
                "hw" => "homework",
                "holiday-name" => "holiday",
                _ => continue,
            };
            let inner = inner.split("</div></div>").next().unwrap_or(inner);
            let label = squash(&html_escape::decode_html_entities(&strip_tags(inner)));
            if label.is_empty() {
                continue;
            }
            let url = re!(r#"href="([^"]+)""#).captures(inner).map(|href| absolute(base, &href[1]));
            out.push(Entry { date: date.to_string(), kind: kind.into(), label, url });
        }
    }
    out
}

pub fn refresh(sites: &[Site]) -> Result<(String, usize)> {
    let old = load_json(CACHE).unwrap_or_default();
    let (mut kept, mut notes, mut fetched) = (Map::new(), vec![], 0);
    for Site { course, url } in sites {
        let entries = fetch_text(url).map(|page| parse_calendar(&page, url));
        let why = match entries {
            Ok(entries) if !entries.is_empty() => {
                notes.push(format!("{course}: {}", entries.len()));
                kept.insert(course.clone(), json!({"url": url, "entries": entries}));
                fetched += 1;
                continue;
            }
            Ok(_) => "nothing parsed, keeping the last copy".into(),
            Err(e) => format!("failed ({e})"),
        };
        if let Some(last) = old["sites"].get(course) {
            kept.insert(course.clone(), last.clone());
        }
        notes.push(format!("{course}: {why}"));
    }
    if fetched > 0 {
        save_json(CACHE, &json!({"fetched_at": now_iso(), "sites": kept}))?;
    }
    Ok((if notes.is_empty() { "no course sites configured".into() } else { notes.join(", ") }, fetched))
}

pub fn entries_for(day: NaiveDate) -> Vec<(String, Entry)> {
    let cache = load_json(CACHE).unwrap_or_default();
    let day = day.to_string();
    let mut out = vec![];
    for (course, site) in cache["sites"].as_object().into_iter().flatten() {
        for entry in site["entries"].as_array().into_iter().flatten().cloned().filter_map(entry) {
            if entry.date == day {
                out.push((course.clone(), entry));
            }
        }
    }
    out
}

fn entry(value: Value) -> Option<Entry> {
    serde_json::from_value(value).ok()
}
