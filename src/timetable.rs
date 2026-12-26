use chrono::{Datelike, Days, NaiveDate, NaiveTime};
use chrono_tz::Tz;
use serde::Deserialize;

use crate::util::{at_time, or_default, parse_day, usable, Local};

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Schedule {
    #[serde(deserialize_with = "or_default")]
    pub term: String,
    pub term_start: Option<NaiveDate>,
    pub term_end: Option<NaiveDate>,
    pub exam_start: Option<NaiveDate>,
    pub exam_end: Option<NaiveDate>,
    pub timezone: Option<String>,
    #[serde(deserialize_with = "usable")]
    pub no_class_days: Vec<Holiday>,
    #[serde(deserialize_with = "usable")]
    pub courses: Vec<Course>,
    #[serde(deserialize_with = "usable")]
    pub exams: Vec<Exam>,
}

#[derive(Deserialize, Clone)]
pub struct Holiday {
    pub date: NaiveDate,
    pub name: Option<String>,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Course {
    pub code: String,
    #[serde(deserialize_with = "or_default")]
    pub title: String,
    #[serde(deserialize_with = "or_default")]
    pub days: Vec<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    #[serde(deserialize_with = "or_default")]
    pub room: String,
    #[serde(deserialize_with = "or_default")]
    pub instructor: String,
    pub online: bool,
    pub starts_on: Option<NaiveDate>,
    pub ends_on: Option<NaiveDate>,
    pub site_course: Option<String>,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Exam {
    pub course: String,
    pub date: String,
    pub start: Option<String>,
    pub end: Option<String>,
    pub room: String,
}

pub struct Meeting<'a> {
    pub course: &'a Course,
    pub day: NaiveDate,
    pub start: Local,
    pub end: Local,
}

#[derive(PartialEq, Clone, Copy)]
pub enum Status {
    Upcoming,
    Current,
    Past,
}

impl Meeting<'_> {
    pub fn code(&self) -> &str {
        &self.course.code
    }

    pub fn status(&self, now: &Local) -> Status {
        if *now < self.start {
            Status::Upcoming
        } else if *now <= self.end {
            Status::Current
        } else {
            Status::Past
        }
    }

    pub fn minutes_until(&self, now: &Local) -> i64 {
        (self.start - *now).num_seconds().div_euclid(60)
    }
}

pub fn monday_of(day: NaiveDate) -> NaiveDate {
    day - Days::new(day.weekday().num_days_from_monday().into())
}

impl Schedule {
    pub fn term_name(&self) -> &str {
        if self.term.is_empty() {
            "Term"
        } else {
            &self.term
        }
    }

    pub fn no_class_reason(&self, day: NaiveDate) -> Option<String> {
        if let Some(start) = self.term_start.filter(|start| day < *start) {
            return Some(format!("{} starts {}", self.term_name(), start.format("%B %-d")));
        }
        if self.term_end.is_some_and(|end| day > end) {
            return Some(match (self.exam_start, self.exam_end) {
                (Some(first), Some(last)) if first <= day && day <= last => "Final exam period".into(),
                (_, Some(last)) if day > last => format!("{} is over", self.term_name()),
                _ => "Classes have ended".into(),
            });
        }
        let holiday = self.no_class_days.iter().find(|h| h.date == day)?;
        Some(holiday.name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| "No classes".into()))
    }

    pub fn meetings_on(&self, day: NaiveDate, tz: Tz) -> Vec<Meeting<'_>> {
        if self.no_class_reason(day).is_some() {
            return vec![];
        }
        let weekday = day.format("%a").to_string();
        let time = |text: &Option<String>| NaiveTime::parse_from_str(text.as_deref()?, "%H:%M").ok();
        let mut out: Vec<_> = self
            .courses
            .iter()
            .filter(|c| !c.online && c.days.contains(&weekday))
            .filter(|c| c.starts_on.is_none_or(|first| day >= first) && c.ends_on.is_none_or(|last| day <= last))
            .filter_map(|course| {
                let (start, end) = (at_time(day, time(&course.start)?, tz), at_time(day, time(&course.end)?, tz));
                Some(Meeting { course, day, start, end })
            })
            .collect();
        out.sort_by_key(|m| m.start);
        out
    }

    pub fn current_and_next(&self, now: &Local) -> (Option<Meeting<'_>>, Option<Meeting<'_>>) {
        let (today, tz) = (now.date_naive(), now.timezone());
        let first = |status| self.meetings_on(today, tz).into_iter().find(|m| m.status(now) == status);
        let next = first(Status::Upcoming)
            .or_else(|| (1..=7).find_map(|n| self.meetings_on(today + Days::new(n), tz).into_iter().next()));
        (first(Status::Current), next)
    }
}

impl Exam {
    pub fn day(&self) -> Option<NaiveDate> {
        parse_day(&self.date)
    }
}
