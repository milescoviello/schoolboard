use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use anyhow::Result;
use chrono::{TimeDelta, Utc};
use chrono_tz::Tz;
use serde::Deserialize;

use crate::store::Item;
use crate::timetable::Schedule;
use crate::util::{alnum_upper, cut, iso, load_json, now_iso, or_default, parse_utc, re, root, usable};

#[derive(Deserialize)]
struct Drop {
    #[serde(default)]
    generated_at: Option<String>,
    #[serde(default, deserialize_with = "usable")]
    messages: Vec<Message>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Message {
    id: String,
    #[serde(deserialize_with = "or_default")]
    received_at: String,
    #[serde(deserialize_with = "or_default")]
    sender: String,
    #[serde(deserialize_with = "or_default")]
    from_address: String,
    #[serde(deserialize_with = "or_default")]
    subject: String,
    #[serde(deserialize_with = "or_default")]
    preview: String,
    web_link: Option<String>,
    is_read: serde_json::Value,
}

impl Message {
    fn read(&self) -> bool {
        self.is_read.as_bool().unwrap_or_else(|| self.is_read.as_i64().unwrap_or(0) != 0)
    }
}

pub struct Mail {
    pub items: Vec<Item>,
    pub scanned: usize,
    pub dropped: usize,
    pub generated_at: Option<String>,
}

fn surname(instructor: &str) -> String {
    const SUFFIXES: [&str; 9] = ["PHD", "MD", "JR", "SR", "II", "III", "MS", "MA", "MBA"];
    let mut chunks: Vec<_> = instructor.split(',').map(str::trim).filter(|c| !c.is_empty()).collect();
    while chunks.len() > 1 && chunks.last().is_some_and(|c| SUFFIXES.contains(&alnum_upper(c).as_str())) {
        chunks.pop();
    }
    match chunks[..] {
        [] => String::new(),
        [name] => alnum_upper(name.split_whitespace().rfind(|p| *p != ".").unwrap_or_default()),
        [surname, ..] => alnum_upper(surname),
    }
}

struct Matcher<'a> {
    codes: Vec<(String, &'a str)>,
    names: HashMap<String, &'a str>,
}

impl<'a> Matcher<'a> {
    fn new(schedule: &'a Schedule) -> Self {
        let mut names = HashMap::new();
        for course in &schedule.courses {
            let name = surname(&course.instructor);
            if name.len() >= 4 {
                names.entry(name).or_insert(course.code.as_str());
            }
        }
        Matcher { codes: schedule.courses.iter().map(|c| (alnum_upper(&c.code), c.code.as_str())).collect(), names }
    }

    fn course(&self, message: &Message) -> Option<&'a str> {
        let sender = format!("{} {}", message.sender, message.from_address);
        let coded = [&sender, &message.subject].into_iter().find_map(|text| {
            let blob = alnum_upper(text);
            self.codes.iter().find(|(code, _)| blob.contains(code)).map(|(_, course)| *course)
        });
        // Whole words only: as a substring, a short surname turns up inside other names and company names.
        let words: HashSet<_> =
            re!(r"[A-Za-z0-9][A-Za-z0-9'\-]*").find_iter(&sender).map(|w| alnum_upper(w.as_str())).collect();
        coded.or_else(|| words.iter().find_map(|word| self.names.get(word)).copied())
    }
}

pub fn collect(schedule: &Schedule, tz: Tz) -> Result<Option<Mail>> {
    let Some(data) = load_json("mail.json") else { return Ok(None) };
    let data: Drop = serde_json::from_value(data)?;
    let matcher = Matcher::new(schedule);
    let cutoff = Utc::now() - TimeDelta::days(21);
    let (mut items, mut dropped) = (vec![], vec![]);
    for message in &data.messages {
        let Some(when) = parse_utc(&message.received_at).filter(|when| *when >= cutoff) else { continue };
        let Some(course) = matcher.course(message) else {
            dropped.push((when, message));
            continue;
        };
        let subject = Some(message.subject.clone()).filter(|s| !s.is_empty());
        items.push(Item {
            id: format!("mail:{}", message.id),
            source: "mail".into(),
            kind: "mail".into(),
            course: course.into(),
            title: subject.unwrap_or_else(|| "(no subject)".into()),
            due_utc: Some(iso(&when)),
            url: message.web_link.clone(),
            done: message.read(),
            body: Some(cut(&message.preview, 300)),
            ..Item::default()
        });
    }
    dropped.sort_by_key(|(when, _)| std::cmp::Reverse(*when));
    let mut log = format!(
        "# mail the filter dropped, as of {}\n# if something here should be on the board, the matcher needs widening\n\n",
        now_iso()
    );
    for (when, message) in &dropped {
        let when = when.with_timezone(&tz).format("%Y-%m-%d %H:%M");
        let state = if message.read() { "read  " } else { "UNREAD" };
        writeln!(log, "{when}  {state}  {:<44}  {}", cut(&message.from_address, 44), cut(&message.subject, 70))?;
    }
    std::fs::write(root().join("mail-dropped.log"), log)?;
    let (scanned, dropped) = (data.messages.len(), dropped.len());
    Ok(Some(Mail { items, scanned, dropped, generated_at: data.generated_at }))
}
