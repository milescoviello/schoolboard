use std::fmt::Display;
use std::io::Read;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{anyhow, Result};
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use regex::Regex;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

pub type Local = DateTime<Tz>;

pub const USER_AGENT: &str = "schoolboard/1.0 (personal dashboard)";

macro_rules! re {
    ($pattern:expr) => {{
        static RE: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new($pattern).unwrap());
        &*RE
    }};
}
pub(crate) use re;

pub fn root() -> PathBuf {
    std::env::var_os("SCHOOLBOARD_DIR").map_or_else(|| expand("~/schoolboard"), PathBuf::from)
}

pub fn expand(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

pub fn iso<Z: TimeZone>(at: &DateTime<Z>) -> String
where
    Z::Offset: Display,
{
    // The same text Python wrote: the database compares these as strings.
    let format = if at.nanosecond() / 1000 == 0 { "%Y-%m-%dT%H:%M:%S%:z" } else { "%Y-%m-%dT%H:%M:%S%.6f%:z" };
    at.format(format).to_string()
}

pub fn iso_seconds(at: &Local) -> String {
    at.format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

pub fn now_iso() -> String {
    iso(&Utc::now())
}

pub fn parse_stamp(text: &str) -> Option<(NaiveDateTime, Option<FixedOffset>)> {
    let text = text.trim();
    if let Ok(at) = DateTime::parse_from_rfc3339(text) {
        return Some((at.naive_local(), Some(*at.offset())));
    }
    ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M"]
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(text, format).ok())
        .or_else(|| Some(parse_day(text)?.and_time(NaiveTime::MIN)))
        .map(|at| (at, None))
}

pub fn parse_utc(text: &str) -> Option<DateTime<Utc>> {
    let (at, offset) = parse_stamp(text)?;
    Some(match offset {
        Some(offset) => offset.from_local_datetime(&at).single()?.to_utc(),
        None => at.and_utc(),
    })
}

pub fn parse_day(text: &str) -> Option<NaiveDate> {
    (text.len() == 10).then(|| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok())?
}

pub fn at_time(day: NaiveDate, time: NaiveTime, tz: Tz) -> Local {
    let local = day.and_time(time);
    // A time the clocks skip in spring has no instant of its own.
    tz.from_local_datetime(&local).earliest().unwrap_or_else(|| tz.from_utc_datetime(&local))
}

pub fn clock(at: &Local) -> String {
    at.format("%-I:%M %p").to_string().to_lowercase()
}

pub fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            c => out.push(c),
        }
    }
    out
}

pub fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn cut(text: &str, chars: usize) -> String {
    text.chars().take(chars).collect()
}

pub fn alnum_upper(text: &str) -> String {
    text.to_uppercase().chars().filter(char::is_ascii_alphanumeric).collect()
}

pub fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

pub fn short_number(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let decimals = (5 - value.abs().log10().floor() as i32).max(0) as usize;
    let text = format!("{value:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').into()
    } else {
        text
    }
}

pub fn load_json(name: &str) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(root().join(name)).ok()?).ok()
}

pub fn save_json(name: &str, value: &impl serde::Serialize) -> Result<()> {
    Ok(std::fs::write(root().join(name), serde_json::to_string_pretty(value)?)?)
}

pub fn or_default<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(input: D) -> Result<T, D::Error> {
    Ok(Option::deserialize(input)?.unwrap_or_default())
}

pub fn usable<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned>(input: D) -> Result<Vec<T>, D::Error> {
    let values: Option<Vec<Value>> = Option::deserialize(input)?;
    Ok(values.unwrap_or_default().into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

static AGENT: LazyLock<ureq::Agent> =
    LazyLock::new(|| ureq::AgentBuilder::new().timeout(Duration::from_secs(25)).user_agent(USER_AGENT).build());

pub fn http() -> &'static ureq::Agent {
    &AGENT
}

pub fn body_text(response: ureq::Response) -> Result<String> {
    let mut body = Vec::new();
    response.into_reader().take(50_000_000).read_to_end(&mut body)?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

pub fn fetch_text(url: &str) -> Result<String> {
    body_text(http().get(url).call().map_err(|e| anyhow!("{e}"))?)
}

pub fn strip_tags(html: &str) -> String {
    let tags: &Regex = re!(r"(?s)<[^>]+>");
    tags.replace_all(html, " ").into_owned()
}
