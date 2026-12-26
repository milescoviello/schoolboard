use std::collections::{BTreeMap, HashSet};

use anyhow::{Context, Result};
use chrono::{Datelike, Days, NaiveDate, NaiveTime, TimeDelta, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::Dining;
use crate::util::{at_time, fetch_text, load_json, now_iso, or_default, plural, save_json, squash, Local};

const CACHE: &str = "dining.json";
const API: &str = "https://apiv4.dineoncampus.com";

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Menus {
    fetched_at: String,
    #[serde(deserialize_with = "or_default")]
    pub days: BTreeMap<NaiveDate, Day>,
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Day {
    hours: Option<Vec<(i64, i64)>>,
    #[serde(deserialize_with = "or_default")]
    pub meals: Vec<Meal>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Meal {
    pub name: String,
    pub slug: String,
    pub stations: Vec<Station>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Station {
    pub name: String,
    pub items: Vec<Dish>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Dish {
    pub name: String,
    pub tags: Vec<String>,
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn clean(value: &Value) -> String {
    squash(value.as_str().unwrap_or_default())
}

fn named(value: &Value, fallback: &str) -> String {
    Some(clean(value)).filter(|name| !name.is_empty()).unwrap_or_else(|| fallback.into())
}

fn fetch(path: &str, params: &[(&str, &str)]) -> Result<Value> {
    let query = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(params).finish();
    let what = path.trim_end_matches('/').rsplit('/').next().unwrap_or(path);
    let body = fetch_text(&format!("{API}{path}?{query}")).with_context(|| what.to_string())?;
    serde_json::from_str(&body).with_context(|| what.to_string())
}

fn stations(period: &Value) -> Vec<Station> {
    let dishes = |category: &Value| {
        let mut seen = HashSet::new();
        let badge = |f: &&Value| !clean(&f["icon"]).is_empty() || f["icon"].as_bool() == Some(true);
        list(&category["items"])
            .map(|item| Dish {
                name: clean(&item["name"]),
                tags: list(&item["filters"])
                    .filter(badge)
                    .map(|f| clean(&f["name"]))
                    .filter(|t| !t.is_empty())
                    .collect(),
            })
            .filter(|dish| !dish.name.is_empty() && seen.insert(dish.name.to_lowercase()))
            .collect::<Vec<_>>()
    };
    list(&period["categories"])
        .map(|category| Station { name: named(&category["name"], "Other"), items: dishes(category) })
        .filter(|station| !station.items.is_empty())
        .collect()
}

fn hours(body: &Value, location: &str) -> BTreeMap<String, Vec<(i64, i64)>> {
    let number = |v: &Value| v.as_i64().or_else(|| v.as_str()?.parse().ok());
    let span = |day: &Value, hours: &Value| {
        if [&day["always_open"], &hours["always_open"]].iter().any(|v| v.as_bool() == Some(true)) {
            return Some((0, 24 * 60));
        }
        let at = |h: &str, m: &str| Some(number(&hours[h])? * 60 + number(&hours[m])?);
        Some((at("start_hour", "start_minutes")?, at("end_hour", "end_minutes")?))
    };
    list(&body["theLocations"])
        .filter(|place| place["id"] == location)
        .flat_map(|place| list(&place["week"]))
        .filter_map(|day| {
            let closed = day["closed"].as_bool() == Some(true);
            let mut spans: Vec<_> = list(&day["hours"]).filter(|_| !closed).filter_map(|h| span(day, h)).collect();
            spans.sort();
            Some((day["date"].as_str()?.to_string(), spans))
        })
        .collect()
}

/// A meal's id is regenerated now and then, and a stale one answers with no stations, so each day starts from its
/// list of meals. That list carries the first meal's menu too.
fn fetch_day(location: &str, day: &str) -> Result<Vec<Meal>> {
    let listing = fetch(&format!("/locations/{location}/periods/"), &[("date", day)])?;
    let first = &listing["menu"]["period"];
    let mut meals = vec![];
    for period in list(&listing["periods"]) {
        let (id, slug) = (period["id"].as_str().unwrap_or_default(), clean(&period["slug"]).to_lowercase());
        if id.is_empty() || slug == "everyday" {
            continue;
        }
        let stations = if first["id"] == id && list(&first["categories"]).next().is_some() {
            stations(first)
        } else {
            let menu = fetch(&format!("/locations/{location}/menu"), &[("date", day), ("period", id)])?;
            stations(&menu["period"])
        };
        meals.push(Meal { name: named(&period["name"], "Meal"), slug, stations });
    }
    Ok(meals)
}

pub fn load() -> Menus {
    load_json(CACHE).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

/// What comes back empty keeps what the cache had. The first failure ends the run: every later request would wait
/// out the same timeout while holding the lock the Canvas sync needs.
pub fn refresh(settings: &Dining, today: NaiveDate) -> Result<(Menus, String, usize)> {
    let old = load().days;
    let mut menus = Menus { fetched_at: now_iso(), days: BTreeMap::new() };
    let (mut open, mut asked) = (BTreeMap::new(), HashSet::new());
    let (mut fetched, mut served, mut trouble) = (0, 0, String::new());
    let window: Vec<_> = (0..settings.days.max(1)).map(|n| today + Days::new(n)).collect();
    for (index, day) in window.iter().enumerate() {
        let iso = day.to_string();
        let was = old.get(day).cloned().unwrap_or_default();
        let mut look = || {
            let sunday = *day - Days::new(day.weekday().num_days_from_sunday().into());
            if !settings.site_id.is_empty() && asked.insert(sunday) {
                let params = [
                    ("site_id", settings.site_id.as_str()),
                    ("date", &iso),
                    ("location_id", &settings.location_id),
                    ("locale", "en"),
                ];
                open.extend(hours(&fetch("/locations/weekly_schedule", &params)?, &settings.location_id));
            }
            fetch_day(&settings.location_id, &iso)
        };
        let mut meals = match look() {
            Ok(meals) => meals,
            Err(e) => {
                trouble = format!(", failed ({e:#})");
                menus.days.extend(window[index..].iter().filter_map(|d| Some((*d, old.get(d)?.clone()))));
                break;
            }
        };
        for meal in meals.iter_mut().filter(|m| m.stations.is_empty()) {
            if let Some(last) = was.meals.iter().find(|m| m.slug == meal.slug) {
                meal.stations.clone_from(&last.stations);
            }
        }
        if meals.is_empty() && !was.meals.is_empty() {
            meals = was.meals;
            trouble = ", a day came back empty, keeping the last copy".into();
        }
        fetched += 1;
        served += meals.iter().filter(|m| !m.stations.is_empty()).count();
        menus.days.insert(*day, Day { hours: open.get(&iso).cloned().or(was.hours), meals });
    }
    if fetched > 0 {
        save_json(CACHE, &menus)?;
    }
    Ok((menus, format!("{fetched} day{}, {served} meals{trouble}", plural(fetched)), fetched))
}

pub struct Pick<'a> {
    pub day: NaiveDate,
    pub meal: &'a Meal,
    pub meals: Vec<&'a Meal>,
    pub spans: Option<Vec<(Local, Local)>>,
}

fn open_spans(entry: &Day, day: NaiveDate, now: &Local) -> Option<Vec<(Local, Local)>> {
    let midnight = at_time(day, NaiveTime::MIN, now.timezone());
    let at = |minutes| midnight + TimeDelta::minutes(minutes);
    let hours = entry.hours.as_ref()?.iter();
    Some(hours.map(|(start, end)| (at(*start), at(if end <= start { end + 24 * 60 } else { *end }))).collect())
}

pub fn current<'a>(menus: &'a Menus, now: &Local, settings: &Dining, want: Option<&str>) -> Option<Pick<'a>> {
    let starts_by = |slug: &str| {
        let start = NaiveTime::parse_from_str(settings.meal_from.get(slug)?, "%H:%M").ok()?;
        Some(now.hour() * 60 + now.minute() >= start.hour() * 60 + start.minute())
    };
    menus.days.range(now.date_naive()..).find_map(|(day, entry)| {
        let meals: Vec<_> = entry.meals.iter().filter(|m| !m.stations.is_empty()).collect();
        let spans = open_spans(entry, *day, now);
        if spans.as_ref().is_some_and(|spans| !spans.iter().any(|(_, end)| end > now)) {
            return None;
        }
        let first = *meals.first()?;
        let tapped = meals.iter().find(|m| Some(m.slug.as_str()) == want);
        let on = || meals.iter().rev().find(|m| *day == now.date_naive() && starts_by(&m.slug) == Some(true));
        let meal = tapped.or_else(on).copied().unwrap_or(first);
        Some(Pick { day: *day, meal, meals, spans })
    })
}

const USUAL_OVERLAP: f64 = 0.8;

pub fn usual<'a>(menus: &Menus, day: NaiveDate, meal: &'a Meal) -> HashSet<&'a str> {
    let dishes = |s: &Station| s.items.iter().map(|dish| dish.name.to_lowercase()).collect::<HashSet<_>>();
    let others: Vec<_> = menus
        .days
        .iter()
        .filter(|(other, _)| **other != day)
        .flat_map(|(_, entry)| entry.meals.iter().filter(|m| m.slug == meal.slug))
        .collect();
    let repeats = |station: &&Station| {
        let here = dishes(station);
        others.iter().any(|other| {
            let there = other.stations.iter().find(|s| s.name == station.name).map(dishes).unwrap_or_default();
            here.intersection(&there).count() as f64 >= USUAL_OVERLAP * here.union(&there).count() as f64
        })
    };
    let out: HashSet<_> = meal.stations.iter().filter(repeats).map(|s| s.name.as_str()).collect();
    if out.len() == meal.stations.len() {
        HashSet::new()
    } else {
        out
    }
}
