use std::collections::{HashMap, HashSet};

use anyhow::Result;
use chrono::{DateTime, Datelike, Days, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Utc};
use chrono_tz::Tz;

use crate::config::Feed;
use crate::store::Item;
use crate::util::{at_time, fetch_text, iso, Local};

/// All-day events sit at the end of their day: at midnight they dropped off the list before the day began.
pub const ALL_DAY: NaiveTime = NaiveTime::from_hms_opt(23, 59, 59).unwrap();

#[derive(Default, Clone)]
struct Event {
    uid: Option<String>,
    summary: Option<String>,
    location: Option<String>,
    start: Option<Local>,
    rule: Option<HashMap<String, String>>,
    cancelled: bool,
    skipped: Vec<Local>,
    replaces: Option<Local>,
}

fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for line in text.lines() {
        match (line.strip_prefix([' ', '\t']), out.last_mut()) {
            (Some(rest), Some(last)) => last.push_str(rest),
            _ => out.push(line.into()),
        }
    }
    out
}

fn unescape(text: &str) -> String {
    text.replace("\\n", "\n")
        .replace("\\N", "\n")
        .replace("\\,", ",")
        .replace("\\;", ";")
        .replace("\\\\", "\\")
        .trim()
        .into()
}

fn split_unquoted(text: &str, separator: char) -> Vec<&str> {
    let mut quoted = false;
    text.split(|c| {
        quoted ^= c == '"';
        c == separator && !quoted
    })
    .collect()
}

/// Outlook publishes Windows zone names, and Exchange sometimes "(UTC-08:00) Pacific Time (US & Canada)".
fn zone(name: &str, default: Tz) -> Tz {
    let low = name.to_lowercase();
    let known = [
        ("us mountain standard", Tz::America__Phoenix),
        ("gmt standard", Tz::Europe__London),
        ("pacific", Tz::America__Los_Angeles),
        ("eastern", Tz::America__New_York),
        ("central", Tz::America__Chicago),
        ("mountain", Tz::America__Denver),
    ];
    let windows = |(label, _): &&(&str, Tz)| {
        low.contains(&format!("{label} time")) || low.contains(&format!("{label} standard time"))
    };
    name.parse().ok().or_else(|| known.iter().find(windows).map(|(_, tz)| *tz)).unwrap_or(default)
}

fn stamp(value: &str, zone_name: &str, default: Tz) -> Option<Local> {
    let value = value.trim();
    if let Ok(day) = NaiveDate::parse_from_str(value, "%Y%m%d") {
        return Some(at_time(day, ALL_DAY, default));
    }
    let (value, tz) = match value.strip_suffix('Z') {
        Some(value) => (value, Tz::UTC),
        None => (value, zone(zone_name, default)),
    };
    let at = NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S").ok()?;
    Some(at_time(at.date(), at.time(), tz))
}

fn parse(text: &str, tz: Tz) -> Vec<Event> {
    let (mut events, mut current): (Vec<Event>, Option<Event>) = (vec![], None);
    for line in unfold(text) {
        match line.trim().to_uppercase().as_str() {
            "BEGIN:VEVENT" => current = Some(Event::default()),
            "END:VEVENT" => events.extend(current.take().filter(|event| event.start.is_some())),
            _ => {
                if let Some(event) = &mut current {
                    property(event, &line, tz);
                }
            }
        }
    }
    events
}

fn property(event: &mut Event, line: &str, tz: Tz) {
    let head = split_unquoted(line, ':')[0];
    let Some(value) = line.get(head.len() + 1..) else { return };
    let parts = split_unquoted(head, ';');
    let zone_name = parts.iter().find_map(|p| p.strip_prefix("TZID=")).unwrap_or_default().trim_matches('"');
    let at = |value: &str| stamp(value, zone_name, tz);
    match parts[0].to_uppercase().as_str() {
        "UID" => event.uid = Some(value.trim().into()),
        "SUMMARY" => event.summary = Some(unescape(value)),
        "LOCATION" => event.location = Some(unescape(value)),
        "DTSTART" => event.start = at(value),
        "RECURRENCE-ID" => event.replaces = at(value),
        "EXDATE" => event.skipped.extend(value.split(',').filter_map(at)),
        "STATUS" => event.cancelled = value.trim().eq_ignore_ascii_case("cancelled"),
        "RRULE" => {
            let pairs = value.trim().split(';').filter_map(|pair| pair.split_once('='));
            event.rule = Some(pairs.map(|(k, v)| (k.to_uppercase(), v.to_string())).collect());
        }
        _ => {}
    }
}

fn expand(event: &Event, start: DateTime<Utc>, end: DateTime<Utc>) -> Vec<DateTime<Utc>> {
    let Some(first) = event.start else { return vec![] };
    let skip: HashSet<_> = event.skipped.iter().map(DateTime::to_utc).collect();
    let keep = |at: &DateTime<Utc>| start <= *at && *at <= end && !skip.contains(at);
    let single = || Some(first.to_utc()).into_iter().filter(keep).collect();
    let Some(rule) = &event.rule else { return single() };
    let get = |key: &str| rule.get(key).map(String::as_str).unwrap_or_default();
    let every: u32 = get("INTERVAL").parse().ok().filter(|n| *n > 0).unwrap_or(1);
    let monthly = match get("FREQ").to_uppercase().as_str() {
        "DAILY" | "WEEKLY" => false,
        "MONTHLY" if ["BYDAY", "BYMONTHDAY", "BYSETPOS"].iter().all(|key| get(key).is_empty()) => true,
        _ => return single(),
    };
    let weekly = get("FREQ").eq_ignore_ascii_case("WEEKLY");
    let count = get("COUNT").parse().unwrap_or(usize::MAX);
    let until = stamp(get("UNTIL"), "", first.timezone()).map_or(end, |at| at.to_utc().min(end));
    let mut days: Vec<u64> = get("BYDAY")
        .split(',')
        .filter_map(|day| ["MO", "TU", "WE", "TH", "FR", "SA", "SU"].iter().position(|d| day.ends_with(d)))
        .map(|n| n as u64)
        .collect();
    days.sort_unstable();
    let from = first.date_naive();
    let step = |n: u32| {
        // From the first date each time, so a monthly 31st comes back to the 31st after a short month.
        if monthly {
            return from.checked_add_months(Months::new(n * every)).into_iter().collect::<Vec<_>>();
        }
        let day = from + Days::new((n * every * if weekly { 7 } else { 1 }).into());
        if weekly && !days.is_empty() {
            let monday = day - Days::new(day.weekday().num_days_from_monday().into());
            return days.iter().map(|offset| monday + Days::new(*offset)).collect();
        }
        vec![day]
    };
    (0..20_000)
        .flat_map(step)
        .map(|day| at_time(day, first.time(), first.timezone()).to_utc())
        .filter(|at| *at >= first.to_utc())
        .take_while(|at| *at <= until)
        .take(count)
        .filter(keep)
        .take(200)
        .collect()
}

pub struct Calendar {
    pub items: Vec<Item>,
    pub note: String,
    pub clean: Vec<String>,
}

pub fn collect(feeds: &[Feed], tz: Tz) -> Result<Calendar> {
    let (start, end) = (Utc::now() - TimeDelta::days(1), Utc::now() + TimeDelta::days(45));
    let mut out = Calendar { items: vec![], note: String::new(), clean: vec![] };
    let (mut notes, mut names) = (vec![], HashSet::new());
    for feed in feeds {
        let Some(url) = feed.url.as_deref().filter(|url| !url.is_empty()) else { continue };
        let base = feed.name.as_deref().filter(|name| !name.is_empty()).unwrap_or("Calendar");
        // Two feeds with one name would share row ids, and one's clean fetch would delete the other's rows.
        let numbered = (2..).map(|n| format!("{base} {n}"));
        let name = std::iter::once(base.to_string()).chain(numbered).find(|name| names.insert(name.clone()));
        let name = name.unwrap_or_default();
        let events = match fetch_text(url) {
            Ok(text) => parse(&text, tz),
            Err(e) => {
                notes.push(format!("{name}: failed ({e})"));
                continue;
            }
        };
        let before = out.items.len();
        for event in events.iter().filter(|event| !event.cancelled) {
            let mut event = event.clone();
            if event.replaces.is_some() {
                event.rule = None;
            } else {
                event.skipped.extend(events.iter().filter(|other| other.uid == event.uid).filter_map(|o| o.replaces));
            }
            out.items.extend(expand(&event, start, end).into_iter().map(|at| appointment(&name, &event, at)));
        }
        notes.push(format!("{name}: {}", out.items.len() - before));
        out.clean.push(name);
    }
    out.note = if notes.is_empty() { "no calendar feeds configured".into() } else { notes.join("; ") };
    Ok(out)
}

fn appointment(name: &str, event: &Event, at: DateTime<Utc>) -> Item {
    let uid = event.uid.as_deref().or(event.summary.as_deref()).unwrap_or("?");
    Item {
        id: format!("ics:{name}:{uid}:{}", iso(&at)),
        source: "ics".into(),
        kind: "appointment".into(),
        course: name.into(),
        title: event.summary.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| "(untitled)".into()),
        due_utc: Some(iso(&at)),
        body: event.location.clone(),
        ..Item::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_weekly_class_keeps_its_hour_across_the_clock_change_and_its_exceptions() {
        let text = "BEGIN:VEVENT\r\nUID:a\r\nSUMMARY:Club\\, weekly\r\n\
                    DTSTART;TZID=\"Pacific Standard Time\":20261026T100000\r\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE;COUNT=5\r\n\
                    EXDATE;TZID=America/Los_Angeles:20261028T100000\r\nEND:VEVENT\r\n";
        let events = parse(text, Tz::UTC);
        assert_eq!(events[0].summary.as_deref(), Some("Club, weekly"));
        let window = |day| NaiveDate::from_ymd_opt(2026, day, 1).unwrap().and_time(NaiveTime::MIN).and_utc();
        let got: Vec<_> = expand(&events[0], window(10), window(12)).iter().map(iso).collect();
        let want = [
            "2026-10-26T17:00:00+00:00",
            "2026-11-02T18:00:00+00:00",
            "2026-11-04T18:00:00+00:00",
            "2026-11-09T18:00:00+00:00",
        ];
        assert_eq!(got, want);
    }
}
