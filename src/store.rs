use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, TimeDelta, Utc};
use chrono_tz::Tz;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{de::DeserializeOwned, Serialize};

use crate::util::{iso, now_iso, parse_utc, root};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS items (
    id TEXT PRIMARY KEY, source TEXT NOT NULL, kind TEXT NOT NULL, course TEXT, title TEXT NOT NULL, due_utc TEXT,
    url TEXT, done INTEGER NOT NULL DEFAULT 0, body TEXT, first_seen TEXT NOT NULL, last_seen TEXT NOT NULL,
    prev_due_utc TEXT, due_changed_at TEXT
);
CREATE INDEX IF NOT EXISTS items_due ON items(due_utc);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE IF NOT EXISTS notifications (key TEXT PRIMARY KEY, sent_at TEXT NOT NULL, text TEXT);
CREATE TABLE IF NOT EXISTS pending (id TEXT PRIMARY KEY, done INTEGER NOT NULL, tries INTEGER NOT NULL DEFAULT 0);
";

pub const NOT_WORK: &str = "kind NOT IN ('announcement', 'mail', 'appointment')";

#[derive(Default, Clone)]
pub struct Item {
    pub id: String,
    pub source: String,
    pub kind: String,
    pub course: String,
    pub title: String,
    pub due_utc: Option<String>,
    pub url: Option<String>,
    pub done: bool,
    pub body: Option<String>,
    pub first_seen: String,
    pub prev_due_utc: Option<String>,
    pub due_changed_at: Option<String>,
}

impl Item {
    fn from_row(row: &Row) -> rusqlite::Result<Item> {
        Ok(Item {
            id: row.get("id")?,
            source: row.get("source")?,
            kind: row.get("kind")?,
            course: row.get::<_, Option<String>>("course")?.unwrap_or_default(),
            title: row.get("title")?,
            due_utc: row.get("due_utc")?,
            url: row.get("url")?,
            done: row.get("done")?,
            body: row.get("body")?,
            first_seen: row.get("first_seen")?,
            prev_due_utc: row.get("prev_due_utc")?,
            due_changed_at: row.get("due_changed_at")?,
        })
    }

    pub fn due(&self) -> Option<DateTime<Utc>> {
        parse_utc(self.due_utc.as_deref()?)
    }

    pub fn previous_due(&self) -> Option<DateTime<Utc>> {
        parse_utc(self.prev_due_utc.as_deref()?)
    }
}

pub struct Store(pub Connection);

impl Store {
    pub fn open() -> Result<Store> {
        let db = Connection::open(root().join("schoolboard.db"))?;
        db.busy_timeout(Duration::from_secs(10))?;
        db.execute_batch(SCHEMA)?;
        Ok(Store(db))
    }

    pub fn items(&self, clauses: &str, args: &[&str]) -> Result<Vec<Item>> {
        let mut query = self.0.prepare(&format!("SELECT * FROM items WHERE {clauses}"))?;
        let rows = query.query_map(params_from_iter(args), Item::from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn item(&self, id: &str) -> Result<Option<Item>> {
        Ok(self.items("id = ?", &[id])?.pop())
    }

    pub fn upsert(&mut self, items: &[Item]) -> Result<(usize, usize)> {
        let now = now_iso();
        let waiting = self.pending()?;
        let (mut new, mut updated) = (0, 0);
        let batch = self.0.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for item in items {
            let done = waiting.get(&item.id).copied().unwrap_or(item.done);
            let old: Option<Option<String>> =
                batch.query_row("SELECT due_utc FROM items WHERE id = ?", [&item.id], |r| r.get(0)).optional()?;
            let Some(old_due) = old else {
                batch.execute(
                    "INSERT INTO items (id, source, kind, course, title, due_utc, url, done, body, first_seen, last_seen)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                    params![
                        item.id,
                        item.source,
                        item.kind,
                        item.course,
                        item.title,
                        item.due_utc,
                        item.url,
                        done,
                        item.body,
                        now
                    ],
                )?;
                new += 1;
                continue;
            };
            batch.execute(
                "UPDATE items SET source=?2, kind=?3, course=?4, title=?5, due_utc=?6, url=?7, done=?8, body=?9,
                 last_seen=?10 WHERE id=?1",
                params![
                    item.id,
                    item.source,
                    item.kind,
                    item.course,
                    item.title,
                    item.due_utc,
                    item.url,
                    done,
                    item.body,
                    now
                ],
            )?;
            if old_due.is_some() && item.due_utc.is_some() && old_due != item.due_utc {
                batch.execute(
                    "UPDATE items SET prev_due_utc=?2, due_changed_at=?3 WHERE id=?1",
                    params![item.id, old_due, now],
                )?;
            }
            updated += 1;
        }
        batch.commit()?;
        Ok((new, updated))
    }

    pub fn delete(&mut self, ids: &[String]) -> Result<()> {
        let batch = self.0.transaction()?;
        for id in ids {
            batch.execute("DELETE FROM items WHERE id = ?", [id])?;
        }
        Ok(batch.commit()?)
    }

    /// None if it refused: losing more than half the window at once is a partial answer, not a clear-out.
    pub fn retire_canvas(&mut self, seen: &HashSet<&str>, start: &str, end: &str) -> Result<Option<usize>> {
        let clauses = format!("source = 'canvas' AND {NOT_WORK} AND due_utc >= ? AND due_utc < ?");
        let rows = self.items(&clauses, &[start, end])?;
        let gone: Vec<_> = rows.iter().filter(|r| !seen.contains(r.id.as_str())).map(|r| r.id.clone()).collect();
        if gone.len() > (rows.len() / 2).max(5) {
            return Ok(None);
        }
        self.delete(&gone)?;
        Ok(Some(gone.len()))
    }

    pub fn pending(&self) -> Result<HashMap<String, bool>> {
        let mut query = self.0.prepare("SELECT id, done FROM pending")?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_meta(&self, key: &str, value: &impl Serialize) -> Result<()> {
        self.0.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    pub fn meta<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let text: String = self.0.query_row("SELECT value FROM meta WHERE key = ?", [key], |r| r.get(0)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn upcoming(&self, now: DateTime<Utc>, limit: usize) -> Result<Vec<Item>> {
        let base = format!("done = 0 AND due_utc IS NOT NULL AND {NOT_WORK} AND due_utc > ?");
        let (floor, now) = (iso(&(now - TimeDelta::days(14))), iso(&now));
        let mut out = self.items(&format!("{base} AND due_utc <= ? ORDER BY due_utc"), &[&floor, &now])?;
        out.extend(self.items(&format!("{base} ORDER BY due_utc LIMIT {limit}"), &[&now])?);
        Ok(out)
    }

    pub fn recently_changed(&self) -> Result<Vec<(bool, Item)>> {
        let baseline: String = match self.meta("changed_baseline") {
            Some(at) => at,
            None if self.items("1 LIMIT 1", &[])?.is_empty() => return Ok(vec![]),
            None => {
                let now = now_iso();
                self.set_meta("changed_baseline", &now)?;
                now
            }
        };
        let floor = iso(&(Utc::now() - TimeDelta::hours(36)));
        let new_floor = floor.clone().max(baseline);
        let clauses = format!(
            "done = 0 AND {NOT_WORK} AND (first_seen > ? OR due_changed_at > ?)
             ORDER BY COALESCE(due_changed_at, first_seen) DESC LIMIT 6"
        );
        let rows = self.items(&clauses, &[&new_floor, &floor])?;
        Ok(rows.into_iter().map(|r| (r.first_seen > new_floor, r)).collect())
    }

    pub fn appointments(&self) -> Result<Vec<Item>> {
        self.items("kind = 'appointment' AND due_utc > ? ORDER BY due_utc LIMIT 6", &[&now_iso()])
    }

    pub fn mail(&self) -> Result<Vec<Item>> {
        self.items("kind = 'mail' ORDER BY done, due_utc DESC LIMIT 8", &[])
    }

    pub fn announcements(&self) -> Result<Vec<Item>> {
        self.items("kind = 'announcement' ORDER BY COALESCE(due_utc, first_seen) DESC LIMIT 8", &[])
    }

    pub fn completed(&self) -> Result<Vec<Item>> {
        let clauses = format!(
            "done = 1 AND {NOT_WORK} AND (due_utc IS NOT NULL OR source = 'local')
             ORDER BY COALESCE(due_utc, last_seen) DESC LIMIT 40"
        );
        self.items(&clauses, &[])
    }

    pub fn personal(&self) -> Result<Vec<Item>> {
        self.items("source = 'local' AND done = 0 ORDER BY (due_utc IS NULL), due_utc LIMIT 40", &[])
    }

    pub fn workload(&self, tz: Tz) -> Result<HashMap<chrono::NaiveDate, (usize, usize)>> {
        let mut out = HashMap::new();
        for item in self.items(&format!("{NOT_WORK} AND due_utc IS NOT NULL"), &[])? {
            if let Some(due) = item.due() {
                let slot: &mut (usize, usize) = out.entry(due.with_timezone(&tz).date_naive()).or_default();
                slot.0 += 1;
                slot.1 += usize::from(item.done);
            }
        }
        Ok(out)
    }

    pub fn add_personal(&mut self, title: &str, due_utc: Option<String>) -> Result<()> {
        let mut id = [0u8; 6];
        getrandom::getrandom(&mut id)?;
        let id = format!("local:{}", id.iter().map(|b| format!("{b:02x}")).collect::<String>());
        let (source, kind, course) = ("local".into(), "task".into(), "Mine".into());
        self.upsert(&[Item { id, source, kind, course, title: title.trim().into(), due_utc, ..Item::default() }])?;
        Ok(())
    }
}
