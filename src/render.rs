use std::collections::{HashMap, HashSet};

use chrono::{Datelike, Days, NaiveDate, TimeDelta, Timelike};
use serde_json::Value;

use crate::config::{Config, Dining};
use crate::desk::Summary;
use crate::dining::{self, Menus};
use crate::lectures::{self, Links};
use crate::status::Source;
use crate::store::Item;
use crate::timetable::{monday_of, Meeting, Schedule, Status};
use crate::util::{alnum_upper, at_time, clock, esc, plural, re, short_number, Local};
use crate::{coursesite, desk, ics};

const CSS: &str = include_str!("../assets/style.css");
const DARK_CSS: &str = include_str!("../assets/dark.css");
const RELOAD: &str = include_str!("../assets/reload.html");
pub const ICON: &str = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'%3E\
    %3Crect width='32' height='32' rx='8' fill='%2316182A'/%3E%3Ccircle cx='16' cy='16' r='6' fill='%235FB3A1'/%3E%3C/svg%3E";
pub const SECTIONS: [&str; 3] = ["due", "mine", "finished"];

pub struct Colours(HashMap<String, usize>);

impl Colours {
    pub fn new(schedule: &Schedule) -> Colours {
        Colours(schedule.courses.iter().enumerate().map(|(i, c)| (c.code.clone(), i % 7)).collect())
    }

    fn ink(&self, course: &str) -> String {
        self.0.get(course).map_or("var(--mut)".into(), |n| format!("var(--c{n})"))
    }

    fn tint(&self, course: &str) -> String {
        self.0.get(course).map_or("var(--sunk)".into(), |n| format!("var(--c{n}b)"))
    }

    fn dot(&self, course: &str) -> String {
        format!(r#"<span class="dot" style="background:{}"></span>"#, self.ink(course))
    }
}

/// Escaping makes a link safe to print, not safe to follow: course sites and mail come from elsewhere. Browsers
/// ignore control characters in a scheme, so those go before it is checked.
fn link(html: &str, url: Option<&str>) -> String {
    let url = url.unwrap_or_default().trim();
    let bare = re!(r"[\x00-\x20\x7f]").replace_all(url, "");
    let scheme = re!(r"(?i)^([a-z][a-z0-9+.\-]*):").captures(&bare).map(|found| found[1].to_lowercase());
    if url.is_empty() || scheme.is_some_and(|scheme| scheme != "http" && scheme != "https") {
        return html.into();
    }
    format!(r#"<a href="{}">{html}</a>"#, esc(url))
}

fn days_from(now: &Local, day: NaiveDate) -> i64 {
    (day - now.date_naive()).num_days()
}

fn minutes_to(now: &Local, due: &Local) -> i64 {
    (*due - *now).num_seconds().div_euclid(60)
}

fn is_late(now: &Local, due: &Local) -> bool {
    due < now
}

fn due_label(due: &Local, now: &Local) -> String {
    let late = -minutes_to(now, due);
    match (late, days_from(now, due.date_naive())) {
        (1..60, _) => format!("{late}m late"),
        (60..1440, _) => format!("{}h late", late / 60),
        (1440.., _) => format!("{}d late", late / 1440),
        (_, 0) => clock(due),
        (_, 1) => format!("tomorrow {}", clock(due)),
        _ if (*due - *now).num_days() < 7 => format!("{} {}", due.format("%a"), clock(due)),
        _ => due.format("%-d %b").to_string(),
    }
}

fn gap(minutes: i64) -> String {
    match (minutes / 60, minutes % 60) {
        _ if minutes < 1 => "starting now".into(),
        (0, minutes) => format!("in {minutes} min"),
        (hours @ 1..24, 0) => format!("in {hours}h"),
        (hours @ 1..24, minutes) => format!("in {hours}h {minutes:02}m"),
        (hours, _) => format!("in {}d {}h", hours / 24, hours % 24),
    }
}

fn hero(schedule: &Schedule, now: &Local, walk: i64) -> String {
    let today = now.date_naive();
    let (current, next) = schedule.current_and_next(now);
    let meetings = schedule.meetings_on(today, now.timezone());
    let mut bar = String::new();
    if let (Some(first), Some(last)) = (meetings.first(), meetings.last()) {
        if (first.start..=last.end).contains(now) && last.end > first.start {
            let share = (*now - first.start).as_seconds_f64() / (last.end - first.start).as_seconds_f64();
            bar = format!(r#"<div class="prog"><i style="width:{:.0}%"></i></div>"#, share * 100.0);
        }
    }
    let block = |kicker: &str, badge: String, m: &Meeting, when: String, bar: String| {
        format!(
            r#"<div class="hero">
  <div class="k">{kicker}</div>
  <div class="row"><span class="code">{}</span>
    <span class="cd n">{badge}</span></div>
  <div class="ttl">{}</div>
  <div class="meta">{} &nbsp;&mdash;&nbsp; {when}</div>
  {bar}
</div>"#,
            esc(m.code()),
            esc(&m.course.title),
            esc(&m.course.room)
        )
    };
    if let Some(m) = current {
        let left = format!("{} min left", (m.end - *now).num_minutes());
        return block("Happening now", left, &m, format!("ends {}", clock(&m.end)), bar);
    }
    let Some(m) = next else {
        let reason = schedule.no_class_reason(today).unwrap_or_else(|| "No more classes today".into());
        return format!(
            r#"<div class="hero idle">
  <div class="k">Today</div>
  <div class="row"><span class="code">{}</span></div>
</div>"#,
            esc(&reason)
        );
    };
    let day = match days_from(now, m.day) {
        0 => "today".into(),
        1 => "tomorrow".into(),
        _ => m.start.format("%A").to_string(),
    };
    let depart = m.start - TimeDelta::minutes(walk);
    if walk > 0 && m.day == today && depart > *now {
        bar = format!(r#"<div class="leave">Leave by {}</div>{bar}"#, clock(&depart));
    }
    let reason = schedule.no_class_reason(today).filter(|_| m.day != today);
    let kicker = reason.map_or("Next up".into(), |reason| format!("{} &middot; next up", esc(&reason)));
    block(&kicker, gap(m.minutes_until(now)), &m, format!("{day} at {}", clock(&m.start)), bar)
}

type Workload = HashMap<NaiveDate, (usize, usize)>;

pub struct View {
    pub week: Option<NaiveDate>,
    pub day: Option<NaiveDate>,
}

fn day_chips(
    schedule: &Schedule,
    now: &Local,
    workload: &Workload,
    monday: NaiveDate,
    view: &View,
    shown: NaiveDate,
) -> String {
    let chip = |day: NaiveDate| {
        let (total, done) = workload.get(&day).copied().unwrap_or_default();
        let load = total - done;
        let mut class = String::from("chip");
        if day == now.date_naive() {
            class += " today";
        } else if load == 0 && (schedule.no_class_reason(day).is_some() || day.weekday().num_days_from_monday() >= 5) {
            class += " off";
        }
        if view.day == Some(day) {
            class += " focus";
        }
        if day == shown {
            class += " pick";
        }
        format!(
            r#"<a class="{class}" href="/?day={day}"><span class="w">{}</span><span class="n">{}</span><span class="ld">{}</span></a>"#,
            day.format("%a"),
            day.day(),
            "<i></i>".repeat(load.min(3))
        )
    };
    format!(r#"<div class="days">{}</div>"#, (0..7).map(|n| chip(monday + Days::new(n))).collect::<String>())
}

fn week_grid(schedule: &Schedule, now: &Local, monday: NaiveDate, colours: &Colours) -> String {
    const SLOT: u32 = 15;
    let minutes = |at: &Local| at.hour() * 60 + at.minute();
    let days: Vec<_> = (0..5).map(|n| monday + Days::new(n)).collect();
    let week: Vec<_> = days.iter().map(|day| schedule.meetings_on(*day, now.timezone())).collect();
    let all = || week.iter().flatten();
    let low = all().map(|m| minutes(&m.start)).min().map_or(8 * 60, |start| start / 60 * 60);
    let high = all().map(|m| minutes(&m.end)).max().map_or(17 * 60, |end| end.div_ceil(60) * 60).max(low + 4 * 60);
    let row = |at: u32| at.saturating_sub(low) / SLOT + 1;

    let mut head = String::from("<div></div>");
    for day in &days {
        let class = if *day == now.date_naive() { "t0" } else { "" };
        head += &format!(r#"<div class="{class}">{}<b>{}</b></div>"#, day.format("%a"), day.day());
    }
    let mut cells = String::new();
    for hour in low / 60..high / 60 {
        let (row, label) = (row(hour * 60), (hour + 11) % 12 + 1);
        cells += &format!(r#"<div class="hr" style="grid-row:{row}/span 4">{label}</div>"#);
        for column in 2..7 {
            cells += &format!(r#"<div class="cl" style="grid-row:{row}/span 4;grid-column:{column}"></div>"#);
        }
    }
    for (index, meetings) in week.iter().enumerate() {
        for m in meetings {
            let (start, end) = (row(minutes(&m.start)), row(minutes(&m.end)));
            cells += &format!(
                r#"<div class="blk{}" style="grid-row:{start}/span {};grid-column:{};color:{};--bl:{}"><div class="c">{}</div><div class="r">{}</div></div>"#,
                if m.end < *now { " gone" } else { "" },
                (end - start).max(2),
                index + 2,
                colours.ink(m.code()),
                colours.tint(m.code()),
                esc(m.code()),
                esc(&m.course.room)
            );
        }
    }
    if days.contains(&now.date_naive()) && (low..=high).contains(&minutes(now)) {
        cells += &format!(
            r#"<div class="nb" style="grid-row:{}"><span class="n">{}</span></div>"#,
            row(minutes(now)),
            now.format("%-I:%M")
        );
    }
    format!(
        r#"<div class="tt"><div class="tth">{head}</div><div class="ttg" style="grid-template-rows:repeat({},15px)">{cells}</div></div>"#,
        (high - low) / SLOT
    )
}

fn shown_day(schedule: &Schedule, now: &Local, view: &View) -> NaiveDate {
    let (today, tz) = (now.date_naive(), now.timezone());
    let taught = |day: &NaiveDate| !schedule.meetings_on(*day, tz).is_empty();
    if let Some(week) = view.week.filter(|week| *week != monday_of(today)) {
        return (0..7).map(|n| week + Days::new(n)).find(taught).unwrap_or(week);
    }
    if schedule.meetings_on(today, tz).iter().any(|m| m.end > *now) {
        return today;
    }
    (1..=7).map(|n| today + Days::new(n)).find(taught).unwrap_or(today)
}

fn day_header(schedule: &Schedule, now: &Local, day: NaiveDate) -> String {
    let offset = days_from(now, day);
    let title = match offset {
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        -1 => "Yesterday".into(),
        _ => day.format("%A").to_string(),
    };
    let mut date = day.format(if offset.abs() <= 1 { "%a %-d %b" } else { "%-d %b" }).to_string();
    let classes = schedule.meetings_on(day, now.timezone()).len();
    if classes > 0 {
        date += &format!(" &middot; {classes} class{}", if classes == 1 { "" } else { "es" });
    } else if let Some(reason) = schedule.no_class_reason(day) {
        date += &format!(" &middot; {}", esc(&reason));
    }
    format!(
        r#"<div class="ch dy"><h2>{title}</h2><span class="nav"><a href="/?day={}" aria-label="Previous day">&#8592;</a><a href="/?day={}" class="{}">Today</a><a href="/?day={}" aria-label="Next day">&#8594;</a></span></div><div class="dsub">{date}</div>"#,
        day - Days::new(1),
        now.date_naive(),
        if offset == 0 { "on" } else { "" },
        day + Days::new(1)
    )
}

fn day_list(schedule: &Schedule, now: &Local, day: NaiveDate, colours: &Colours) -> String {
    let mut out = String::new();
    let site = coursesite::entries_for(day);
    for m in schedule.meetings_on(day, now.timezone()) {
        let status = m.status(now);
        let from = m.course.site_course.as_deref().unwrap_or(m.code());
        let prep = site
            .iter()
            .filter(|(course, entry)| course == from && matches!(entry.kind.as_str(), "class" | "lab"))
            .map(|(_, entry)| link(&esc(&entry.label), entry.url.as_deref()))
            .find(|html| html.starts_with("<a "));
        out += &format!(
            r#"<div class="ev{}" style="color:{}"><div class="t" style="color:var(--ink)">{}<small>{}</small></div><div class="b"><div class="c">{}{}</div><div class="r">{}</div>{}{}</div></div>"#,
            if status == Status::Past { " gone" } else { "" },
            colours.ink(m.code()),
            m.start.format("%-I:%M"),
            clock(&m.end),
            esc(m.code()),
            if status == Status::Current { "<em>now</em>" } else { "" },
            esc(&m.course.room),
            wrap_unless_empty(r#"<div class="i">"#, &esc(&m.course.instructor)),
            wrap_unless_empty(r#"<div class="p">"#, &prep.unwrap_or_default())
        );
    }
    if out.is_empty() {
        r#"<div class="empty">No classes</div>"#.into()
    } else {
        out
    }
}

fn wrap_unless_empty(open: &str, html: &str) -> String {
    if html.is_empty() {
        String::new()
    } else {
        format!("{open}{html}</div>")
    }
}

fn term_progress(schedule: &Schedule, workload: &Workload, today: NaiveDate) -> String {
    let (Some(start), Some(last)) = (schedule.term_start, schedule.term_end) else { return String::new() };
    let here = monday_of(today);
    let weeks: Vec<_> = monday_of(start).iter_weeks().take_while(|week| *week <= last).take(24).collect();
    let mut bar = String::new();
    for (index, week) in weeks.iter().enumerate().map(|(i, week)| (i + 1, week)) {
        let class = match week.cmp(&here) {
            std::cmp::Ordering::Less => "tw p",
            std::cmp::Ordering::Equal => "tw c",
            std::cmp::Ordering::Greater => "tw",
        };
        let label = if index % 4 == 0 || *week == here { format!("<i>{index}</i>") } else { String::new() };
        bar += &format!(r#"<a class="{class}" href="/?week={week}" title="Week {index}">{label}</a>"#);
    }
    let (total, finished) = workload.values().fold((0, 0), |sum, (total, done)| (sum.0 + total, sum.1 + done));
    let done = format!("{finished} of {total} done");
    let exams = match (schedule.exam_start, schedule.exam_end) {
        (Some(a), Some(b)) if a.month() == b.month() => {
            format!("Exams {}&ndash;{} {}", a.day(), b.day(), b.format("%B"))
        }
        (Some(a), Some(b)) => format!("Exams {} &ndash; {}", a.format("%-d %B"), b.format("%-d %B")),
        _ => String::new(),
    };
    let days = |n: i64| format!("{n} day{}", plural(n as usize));
    let (state, detail) = if today < start {
        (format!("starts {}", start.format("%-d %B")), format!("{} to go", days((start - today).num_days())))
    } else if today <= last {
        let number = weeks.iter().position(|week| *week == here).map_or(1, |i| i + 1);
        let left = match (last - today).num_days() {
            0 => "last day of classes".into(),
            n => format!("{} left", days(n)),
        };
        (format!("week {number} of {}", weeks.len()), format!("{done} &nbsp;&middot;&nbsp; {left}"))
    } else if schedule.exam_end.is_some_and(|end| today <= end) {
        ("final exams".into(), done)
    } else {
        ("over".into(), done)
    };
    format!(
        r#"<div class="term rv d5">
  <div class="top"><b>{} &mdash; {state}</b>
    <span class="n">{detail}</span></div>
  <div class="tbar">{bar}</div>
  <div class="lg"><span>Classes end {}</span>
    <span>{exams}</span></div>
</div>"#,
        esc(schedule.term_name()),
        last.format("%-d %B")
    )
}

fn heading(due: &Local, now: &Local) -> String {
    match days_from(now, due.date_naive()) {
        _ if is_late(now, due) => "Overdue".into(),
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        2..7 => due.format("%A").to_string(),
        _ => due.format("%A %-d %B").to_string(),
    }
}

fn form(action: &str, id: &str, back: &str, rest: &str) -> String {
    format!(
        r#"<form method="post" action="/{action}"><input type="hidden" name="id" value="{}"><input type="hidden" name="back" value="{back}">{rest}</form>"#,
        esc(id)
    )
}

fn tick_button(id: &str, back: &str) -> String {
    form("done", id, back, r#"<button class="tick" type="submit" aria-label="Mark done">&#10003;</button>"#)
}

fn delete_button(id: &str, back: &str) -> String {
    form("delete", id, back, r#"<button class="del" type="submit" aria-label="Delete">&times;</button>"#)
}

fn task(item: &Item, due: &Local, now: &Local, colours: &Colours, links: &Links) -> String {
    let said = lectures::said_about(item, links);
    let mut heard = String::new();
    let mut tag = String::new();
    if !said.is_empty() {
        let quotes: Vec<_> =
            said.iter().map(|s| format!("{} ({}): {} (“{}”)", s.which(), s.date, s.what, s.quote)).collect();
        let label = if item.kind == lectures::KIND { lectures::KIND } else { "also said in class" };
        tag = format!(r#"<span class="kd" title="{}">{label}</span>"#, esc(&quotes.join(" / ")));
        for s in said.iter().take(2) {
            let quote = if s.quote.is_empty() { &s.what } else { &s.quote };
            heard += &format!(r#"<div class="q">“{}” &middot; {}</div>"#, esc(quote), s.which());
        }
    } else if item.kind != "assignment" && item.kind != "task" {
        tag = format!(r#"<span class="kd">{}</span>"#, esc(&item.kind));
    }
    let (urgency, at) = match *due - *now {
        left if left < TimeDelta::zero() => ("late", due_label(due, now)),
        left if left < TimeDelta::hours(48) => ("soon", clock(due)),
        _ => ("", clock(due)),
    };
    let mine = item.source == "local";
    format!(
        r#"<div class="it {urgency}{}"><div><div class="w">{}</div><div class="m"><span class="at">{at}</span>{}<span>{}</span>{tag}</div>{heard}</div>{}{}</div>"#,
        if mine { " local" } else { "" },
        link(&esc(&item.title), item.url.as_deref()),
        colours.dot(&item.course),
        esc(&item.course),
        if mine { delete_button(&item.id, "due") } else { String::new() },
        tick_button(&item.id, "due")
    )
}

pub fn tasks(rows: &[Item], now: &Local, horizon: u64, colours: &Colours, links: &Links) -> String {
    const LIMIT: usize = 16;
    let cutoff = now.checked_add_days(Days::new(horizon)).unwrap_or(*now);
    let dated: Vec<_> =
        rows.iter().filter_map(|item| Some((item, item.due()?.with_timezone(&now.timezone())))).collect();
    let (near, beyond): (Vec<_>, Vec<_>) = dated.into_iter().partition(|(_, due)| *due <= cutoff);
    let (late, ahead): (Vec<_>, Vec<_>) = near.into_iter().partition(|(_, due)| is_late(now, due));
    let hidden_late = if late.len() + ahead.len() <= LIMIT { 0 } else { late.len().saturating_sub(LIMIT / 4) };
    let room = LIMIT.saturating_sub(late.len() - hidden_late).min(ahead.len());
    let (mut out, mut last) = (String::new(), String::new());
    for (item, due) in late[hidden_late..].iter().chain(&ahead[..room]) {
        let group = heading(due, now);
        if group != last {
            let class = if group == "Overdue" { " late" } else { "" };
            out += &format!(r#"<div class="grp{class}">{group}</div>"#);
            last = group;
        }
        out += &task(item, due, now, colours, links);
    }
    let mut more = vec![];
    if hidden_late > 0 {
        more.push(format!("{hidden_late} more overdue"));
    }
    if ahead.len() > room {
        more.push(format!("{} more in the next {horizon} days", ahead.len() - room));
    }
    match beyond.len() {
        0 => {}
        n if more.is_empty() => more.push(format!("{n} more piece{} of work further out", plural(n))),
        n => more.push(format!("{n} further out")),
    }
    if !more.is_empty() {
        out += &format!(r#"<div class="more">{}</div>"#, more.join(" &middot; "));
    }
    out
}

pub fn personal(rows: &[Item]) -> String {
    let mut out = String::new();
    for item in rows.iter().filter(|item| item.due_utc.is_none()) {
        out += &format!(
            r#"<div class="it local"><div><div class="w">{}</div></div>{}{}</div>"#,
            esc(&item.title),
            delete_button(&item.id, "mine"),
            tick_button(&item.id, "mine")
        );
    }
    out + r#"<form class="addf" method="post" action="/add"><input type="hidden" name="back" value="mine"><input type="text" name="title" placeholder="Add something of your own" aria-label="What to add" maxlength="200" required><input type="date" name="due" aria-label="Due date (optional)" title="Due date (optional)"><button type="submit">Add</button></form>"#
}

fn exams(schedule: &Schedule, now: &Local) -> String {
    let mut rows: Vec<_> = schedule.exams.iter().filter_map(|exam| Some((exam.day()?, exam))).collect();
    rows.sort_by(|a, b| (a.0, &a.1.start).cmp(&(b.0, &b.1.start)));
    let row = |(day, exam): &(NaiveDate, &crate::timetable::Exam)| {
        let times: Vec<_> = [&exam.start, &exam.end].into_iter().flatten().map(|t| esc(t)).collect();
        format!(
            r#"<div class="it{}"><div><div class="w">{} <span class="kd">{}</span></div><div class="m"><span class="at">{} {}</span></div></div><div></div></div>"#,
            if (0..=14).contains(&days_from(now, *day)) { " soon" } else { "" },
            esc(&exam.course),
            esc(&exam.room),
            day.format("%a %-d %B"),
            times.join("&ndash;")
        )
    };
    rows.iter().map(row).collect()
}

pub fn sources(rows: &[Source]) -> String {
    let row = |source: &Source| {
        let class = if source.stale { "s old" } else { "s" };
        format!(r#"<span class="{class}"><b>{}</b> {}</span>"#, source.name, source.label())
    };
    format!(r#"<span class="srcs">{}</span>"#, rows.iter().map(row).collect::<String>())
}

fn short_date(item: &Item, now: &Local) -> String {
    item.due().map(|at| at.with_timezone(&now.timezone()).format("%-d %b").to_string()).unwrap_or_default()
}

pub fn completed(rows: &[Item], now: &Local, colours: &Colours, pending: &HashMap<String, bool>) -> String {
    let undo = r#"<input type="hidden" name="undo" value="1"><button class="tick" type="submit" aria-label="Reopen">&#8630;</button>"#;
    let row = |item: &Item| {
        let waiting =
            if pending.contains_key(&item.id) { r#"<span class="kd wait">not in Canvas yet</span>"# } else { "" };
        format!(
            r#"<div class="it done"><div><div class="w">{}</div><div class="m"><span class="at">{}</span>{}<span>{}</span>{waiting}</div></div>{}</div>"#,
            esc(&item.title),
            short_date(item, now),
            colours.dot(&item.course),
            esc(&item.course),
            form("done", &item.id, "finished", undo)
        )
    };
    rows.iter().take(8).map(row).collect()
}

fn hall_hours(pick: &dining::Pick, now: &Local) -> String {
    for (start, end) in pick.spans.iter().flatten() {
        if pick.day != now.date_naive() || now < start {
            return format!("opens {}", clock(start));
        }
        if now < end {
            return format!("open until {}", clock(end));
        }
    }
    String::new()
}

pub fn meals(menus: &Menus, now: &Local, settings: &Dining, want: Option<&str>) -> String {
    const DISHES: usize = 6;
    if menus.days.is_empty() {
        return String::new();
    }
    let hall = esc(if settings.name.is_empty() { "the dining hall" } else { &settings.name });
    let Some(pick) = dining::current(menus, now, settings, want) else {
        let empty = format!(r#"<div class="empty">No menu from {hall} for the days ahead yet.</div>"#);
        return card("Dining", &empty, "", "", "meals");
    };
    let day = match days_from(now, pick.day) {
        0 => String::new(),
        1 => " tomorrow".into(),
        _ => pick.day.format(" %A").to_string(),
    };
    let mut body = String::new();
    if pick.meals.len() > 1 {
        body += r#"<div class="nav mn">"#;
        for meal in &pick.meals {
            let slug: String = url::form_urlencoded::byte_serialize(meal.slug.as_bytes()).collect();
            let class = if *meal == pick.meal { "on" } else { "" };
            body += &format!(r##"<a href="/?meal={slug}#meals" class="{class}">{}</a>"##, esc(&meal.name));
        }
        body += "</div>";
    }
    let marks: Vec<_> = settings.marks.iter().filter_map(|(tag, mark)| Some((tag, mark.as_str()?))).collect();
    let usual = dining::usual(menus, pick.day, pick.meal);
    let mut used = HashSet::new();
    body += r#"<div class="sts">"#;
    for station in pick.meal.stations.iter().filter(|s| !usual.contains(s.name.as_str())) {
        let mut dishes = vec![];
        for dish in station.items.iter().take(DISHES) {
            let mark = marks.iter().find(|(tag, mark)| !mark.is_empty() && dish.tags.contains(tag));
            let mark = mark.map(|(tag, mark)| {
                used.insert(*mark);
                format!(r#"<i class="mk" title="{}">{}</i>"#, esc(tag), esc(mark))
            });
            dishes.push(esc(&dish.name) + &mark.unwrap_or_default());
        }
        if station.items.len() > DISHES {
            dishes.push(format!(r#"<span class="x">{} more</span>"#, station.items.len() - DISHES));
        }
        body += &format!(
            r#"<div class="st"><div class="sn">{}</div><div class="sd">{}</div></div>"#,
            esc(&station.name),
            dishes.join(r#"&nbsp;<span class="x">&middot;</span> "#)
        );
    }
    body += "</div>";
    if !usual.is_empty() {
        let names = pick.meal.stations.iter().filter(|s| usual.contains(s.name.as_str())).map(|s| esc(&s.name));
        body += &format!(r#"<div class="more mf">As usual: {}</div>"#, names.collect::<Vec<_>>().join(", "));
    }
    let legend = marks.iter().filter(|(_, mark)| used.contains(mark));
    let mut tail: Vec<_> =
        legend.map(|(tag, mark)| format!(r#"<i class="mk">{}</i> {}"#, esc(mark), esc(&tag.to_lowercase()))).collect();
    tail.push(link(&format!("{hall} menu"), Some(&settings.url)));
    body += &format!(r#"<div class="more mf">{}</div>"#, tail.join(" &middot; "));
    card(&(esc(&pick.meal.name) + &day), &body, &hall_hours(&pick, now), "", "meals")
}

pub fn desk(desk: &Summary, now: &Local) -> String {
    let peak = desk.week.iter().map(|(_, seconds)| *seconds).fold(3600.0, f64::max);
    let bar = |(day, seconds): &(NaiveDate, f64)| {
        let height = (54.0 * seconds / peak).round_ties_even().max(2.0);
        let (class, height) = match days_from(now, *day) {
            0 => ("today", height),
            1.. => ("later", 0.0),
            _ => ("", height),
        };
        let time = if *seconds < 60.0 { String::new() } else { desk::hours(*seconds) };
        format!(
            r#"<div class="d {class}"><div class="v">{time}</div><div class="b"><i style="height:{height}px"></i></div><div class="w">{}</div></div>"#,
            &day.format("%a").to_string()[..2]
        )
    };
    let sitting = desk.sitting_for.map(|seconds| {
        let time = desk::hours(seconds);
        format!(r#"<div class="now"><span class="pip"></span>at the desk now &middot; {time} so far</div>"#)
    });
    let content = format!(
        r#"<div class="dk"><div class="big">{}<small>today</small></div>{}<div class="dkw">{}</div></div>"#,
        desk::hours(desk.today),
        sitting.unwrap_or_default(),
        desk.week.iter().map(bar).collect::<String>()
    );
    card("At the desk", &content, &format!("this week {}", desk::hours(desk.total)), "", "")
}

pub fn announcements(rows: &[Item], now: &Local) -> String {
    let row = |item: &Item| {
        format!(
            r#"<div class="li"><div class="h">{}</div><div class="m">{} &middot; {}</div></div>"#,
            link(&esc(&item.title), item.url.as_deref()),
            esc(&item.course),
            short_date(item, now)
        )
    };
    rows.iter().take(4).map(row).collect()
}

fn trim_subject<'a>(subject: &'a str, course: &str) -> &'a str {
    let key = alnum_upper(course);
    match subject.rsplit_once(": ") {
        Some((head, tail)) if !key.is_empty() && head.chars().count() > 8 && alnum_upper(tail).contains(&key) => head,
        _ => subject,
    }
}

pub fn mail(rows: &[Item], now: &Local, colours: &Colours) -> String {
    let row = |item: &Item| {
        format!(
            r#"<div class="li {}"><div class="h">{}</div><div class="m">{}{} &middot; {}</div></div>"#,
            if item.done { "read" } else { "unread" },
            link(&esc(trim_subject(&item.title, &item.course)), item.url.as_deref()),
            colours.dot(&item.course),
            esc(&item.course),
            short_date(item, now)
        )
    };
    rows.iter().take(5).map(row).collect()
}

pub fn grades(rows: &[Value], colours: &Colours) -> String {
    let row = |grade: &Value| {
        let course = grade["course"].as_str().unwrap_or_default();
        let letter = grade["grade"].as_str().filter(|letter| !letter.is_empty());
        format!(
            r#"<div class="gr"><div class="m">{}&nbsp;{}</div><div class="v">{}{}</div></div>"#,
            colours.dot(course),
            esc(course),
            grade["score"].as_f64().map_or("&mdash;".into(), |score| format!("{}%", short_number(score))),
            letter.map(|letter| format!(r#"<span class="g">{}</span>"#, esc(letter))).unwrap_or_default()
        )
    };
    rows.iter().map(row).collect()
}

pub fn changed(rows: &[(bool, Item)], now: &Local) -> String {
    let tz = now.timezone();
    let row = |(new, item): &(bool, Item)| {
        let when = item.due().map_or("no date".into(), |due| due_label(&due.with_timezone(&tz), now));
        let was = item.previous_due().map(|at| at.with_timezone(&tz).format(" (was %a %-d %b)").to_string());
        let tag = if *new {
            r#"<span class="tg">New</span>"#.into()
        } else {
            format!(r#"<span class="tg mv">Moved{}</span>"#, was.unwrap_or_default())
        };
        format!(r#"<div class="r">{tag}{} &mdash; {when}</div>"#, esc(&item.title))
    };
    rows.iter().take(5).map(row).collect()
}

pub fn appointments(rows: &[Item], now: &Local) -> String {
    let row = |item: &Item| {
        let at = item.due()?.with_timezone(&now.timezone());
        let label = if at.time() == ics::ALL_DAY {
            let day = match days_from(now, at.date_naive()) {
                0 => "today".into(),
                1 => "tomorrow".into(),
                2..7 => at.format("%a").to_string(),
                _ => at.format("%-d %b").to_string(),
            };
            format!("{day}, all day")
        } else {
            due_label(&at, now)
        };
        let place = [Some(&item.course), item.body.as_ref()].into_iter().flatten().filter(|part| !part.is_empty());
        Some(format!(
            r#"<div class="li"><div class="h">{}</div><div class="m"><span><span class="at">{label}</span>{}</span></div></div>"#,
            esc(&item.title),
            place.map(|part| format!(" &middot; {}", esc(part))).collect::<String>()
        ))
    };
    rows.iter().filter_map(row).collect()
}

fn shell(title: &str, body: &str, refresh: Option<u32>, theme: &str) -> String {
    let reload = refresh.map(|every| {
        let fallback = format!(r#"<noscript><meta http-equiv="refresh" content="{every}"></noscript>"#);
        fallback + &RELOAD.replace("%d", &every.to_string())
    });
    let auto = theme == "auto";
    format!(
        r##"<!DOCTYPE html>
<html lang="en"><head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<meta name="color-scheme" content="{}">
{}<meta name="theme-color" content="#F3F4F6">
<meta name="apple-mobile-web-app-capable" content="yes">
<meta name="mobile-web-app-capable" content="yes">
<meta name="apple-mobile-web-app-status-bar-style" content="default">
<meta name="apple-mobile-web-app-title" content="schoolboard">
<link rel="manifest" href="/manifest.webmanifest">
<link rel="icon" href="{ICON}">
{}
<title>{title}</title>
<style>{CSS}{}</style>
</head><body><div class="wrap">
{body}
</div></body></html>"##,
        if auto { "light dark" } else { "light" },
        if auto { r##"<meta name="theme-color" media="(prefers-color-scheme: dark)" content="#101315">"## } else { "" },
        reload.unwrap_or_default(),
        if auto { DARK_CSS } else { "" }
    )
}

pub enum Login<'a> {
    Ask,
    Failed(&'a str),
    Throttled,
}

pub fn login_page(state: Login) -> String {
    let form = r#"<form method="post" action="/login"><input type="password" name="password" placeholder="Password" autofocus autocomplete="current-password" aria-label="Password"><button type="submit">Sign in</button></form>"#;
    let body = match state {
        Login::Ask => form.into(),
        Login::Failed(why) => format!(r#"<div class="err">{}</div>{form}"#, esc(why)),
        Login::Throttled => {
            let minutes = crate::auth::WINDOW.as_secs() / 60 + 1;
            format!(r#"<div class="err">Too many attempts. Try again in {minutes} min.</div>"#)
        }
    };
    let gate = format!(
        r#"<div class="gate rv"><div class="card"><h1><span class="pip"></span> schoolboard</h1><p>Classes, coursework and course mail.</p>{body}</div></div>"#
    );
    shell("schoolboard — Sign in", &gate, None, "light")
}

pub fn card(heading: &str, content: &str, sub: &str, class: &str, id: &str) -> String {
    if content.trim().is_empty() {
        return String::new();
    }
    let sub = if sub.is_empty() { String::new() } else { format!(r#"<span class="sub">{sub}</span>"#) };
    let id = if id.is_empty() { String::new() } else { format!(r#" id="{id}""#) };
    format!(r#"<section class="card {class}"{id}><div class="ch"><h2>{heading}</h2>{sub}</div>{content}</section>"#)
}

pub struct Parts {
    pub tasks: String,
    pub changed: String,
    pub personal: String,
    pub completed: String,
    pub meals: String,
    pub desk: String,
    pub appointments: String,
    pub mail: String,
    pub announcements: String,
    pub grades: String,
    pub sources: String,
    pub workload: Workload,
}

const NOT_CONNECTED: &str = "<div class=\"note\">Canvas isn't connected, so nothing here knows about your \
    assignments. Create a token at <b>Canvas &rarr; Account &rarr; Settings &rarr; New Access Token</b>, then run \
    <code>schoolboard connect</code></div>";

pub fn page(schedule: &Schedule, config: &Config, now: &Local, view: &View, parts: &Parts, public: bool) -> String {
    let colours = Colours::new(schedule);
    let monday = view.week.unwrap_or_else(|| monday_of(view.day.unwrap_or(now.date_naive())));
    let shown = view.day.unwrap_or_else(|| shown_day(schedule, now, view));
    let ready = config.canvas.ready();
    let work = match (parts.tasks.is_empty(), ready) {
        (true, true) => r#"<div class="empty">Nothing due in the next stretch. Enjoy it.</div>"#.into(),
        (_, true) => parts.tasks.clone(),
        (_, false) => format!("{NOT_CONNECTED}{}", parts.tasks),
    };
    let side = [
        card("Exams", &exams(schedule, now), "", "", ""),
        parts.meals.clone(),
        parts.desk.clone(),
        card("Calendar", &parts.appointments, "", "", ""),
        card("Course mail", &parts.mail, "", "", ""),
        card("Announcements", &parts.announcements, "", "", ""),
        card("Grades", &parts.grades, "", "", ""),
    ]
    .concat();
    let body = format!(
        r#"<div class="bar rv">
  <span class="brand"><span class="pip"></span> schoolboard</span>
  <span class="stamp"><b><span class="dlong">{long}</span><span class="ds">{short}</span></b> &nbsp; <span class="n">{time}</span></span>
</div>

<div class="rv d1">{hero}</div>
<div class="rv d2">{chips}</div>

<div class="cols">
  <div class="main">
    <section class="card rv d3">
      <div class="ch wk"><h2>{from} &ndash; {to}</h2><span class="nav"><a href="/?week={before}" aria-label="Previous week">&#8592;</a><a href="/" class="{on}">This week</a><a href="/?week={after}" aria-label="Next week">&#8594;</a></span></div>
      {day_header}
      {grid}
      <div class="dl">{list}</div>
    </section>
    <section class="card rv d4" id="due">
      <div class="ch"><h2>Due</h2></div>
      {changed}{work}
    </section>
    {mine}
    {finished}
  </div>
  <div class="side rv d4">{side}</div>
</div>

{term}

<footer>{sources}<span>{sign_out}{zone}</span></footer>"#,
        long = now.format("%A %-d %B"),
        short = now.format("%a %-d %b"),
        time = clock(now),
        hero = hero(schedule, now, config.walk_minutes),
        chips = day_chips(schedule, now, &parts.workload, monday, view, shown),
        from = monday.format("%-d %b"),
        to = (monday + Days::new(4)).format("%-d %b"),
        before = monday - Days::new(7),
        after = monday + Days::new(7),
        on = if monday == monday_of(now.date_naive()) { "on" } else { "" },
        day_header = day_header(schedule, now, shown),
        grid = week_grid(schedule, now, monday, &colours),
        list = day_list(schedule, now, shown, &colours),
        changed = wrap_unless_empty(r#"<div class="chg">"#, &parts.changed),
        mine = card("Mine", &parts.personal, "", "rv d4", "mine"),
        finished = card("Finished", &parts.completed, "", "rv d5 fin", "finished"),
        term = term_progress(schedule, &parts.workload, now.date_naive()),
        sources = parts.sources,
        sign_out = if public { r#"<a href="/logout">Sign out</a> &middot; "# } else { "" },
        zone = now.format("%Z"),
    );
    shell(&format!("{} — schoolboard", now.format("%A")), &body, Some(config.refresh_seconds), &config.theme)
}

pub fn end_of_day(day: NaiveDate, tz: chrono_tz::Tz) -> Local {
    at_time(day, chrono::NaiveTime::from_hms_opt(23, 59, 0).unwrap_or_default(), tz)
}
