use anyhow::{ensure, Result};
use chrono::{TimeDelta, Utc};
use serde_json::{json, Value};

use crate::canvas::{self, Description};
use crate::config::{load_schedule, Config};
use crate::render::{self, Colours, Parts, View};
use crate::store::Store;
use crate::timetable::Schedule;
use crate::util::{iso_seconds, now_iso, parse_utc, Local};
use crate::{desk, dining, lectures, status};

pub struct Board {
    pub config: Config,
    pub schedule: Schedule,
    pub now: Local,
}

impl Board {
    pub fn load() -> Result<Board> {
        let (config, schedule) = (Config::load()?, load_schedule()?);
        let now = Utc::now().with_timezone(&config.tz(&schedule)?);
        Ok(Board { config, schedule, now })
    }

    pub fn page(&self, view: &View, meal: Option<&str>, public: bool) -> Result<String> {
        let (now, config, store) = (&self.now, &self.config, Store::open()?);
        let colours = Colours::new(&self.schedule);
        let links = lectures::links(&store);
        let upcoming = store.upcoming(now.to_utc(), 40)?;
        let parts = Parts {
            tasks: render::tasks(&upcoming, now, config.due_soon_days, &colours, &links),
            changed: render::changed(&store.recently_changed()?, now),
            personal: render::personal(&store.personal()?),
            completed: render::completed(&store.completed()?, now, &colours, &store.pending()?),
            meals: match config.dining.location_id.as_str() {
                "" => String::new(),
                _ => render::meals(&dining::load(), now, &config.dining, meal),
            },
            appointments: render::appointments(&store.appointments()?, now),
            mail: render::mail(&store.mail()?, now, &colours),
            announcements: render::announcements(&store.announcements()?, now),
            grades: render::grades(&store.meta::<Vec<Value>>("grades").unwrap_or_default(), &colours),
            sources: render::sources(&status::sources(config, &store)),
            workload: store.workload(now.timezone())?,
            desk: desk::summary(config, now).map(|desk| render::desk(&desk, now)).unwrap_or_default(),
        };
        Ok(render::page(&self.schedule, config, now, view, &parts, public))
    }

    pub fn next_meeting(&self) -> Value {
        let walk = self.config.walk_minutes;
        let (_, next) = self.schedule.current_and_next(&self.now);
        let leave = next.as_ref().filter(|_| walk > 0).map(|m| iso_seconds(&(m.start - TimeDelta::minutes(walk))));
        json!({
            "now": iso_seconds(&self.now),
            "next": next.map(|m| json!({
                "code": m.course.code, "title": m.course.title, "room": m.course.room,
                "start": iso_seconds(&m.start), "end": iso_seconds(&m.end),
            })),
            "walk_minutes": walk,
            "leave_by": leave,
        })
    }

    pub fn due(&self) -> Result<Value> {
        let days = self.config.due_soon_days;
        let cutoff = self.now + chrono::Days::new(days);
        let mut items = vec![];
        for item in Store::open()?.upcoming(self.now.to_utc(), 40)? {
            let Some(due) = item.due().map(|due| due.with_timezone(&self.now.timezone())) else { continue };
            if due <= cutoff {
                items.push(json!({
                    "course": item.course, "title": item.title, "kind": item.kind, "due": iso_seconds(&due),
                    "overdue": due < self.now, "url": item.url.unwrap_or_default(),
                }));
            }
        }
        Ok(json!({"now": iso_seconds(&self.now), "horizon_days": days, "items": items}))
    }

    pub fn work(&self, course: Option<&str>, days: i64) -> Result<Value> {
        let store = Store::open()?;
        let window = self.now - TimeDelta::days(3)..=self.now + TimeDelta::days(days);
        let mut items = vec![];
        for item in store.upcoming(self.now.to_utc(), 80)? {
            let Some(due) = item.due().map(|due| due.with_timezone(&self.now.timezone())) else { continue };
            if !item.id.starts_with("canvas:") || course.is_some_and(|c| c != item.course) || !window.contains(&due) {
                continue;
            }
            let got = self.description(&store, &item.id, item.url.as_deref().unwrap_or_default())?;
            items.push(json!({
                "id": item.id, "course": item.course, "title": item.title, "kind": item.kind, "due": iso_seconds(&due),
                "url": item.url.unwrap_or_default(), "description": got.text, "files": got.files,
            }));
        }
        Ok(json!({"now": iso_seconds(&self.now), "items": items}))
    }

    fn description(&self, store: &Store, id: &str, url: &str) -> Result<Description> {
        let key = format!("desc:{id}");
        let cached: Value = store.meta(&key).unwrap_or_default();
        let last: Option<Description> = serde_json::from_value(cached["got"].clone()).ok();
        let at = cached["at"].as_str().and_then(parse_utc);
        let fresh = last.is_some() && at.is_some_and(|at| Utc::now() - at < TimeDelta::hours(6));
        if !fresh && self.config.canvas.ready() {
            if let Ok(got) = canvas::describe(&self.config.canvas, url) {
                store.set_meta(&key, &json!({"at": now_iso(), "got": got}))?;
                return Ok(got);
            }
        }
        Ok(last.unwrap_or_default())
    }
}

pub fn health() -> Result<String> {
    let page = Board::load()?.page(&View { week: None, day: None }, None, false)?;
    ensure!(page.contains("<html") && page.len() >= 2000, "page too small ({} bytes)", page.len());
    Ok(format!("ok {}", page.len()))
}
