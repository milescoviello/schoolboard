use std::fmt::Write;

use anyhow::{bail, Result};
use chrono::{DateTime, Datelike, Days, NaiveTime, TimeDelta, Timelike, Utc};
use rusqlite::{params, OptionalExtension};

use crate::config::{Config, Notify};
use crate::desk;
use crate::lectures::{self, Lecture, Links};
use crate::status;
use crate::store::{Item, Store};
use crate::timetable::{Meeting, Schedule};
use crate::util::{at_time, clock, expand, http, now_iso, short_number, Local};

pub struct Telegram {
    token: String,
    chat: String,
}

impl Telegram {
    pub fn load(settings: &Notify) -> Telegram {
        let text = std::fs::read_to_string(expand(&settings.telegram_env)).unwrap_or_default();
        let value = |name: &str| {
            let line = text.lines().find_map(|line| line.trim().strip_prefix(name)?.trim_start().strip_prefix('='));
            line.unwrap_or_default().trim().trim_matches(['"', '\'']).to_string()
        };
        Telegram { token: value("TELEGRAM_BOT_TOKEN"), chat: value("TELEGRAM_CHAT_ID") }
    }

    fn ready(&self) -> bool {
        !self.token.is_empty() && !self.chat.is_empty()
    }

    pub fn send(&self, text: &str) -> Result<()> {
        if !self.ready() {
            bail!("telegram credentials missing");
        }
        let form = [
            ("chat_id", self.chat.as_str()),
            ("text", text),
            ("parse_mode", "HTML"),
            ("disable_web_page_preview", "true"),
        ];
        match http().post(&format!("https://api.telegram.org/bot{}/sendMessage", self.token)).send_form(&form) {
            Ok(_) => Ok(()),
            Err(ureq::Error::Status(code, _)) => bail!("HTTP {code}"),
            // Its own message holds the URL, and the URL holds the token.
            Err(ureq::Error::Transport(why)) => bail!("{}", why.kind()),
        }
    }
}

struct Message {
    key: String,
    text: String,
    even_at_night: bool,
}

fn esc(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn due_text(due: &Local, now: &Local) -> String {
    let left = *due - *now;
    let (day, today) = (due.date_naive(), now.date_naive());
    if left < TimeDelta::hours(1) {
        format!("in {} min", left.num_minutes().max(0))
    } else if day == today {
        format!("today {}", clock(due))
    } else if day == today + Days::new(1) {
        format!("tomorrow {}", clock(due))
    } else {
        due.format("%a %-I:%M %p").to_string().to_lowercase()
    }
}

fn quiet_window(settings: &Notify, at: &Local) -> Option<(Local, Local)> {
    let (start, end) = (settings.quiet_start?, settings.quiet_end?);
    let wraps = start > end;
    let inside = if wraps { at.hour() >= start || at.hour() < end } else { (start..end).contains(&at.hour()) };
    if !inside {
        return None;
    }
    let hour = |day, hour| Some(at_time(day, NaiveTime::from_hms_opt(hour, 0, 0)?, at.timezone()));
    let first = at.date_naive() - Days::new(u64::from(wraps && at.hour() < end));
    Some((hour(first, start)?, hour(first + Days::new(wraps.into()), end)?))
}

/// A warning due at night goes out just before it: held until morning, the deadline could pass first.
fn send_time(settings: &Notify, ideal: Local) -> Local {
    quiet_window(settings, &ideal).map_or(ideal, |(start, _)| ideal.min(start - TimeDelta::minutes(5)))
}

fn title(item: &Item, links: &Links) -> String {
    let said = if item.source == lectures::SOURCE {
        " <i>(said in class)</i>"
    } else if links.contains_key(&item.id) {
        " <i>(also said in class)</i>"
    } else {
        ""
    };
    format!("{}{said}", esc(&item.title))
}

fn recap(taught: &[Lecture], links: &Links, work: &[Item], meeting: &Meeting, now: &Local) -> Result<String> {
    let mut out = String::new();
    let last = lectures::last_before(taught, meeting.code(), meeting.start.to_utc());
    if let Some(last) = last.filter(|last| now.to_utc() - last.started() <= TimeDelta::days(21)) {
        let which = last.lecture.map(|n| format!(", Lec {n}")).unwrap_or_default();
        write!(out, "\n\nLast time ({}{which}): {}", last.date.format("%a"), esc(&last.topic))?;
        for point in &last.recap {
            write!(out, "\n• {}", esc(point))?;
        }
    }
    let today = |item: &&Item| {
        let due = item.due().map(|due| due.with_timezone(&now.timezone()));
        item.course == meeting.code() && due.is_some_and(|due| due > *now && due.date_naive() == meeting.day)
    };
    for (n, item) in work.iter().filter(today).take(4).enumerate() {
        let due = item.due().unwrap_or_default().with_timezone(&now.timezone());
        let head = if n == 0 { "\n\n<b>Due today</b>" } else { "" };
        write!(out, "{head}\n• {} {}", clock(&due), title(item, links))?;
        for said in links.get(&item.id).into_iter().flatten().take(2) {
            write!(out, "\n   ↳ {}", esc(&said.what))?;
        }
    }
    Ok(out)
}

/// Once a deadline has moved its key carries the new date, so an extension gets its warnings again, unless the plain
/// warning went out after the move and was already about the new date.
fn due_key(store: &Store, item: &Item, hours: f64) -> Result<String> {
    let key = format!("due:{}:{}h", item.id, hours as i64);
    if item.prev_due_utc.is_none() {
        return Ok(key);
    }
    let sent: Option<String> =
        store.0.query_row("SELECT sent_at FROM notifications WHERE key = ?", [&key], |r| r.get(0)).optional()?;
    let about_the_new_date = sent.is_some() && item.due_changed_at.is_some() && sent > item.due_changed_at;
    Ok(if about_the_new_date { key } else { format!("{key}:{}", item.due_utc.as_deref().unwrap_or_default()) })
}

fn messages(store: &Store, schedule: &Schedule, config: &Config, now: &Local) -> Result<Vec<Message>> {
    let settings = &config.notify;
    let (today, tz) = (now.date_naive(), now.timezone());
    let taught = lectures::load(config).unwrap_or_default();
    let links = lectures::links(store);
    let work = store.upcoming(now.to_utc(), 60)?;
    let mut out = vec![];
    for meeting in schedule.meetings_on(today, tz) {
        let minutes = meeting.minutes_until(now);
        if (1..=settings.class_lead_minutes).contains(&minutes) {
            let text = format!(
                "<b>{}</b> in {minutes} min\n{} · {}{}",
                esc(meeting.code()),
                esc(&meeting.course.room),
                clock(&meeting.start),
                recap(&taught, &links, &work, &meeting, now)?
            );
            out.push(Message { key: format!("class:{}:{today}", meeting.code()), text, even_at_night: false });
        }
    }
    let mut thresholds = settings.due_thresholds_hours.clone();
    thresholds.sort_by(f64::total_cmp);
    let night_ends = quiet_window(settings, now).map(|(_, end)| end);
    for item in &work {
        let Some(due) = item.due().map(|due| due.with_timezone(&tz)).filter(|due| due > now) else { continue };
        let before = |hours: f64| send_time(settings, due - TimeDelta::seconds((hours * 3600.0) as i64));
        // Tightest first, or the 24 h warning would always match and the 3 h one never go out.
        if let Some(hours) = thresholds.iter().find(|hours| *now >= before(**hours)) {
            let text = format!("<b>Due {}</b>\n{}\n{}", due_text(&due, now), title(item, &links), esc(&item.course));
            let even_at_night = night_ends.is_none_or(|end| due <= end);
            out.push(Message { key: due_key(store, item, *hours)?, text, even_at_night });
        }
    }
    // The day turns over when quiet hours end: at midnight, a source still stale was pushed at 00:00 every night.
    let day = (now.naive_local() - TimeDelta::hours(settings.quiet_end.unwrap_or(0).into())).date();
    for source in status::sources(config, store).iter().filter(|source| source.stale) {
        let note = if source.note.is_empty() { String::new() } else { format!("\n{}", esc(&source.note)) };
        let text = format!("<b>{} has gone quiet</b>\nLast update {}.{note}", source.name, source.label());
        out.push(Message { key: format!("stale:{}:{day}", source.name), text, even_at_night: true });
    }
    if today.weekday() == chrono::Weekday::Sun && settings.weekly_hour.is_some_and(|hour| now.hour() >= hour) {
        let text = weekly(config, schedule, &work, &taught, &links, now)?;
        out.push(Message { key: format!("weekly:{today}"), text, even_at_night: false });
    }
    if settings.digest_hour.is_some_and(|hour| now.hour() >= hour) {
        let text = digest(schedule, &work, &links, now)?;
        out.push(Message { key: format!("digest:{today}"), text, even_at_night: false });
    }
    Ok(out)
}

fn weekly(
    config: &Config,
    schedule: &Schedule,
    work: &[Item],
    taught: &[Lecture],
    links: &Links,
    now: &Local,
) -> Result<String> {
    let (today, tz) = (now.date_naive(), now.timezone());
    let mut out = format!("<b>Week of {}</b>", (today + Days::new(1)).format("%-d %B"));
    for day in (1..=5).map(|n| today + Days::new(n)) {
        let codes: Vec<_> = schedule.meetings_on(day, tz).iter().map(|m| m.code().to_string()).collect();
        let what = schedule.no_class_reason(day).unwrap_or_else(|| {
            if codes.is_empty() {
                "clear".into()
            } else {
                codes.join(" ")
            }
        });
        write!(out, "\n  {}  {}", day.format("%a"), esc(&what))?;
    }
    let ends = now.checked_add_days(Days::new(8)).unwrap_or(*now);
    let due = |item: &Item| Some((item.due()?.with_timezone(&tz), title(item, links)));
    let due: Vec<_> = work.iter().filter_map(due).filter(|(at, _)| now < at && *at <= ends).collect();
    if !due.is_empty() {
        write!(out, "\n\n<b>{} due this week</b>", due.len())?;
    }
    for (at, title) in due.iter().take(10) {
        write!(out, "\n  {} &mdash; {title}", at.format("%a"))?;
    }
    let mut past: Vec<_> =
        taught.iter().filter(|l| (now.to_utc() - TimeDelta::days(7)..now.to_utc()).contains(&l.started())).collect();
    past.sort_by_key(|lecture| lecture.started());
    if !past.is_empty() {
        out += "\n\n<b>Last week in class</b>";
    }
    for lecture in past {
        let which = lecture.lecture.map(|n| format!(" Lec {n}")).unwrap_or_default();
        let topic = if lecture.topic.is_empty() { "recorded, no notes yet" } else { &lecture.topic };
        write!(out, "\n  {} {}{which} &mdash; {}", lecture.date.format("%a"), esc(&lecture.course), esc(topic))?;
    }
    if let Some(desk) = desk::summary(config, now).filter(|desk| desk.total >= 60.0) {
        let most = desk.week.iter().rev().max_by(|a, b| a.1.total_cmp(&b.1));
        let most = most.map(|(day, seconds)| format!("  (most on {}, {})", day.format("%a"), desk::hours(*seconds)));
        write!(out, "\n\n<b>At the desk this week:</b> {}{}", desk::hours(desk.total), most.unwrap_or_default())?;
    }
    Ok(out)
}

fn digest(schedule: &Schedule, work: &[Item], links: &Links, now: &Local) -> Result<String> {
    let (today, tz) = (now.date_naive(), now.timezone());
    let mut out = format!("<b>{}</b>", now.format("%A %B %-d"));
    let meetings = schedule.meetings_on(today, tz);
    match schedule.no_class_reason(today) {
        Some(reason) => write!(out, "\n{} — no classes.", esc(&reason))?,
        None if meetings.is_empty() => out += "\nNo classes today.",
        None => {}
    }
    for m in meetings {
        let start = m.start.format("%-I:%M").to_string();
        write!(out, "\n  {start:>5}  {} · {}", esc(m.code()), esc(&m.course.room))?;
    }
    let soon = |due: &DateTime<Utc>| *due > *now && *due - now.to_utc() <= TimeDelta::hours(48);
    let soon: Vec<_> = work.iter().filter_map(|i| Some((i.due().filter(soon)?.with_timezone(&tz), i))).collect();
    if !soon.is_empty() {
        out += "\n\n<b>Due in the next 48h</b>";
    }
    for (due, item) in soon.iter().take(8) {
        write!(out, "\n  {} — {} ({})", due_text(due, now), title(item, links), esc(&item.course))?;
    }
    Ok(out)
}

pub fn was_sent(store: &Store, key: &str) -> Result<bool> {
    Ok(store.0.prepare("SELECT 1 FROM notifications WHERE key = ?")?.exists([key])?)
}

pub fn mark_sent(store: &Store, key: &str, text: &str) -> Result<()> {
    let row = params![key, now_iso(), text];
    store.0.execute("INSERT OR REPLACE INTO notifications (key, sent_at, text) VALUES (?, ?, ?)", row)?;
    Ok(())
}

pub fn tick(store: &Store, schedule: &Schedule, config: &Config, now: &Local, force: bool) -> Result<String> {
    if !config.notify.enabled {
        return Ok("notifications disabled".into());
    }
    let mut fresh = vec![];
    for message in messages(store, schedule, config, now)? {
        if !was_sent(store, &message.key)? {
            fresh.push(message);
        }
    }
    if fresh.is_empty() {
        return Ok("nothing to send".into());
    }
    let primed = store.meta("notify_primed").unwrap_or(false);
    store.set_meta("notify_primed", &true)?;
    if !force && !primed {
        for message in &fresh {
            mark_sent(store, &message.key, "(primed, not sent)")?;
        }
        return Ok(format!("primed {} existing items without sending", fresh.len()));
    }
    let all = fresh.len();
    if quiet_window(&config.notify, now).is_some() {
        fresh.retain(|message| message.even_at_night);
        if fresh.is_empty() {
            return Ok(format!("quiet hours; holding {all}"));
        }
    }
    let bot = Telegram::load(&config.notify);
    let mut failed = None;
    let mut sent = 0;
    for message in &fresh {
        match bot.send(&message.text) {
            Ok(()) => {
                mark_sent(store, &message.key, &message.text)?;
                sent += 1;
            }
            Err(e) => failed = Some(e.to_string()),
        }
    }
    store.set_meta("notify_error", &failed)?;
    let trouble = failed.map(|why| format!(", {} failed ({why})", fresh.len() - sent)).unwrap_or_default();
    Ok(format!("sent {sent}{trouble}"))
}

pub fn thresholds(settings: &Notify) -> String {
    settings.due_thresholds_hours.iter().map(|hours| short_number(*hours)).collect::<Vec<_>>().join(", ")
}

pub fn preview(store: &Store, schedule: &Schedule, config: &Config, now: &Local) -> Result<String> {
    let all = messages(store, schedule, config, now)?;
    Ok(all.iter().map(|m| format!("[{} {}]\n{}\n", m.key, m.even_at_night, m.text)).collect())
}
