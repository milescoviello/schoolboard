use std::collections::{HashMap, HashSet};

use anyhow::Result;
use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::Config;
use crate::store::{Item, Store, NOT_WORK};
use crate::util::{expand, iso, or_default, parse_stamp, parse_utc, re, usable};

pub const KIND: &str = "said in class";
pub const SOURCE: &str = "scribe";
const LINKS: &str = "scribe_links";

pub type Links = HashMap<String, Vec<Said>>;

#[derive(Deserialize)]
struct Index {
    version: i64,
    #[serde(default, deserialize_with = "usable")]
    lectures: Vec<Lecture>,
}

#[derive(Deserialize, Clone)]
pub struct Lecture {
    pub course: String,
    pub date: NaiveDate,
    start: String,
    pub lecture: Option<i64>,
    #[serde(default, deserialize_with = "or_default")]
    pub topic: String,
    #[serde(default, deserialize_with = "usable")]
    pub recap: Vec<String>,
    #[serde(default, deserialize_with = "usable")]
    deadlines: Vec<Deadline>,
    notes_note: Option<Value>,
}

#[derive(Deserialize, Clone)]
struct Deadline {
    id: String,
    what: String,
    due: String,
    #[serde(default, deserialize_with = "or_default")]
    quote: String,
    t: Option<Value>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Said {
    pub lecture: Option<i64>,
    pub date: String,
    #[serde(default, deserialize_with = "or_default")]
    pub quote: String,
    pub what: String,
    t: Option<Value>,
    notes_note: Option<Value>,
}

impl Said {
    pub fn which(&self) -> String {
        self.lecture.map_or("Lecture".into(), |n| format!("Lec {n}"))
    }
}

impl Lecture {
    pub fn started(&self) -> DateTime<Utc> {
        parse_utc(&self.start).unwrap_or_default()
    }
}

/// A time without an offset is unusable: it would be read in the wrong zone.
fn aware(text: &str) -> bool {
    parse_stamp(text).is_some_and(|(_, offset)| offset.is_some())
}

pub fn load(config: &Config) -> Option<Vec<Lecture>> {
    let text = std::fs::read_to_string(expand(&config.scribe_index)).ok()?;
    let index: Index = serde_json::from_str(&text).ok().filter(|index: &Index| index.version == 1)?;
    let mut lectures = index.lectures;
    lectures.retain(|l| !l.course.is_empty() && aware(&l.start));
    for lecture in &mut lectures {
        lecture.deadlines.retain(|d| !d.id.is_empty() && aware(&d.due));
    }
    Some(lectures)
}

fn words(text: &str) -> HashSet<String> {
    const STOP: &str =
        " a an and are as at be by class classes do due for from in into is it its next of on one or our \
        plus the their this to two three your you we before after about why how what which bring please \
        monday tuesday wednesday thursday friday saturday sunday today tomorrow tonight week weekend ";
    let same = |word: &str| match word {
        "hw" => "homework".into(),
        "reading" | "readings" | "reread" => "read".into(),
        "quizzes" => "quiz".into(),
        "articles" | "chapters" | "reflections" | "posts" | "problems" | "questions" | "drafts" | "exams" => {
            word[..word.len() - 1].to_string()
        }
        word => word.to_string(),
    };
    let text = text.to_lowercase();
    let words = re!(r"[a-z]+").find_iter(&text).map(|word| same(word.as_str()));
    words.filter(|word| word.len() > 2 && !STOP.contains(&format!(" {word} "))).collect()
}

fn numbers(text: &str) -> HashSet<String> {
    const SPELLED: [&str; 11] =
        ["two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
    // A spelled number names something only after such a word: "read two articles" is a count, not article 2.
    let named = re!(concat!(
        r"\b(?:homework|hw|problem set|pset|quiz|lab|essay|chapter|lecture|exam|midterm|project|assignment|week|unit|part",
        r"|module|reflection|draft)\s+(two|three|four|five|six|seven|eight|nine|ten|eleven|twelve)\b"
    ));
    let mut out: HashSet<_> = re!(r"\d+").find_iter(text).map(|n| n.as_str().to_string()).collect();
    for found in named.captures_iter(&text.to_lowercase()) {
        out.extend(SPELLED.iter().position(|word| *word == &found[1]).map(|n| (n + 2).to_string()));
    }
    out
}

/// A wrong match hides a deadline and a missed one only shows it twice, so this leans towards missing.
fn canvas_item<'a>(deadline: &Deadline, course: &str, rows: &'a [Item], tz: Tz) -> Option<&'a Item> {
    let day = |at: DateTime<Utc>| at.with_timezone(&tz).date_naive();
    let due = day(parse_utc(&deadline.due)?);
    let said = words(&format!("{} {}", deadline.what, deadline.quote));
    let said_numbers = numbers(&deadline.what);
    let mut best = (0, None);
    for row in rows.iter().filter(|row| row.course == course && row.id.starts_with("canvas:")) {
        let dates = [row.due(), row.previous_due()];
        if !dates.into_iter().flatten().any(|at| (day(at) - due).num_days().abs() <= 1) {
            continue;
        }
        let row_numbers = numbers(&row.title);
        if !said_numbers.is_empty() && !row_numbers.is_empty() && said_numbers.is_disjoint(&row_numbers) {
            continue;
        }
        let title = words(&row.title);
        let score = said.intersection(&title).count();
        if (score >= 2 || (score == 1 && title.len() == 1)) && score > best.0 {
            best = (score, Some(row));
        }
    }
    best.1
}

pub fn collect(store: &mut Store, config: &Config, tz: Tz) -> Result<Option<String>> {
    let Some(lectures) = load(config) else { return Ok(None) };
    let rows = store.items(&format!("source = 'canvas' AND {NOT_WORK} AND due_utc IS NOT NULL"), &[])?;
    let (mut items, mut links) = (vec![], Links::new());
    for lecture in &lectures {
        for deadline in &lecture.deadlines {
            let said = Said {
                lecture: lecture.lecture,
                date: lecture.date.to_string(),
                quote: deadline.quote.clone(),
                what: deadline.what.clone(),
                t: deadline.t.clone(),
                notes_note: lecture.notes_note.clone(),
            };
            if let Some(row) = canvas_item(deadline, &lecture.course, &rows, tz) {
                links.entry(row.id.clone()).or_default().push(said);
                continue;
            }
            items.push(Item {
                id: deadline.id.clone(),
                source: SOURCE.into(),
                kind: KIND.into(),
                course: lecture.course.clone(),
                title: deadline.what.clone(),
                due_utc: parse_utc(&deadline.due).map(|at| iso(&at)),
                done: store.item(&deadline.id)?.is_some_and(|old| old.done),
                body: Some(serde_json::to_string(&said)?),
                ..Item::default()
            });
        }
    }
    store.upsert(&items)?;
    let keep: HashSet<_> = items.iter().map(|item| &item.id).collect();
    let had = store.items("source = ?", &[SOURCE])?;
    store.delete(&had.into_iter().map(|row| row.id).filter(|id| !keep.contains(id)).collect::<Vec<_>>())?;
    store.set_meta(LINKS, &links)?;
    let matched: usize = links.values().map(Vec::len).sum();
    Ok(Some(format!(
        "lectures: {} recorded, {} deadline(s) of their own, {matched} matched to Canvas",
        lectures.len(),
        items.len()
    )))
}

pub fn links(store: &Store) -> Links {
    store.meta(LINKS).unwrap_or_default()
}

pub fn said_about(item: &Item, links: &Links) -> Vec<Said> {
    match &item.body {
        Some(body) if item.source == SOURCE => serde_json::from_str(body).into_iter().collect(),
        _ => links.get(&item.id).cloned().unwrap_or_default(),
    }
}

pub fn last_before<'a>(lectures: &'a [Lecture], course: &str, when: DateTime<Utc>) -> Option<&'a Lecture> {
    let earlier = |l: &&Lecture| l.course == course && !l.topic.is_empty() && l.started() < when;
    lectures.iter().filter(earlier).max_by_key(|l| l.started())
}
