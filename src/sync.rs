use std::collections::HashSet;
use std::fs::OpenOptions;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::Mutex;

use anyhow::{anyhow, Result};
use chrono::{TimeDelta, Utc};
use chrono_tz::Tz;

use crate::canvas::{self, Canvas};
use crate::config::{load_schedule, Config};
use crate::store::{Item, Store, NOT_WORK};
use crate::timetable::Schedule;
use crate::util::{iso, now_iso, parse_utc, plural, root};
use crate::{coursesite, dining, ics, lectures, mail};

static RUNNING: Mutex<()> = Mutex::new(());

struct Sync {
    store: Store,
    config: Config,
    schedule: Schedule,
    tz: Tz,
}

/// One sync at a time across threads and processes: overlapping ones collided on inserts.
pub fn run() -> Result<String> {
    let Ok(_running) = RUNNING.try_lock() else { return Ok("sync already running".into()) };
    // Read-only, since a lock file left behind by root can't be opened for writing and flock doesn't need that.
    let lock = OpenOptions::new().read(true).custom_flags(libc::O_CREAT).mode(0o644).open(root().join("sync.lock"))?;
    // SAFETY: the descriptor belongs to `lock`, which lives until the end of this function.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Ok("sync already running (another process)".into());
    }
    let (config, schedule) = (Config::load()?, load_schedule()?);
    let tz = config.tz(&schedule)?;
    let mut sync = Sync { store: Store::open()?, config, schedule, tz };
    // Lectures come after Canvas, so a deadline said in class can be matched to its Canvas item.
    type Source = (&'static str, fn(&mut Sync) -> Result<Option<String>>);
    let sources: [Source; 6] = [
        ("Canvas", Sync::canvas),
        ("mail", Sync::mail),
        ("lectures", Sync::lectures),
        ("calendar", Sync::calendar),
        ("sites", Sync::sites),
        ("dining", Sync::dining),
    ];
    let mut notes = vec![];
    for (name, source) in sources {
        notes.extend(source(&mut sync).unwrap_or_else(|e| Some(format!("{name} failed: {e:#}"))));
    }
    let note = notes.join(" · ");
    sync.store.set_meta("last_sync", &now_iso())?;
    sync.store.set_meta("last_sync_note", &note)?;
    Ok(note)
}

impl Sync {
    fn canvas(&mut self) -> Result<Option<String>> {
        if !self.config.canvas.ready() {
            return Ok(Some("Canvas not connected".into()));
        }
        let now = Utc::now();
        let (items, report) = match canvas::collect(&self.config.canvas, &self.schedule) {
            Ok(got) => got,
            Err(e) => {
                self.store.set_meta("last_sync_error", &format!("{e:#}"))?;
                return Err(e);
            }
        };
        let (new, updated) = self.store.upsert(&items)?;
        let mut note = format!("Canvas: {} courses, {new} new, {updated} updated", report.courses);
        if report.complete {
            // A day in from each edge of the planner window, whose bounds are whole UTC dates.
            let seen: HashSet<_> = items.iter().map(|item| item.id.as_str()).collect();
            let (start, end) = (iso(&(now - TimeDelta::days(13))), iso(&(now + TimeDelta::days(44))));
            match self.store.retire_canvas(&seen, &start, &end)? {
                None => note += ", kept rows it didn't list (too many to be real)",
                Some(0) => {}
                Some(gone) => note += &format!(", {gone} gone"),
            }
        }
        let waiting = self.retry_ticks()?;
        if waiting > 0 {
            note += &format!(", {waiting} tick{} still to reach Canvas", plural(waiting));
        }
        if let Some(trouble) = report.note {
            note += &format!(" ({trouble})");
        }
        self.store.set_meta("grades", &report.grades)?;
        self.store.set_meta("last_sync_error", &None::<String>)?;
        self.store.set_meta("canvas_ok_at", &iso(&now))?;
        Ok(Some(note))
    }

    fn retry_ticks(&mut self) -> Result<usize> {
        let api = Canvas::new(&self.config.canvas);
        for (id, done) in self.store.pending()? {
            let tries: i64 = self.store.0.query_row("SELECT tries FROM pending WHERE id = ?", [&id], |r| r.get(0))?;
            let gone = tries >= 96 || self.store.item(&id)?.is_none();
            if gone || send_tick(&api, &id, done).is_ok() {
                self.store.0.execute("DELETE FROM pending WHERE id = ?1 AND done = ?2", (&id, done))?;
            } else {
                self.store.0.execute("UPDATE pending SET tries = tries + 1 WHERE id = ?", [&id])?;
            }
        }
        Ok(self.store.pending()?.len())
    }

    fn mail(&mut self) -> Result<Option<String>> {
        let Some(mail) = mail::collect(&self.schedule, self.tz)? else {
            return Ok(Some("mail: no drop file yet".into()));
        };
        self.store.upsert(&mail.items)?;
        self.store.set_meta("mail_dropped", &mail.dropped)?;
        self.store.set_meta("mail_generated_at", &mail.generated_at)?;
        Ok(Some(format!("mail: {} of {} relevant", mail.items.len(), mail.scanned)))
    }

    fn lectures(&mut self) -> Result<Option<String>> {
        let note = lectures::collect(&mut self.store, &self.config, self.tz)?;
        Ok(note.or_else(|| Some("lectures: no scribe export yet".into())))
    }

    fn calendar(&mut self) -> Result<Option<String>> {
        if self.config.ics_feeds.is_empty() {
            return Ok(None);
        }
        let calendar = ics::collect(&self.config.ics_feeds, self.tz)?;
        self.store.upsert(&calendar.items)?;
        // A feed fetched cleanly is the whole truth for its window; one that failed keeps its rows.
        let seen: HashSet<_> = calendar.items.iter().map(|item| &item.id).collect();
        let stale = |row: &Item| calendar.clean.contains(&row.course) && !seen.contains(&row.id);
        let gone = self.store.items("source = 'ics'", &[])?.into_iter().filter(stale).map(|row| row.id);
        self.store.delete(&gone.collect::<Vec<_>>())?;
        if calendar.clean.len() == self.config.ics_feeds.iter().filter(|feed| feed.url.is_some()).count() {
            self.store.set_meta("ics_at", &now_iso())?;
        }
        Ok(Some(format!("calendar: {}", calendar.note)))
    }

    fn is_due(&self, key: &str, hours: f64) -> bool {
        let last = self.store.meta::<String>(key).and_then(|at| parse_utc(&at));
        last.is_none_or(|at| (Utc::now() - at).as_seconds_f64() > hours * 3600.0)
    }

    fn sites(&mut self) -> Result<Option<String>> {
        let every = self.config.course_site_refresh_hours;
        if self.config.course_sites.is_empty() || !self.is_due("course_site_at", every) {
            return Ok(None);
        }
        let (note, fetched) = coursesite::refresh(&self.config.course_sites)?;
        if fetched > 0 {
            self.store.set_meta("course_site_at", &now_iso())?;
        }
        Ok(Some(format!("sites: {note}")))
    }

    fn dining(&mut self) -> Result<Option<String>> {
        let settings = &self.config.dining;
        if settings.location_id.is_empty() || !self.is_due("dining_at", settings.refresh_hours) {
            return Ok(None);
        }
        let (_, note, fetched) = dining::refresh(settings, Utc::now().with_timezone(&self.tz).date_naive())?;
        if fetched > 0 {
            self.store.set_meta("dining_at", &now_iso())?;
        }
        Ok(Some(format!("dining: {note}")))
    }
}

fn send_tick(api: &Canvas, id: &str, done: bool) -> Result<()> {
    let mut parts = id.split(':').skip(1);
    match (parts.next(), parts.next()) {
        (Some(kind), Some(native)) => api.set_complete(kind, native, done),
        _ => Err(anyhow!("{id} is not a Canvas item")),
    }
}

pub fn mark(store: &Store, config: &Config, item: &Item, done: bool) -> Result<String> {
    let mut place = "locally".to_string();
    if item.id.starts_with("canvas:") && config.canvas.ready() {
        match send_tick(&Canvas::new(&config.canvas), &item.id, done) {
            Ok(()) => {
                place = "in Canvas".into();
                store.0.execute("DELETE FROM pending WHERE id = ?", [&item.id])?;
            }
            Err(e) => {
                place = format!("locally only for now ({e:#}); the next sync will retry");
                store.0.execute("INSERT OR REPLACE INTO pending (id, done) VALUES (?1, ?2)", (&item.id, done))?;
            }
        }
    }
    store.0.execute("UPDATE items SET done = ?2 WHERE id = ?1", (&item.id, done))?;
    Ok(format!("{} marked {} {place}", item.title, if done { "done" } else { "not done" }))
}

pub fn find(store: &Store, text: &str, done: bool) -> Result<Vec<Item>> {
    let clauses = format!("title LIKE ? AND {NOT_WORK} AND done = ? ORDER BY due_utc");
    store.items(&clauses, &[&format!("%{text}%"), if done { "1" } else { "0" }])
}
