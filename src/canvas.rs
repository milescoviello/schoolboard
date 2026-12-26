use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};

use anyhow::{anyhow, bail, Context, Result};
use chrono::{TimeDelta, Utc};
use serde::Serialize;
use serde_json::{json, Value};

use crate::config::CanvasSettings;
use crate::store::Item;
use crate::timetable::Schedule;
use crate::util::{alnum_upper, body_text, cut, http, re, squash, strip_tags};

pub struct Canvas {
    base: String,
    token: String,
}

pub struct Listing {
    pub rows: Vec<Value>,
    pub complete: bool,
}

pub struct Report {
    pub courses: usize,
    pub complete: bool,
    pub note: Option<String>,
    pub grades: Vec<Value>,
}

fn explain(error: ureq::Error) -> anyhow::Error {
    match error {
        ureq::Error::Status(401, _) => anyhow!(
            "Canvas rejected the token (401). It may be expired or revoked — \
             generate a new one at Account > Settings > New Access Token."
        ),
        ureq::Error::Status(code, reply) => {
            let url = reply.get_url().to_string();
            let detail = cut(&body_text(reply).unwrap_or_default(), 200);
            anyhow!("Canvas returned HTTP {code} for {url} {detail}")
        }
        ureq::Error::Transport(why) => anyhow!("Could not reach Canvas: {why}"),
    }
}

fn next_link(header: &str) -> Option<String> {
    let link = header.split(',').find(|part| part.contains("rel=\"next\""))?;
    Some(link.split(';').next()?.trim().trim_matches(['<', '>']).to_string())
}

impl Canvas {
    pub fn new(settings: &CanvasSettings) -> Canvas {
        Canvas { base: settings.base_url.trim_end_matches('/').into(), token: settings.token.clone() }
    }

    fn request(&self, method: &str, url: &str) -> ureq::Request {
        http()
            .request(method, url)
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("Accept", "application/json")
    }

    fn one(&self, url: &str) -> Result<(Value, Option<String>)> {
        let reply = self.request("GET", url).call().map_err(explain)?;
        let next = reply.header("Link").and_then(next_link);
        Ok((serde_json::from_str(&body_text(reply)?).context("Canvas request failed")?, next))
    }

    pub fn get(&self, path: &str, params: &[(&str, &str)]) -> Result<Listing> {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("per_page", "100")
            .extend_pairs(params)
            .finish();
        let mut next = Some(format!("{}/api/v1/{path}?{query}", self.base));
        let mut rows = vec![];
        for _ in 0..20 {
            let Some(url) = next.take() else { break };
            let (data, link) = self.one(&url)?;
            match data {
                Value::Array(list) => rows.extend(list),
                other => rows.push(other),
            }
            next = link;
        }
        Ok(Listing { rows, complete: next.is_none() })
    }

    pub fn profile(&self) -> Result<Value> {
        self.get("users/self/profile", &[])?.rows.pop().context("Canvas sent no profile")
    }

    pub fn courses(&self) -> Result<Vec<Value>> {
        let params =
            [("enrollment_state", "active"), ("include", "term"), ("include", "total_scores"), ("state", "available")];
        Ok(self.get("courses", &params)?.rows)
    }

    /// Canvas refuses a second override for the same item, so an existing one is updated.
    pub fn set_complete(&self, kind: &str, id: &str, complete: bool) -> Result<()> {
        let same = |o: &&Value| text(o, "plannable_id") == id && o["plannable_type"] == kind;
        let overrides = self.get("planner/overrides", &[]).map(|l| l.rows).unwrap_or_default();
        let url = format!("{}/api/v1/planner/overrides", self.base);
        let request = match overrides.iter().find(same) {
            Some(old) => self
                .request("PUT", &format!("{url}/{}", text(old, "id")))
                .send_json(json!({"marked_complete": complete})),
            None => self.request("POST", &url).send_json(
                json!({"plannable_type": kind, "plannable_id": id.parse::<i64>()?, "marked_complete": complete}),
            ),
        };
        request.map(drop).map_err(explain)
    }
}

fn text(value: &Value, key: &str) -> String {
    match &value[key] {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn filled<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().filter_map(|key| value[*key].as_str()).find(|text| !text.is_empty())
}

/// The course code is tried before the name, because a lab's name can hold its lecture's code too.
pub fn course_labels(courses: &[Value], schedule: &Schedule) -> HashMap<i64, String> {
    let known: Vec<_> = schedule.courses.iter().map(|c| (alnum_upper(&c.code), &c.code)).collect();
    let label = |course: &Value| {
        let matched = ["course_code", "name"].iter().find_map(|field| {
            let blob = alnum_upper(course[*field].as_str()?);
            let found = known.iter().filter(|(code, _)| !code.is_empty());
            found.filter_map(|(code, pretty)| Some((blob.find(code)?, *pretty))).min()
        });
        match matched {
            Some((_, code)) => code.clone(),
            None => filled(course, &["course_code", "name"]).map_or(format!("Course {}", course["id"]), String::from),
        }
    };
    courses.iter().filter_map(|c| Some((c["id"].as_i64()?, label(c)))).collect()
}

fn kind_of(planned: &str, item: &Value) -> String {
    match planned {
        "discussion_topic" => "discussion",
        "calendar_event" => "event",
        "planner_note" => "note",
        "assessment_request" => "peer review",
        "sub_assignment" => match item["sub_assignment_tag"].as_str() {
            Some("reply_to_topic") => "initial post",
            Some("reply_to_entry") => "reply to classmates",
            _ => "checkpoint",
        },
        other => other,
    }
    .into()
}

/// An override is the answer when there is one: falling through to "submitted" would re-mark an undone item.
fn is_done(entry: &Value) -> bool {
    let yes = |v: &Value, keys: [&str; 2]| keys.iter().any(|key| v[*key].as_bool() == Some(true));
    match &entry["planner_override"] {
        Value::Object(_) => yes(&entry["planner_override"], ["marked_complete", "dismissed"]),
        _ => yes(&entry["submissions"], ["submitted", "excused"]),
    }
}

fn absolute(base: &str, entry: &Value) -> Option<String> {
    let url = entry["html_url"].as_str().unwrap_or_default();
    Some(if url.starts_with('/') { format!("{base}{url}") } else { url.into() })
}

fn planner_item(base: &str, labels: &HashMap<i64, String>, entry: &Value) -> Item {
    let item = &entry["plannable"];
    let planned = filled(entry, &["plannable_type"]).unwrap_or("note");
    let id = if item["id"].is_null() { text(entry, "plannable_id") } else { text(item, "id") };
    let due = filled(item, &["due_at"]).or(filled(entry, &["plannable_date"])).or(filled(item, &["todo_date"]));
    Item {
        id: format!("canvas:{planned}:{id}"),
        source: "canvas".into(),
        kind: kind_of(planned, item),
        course: label_of(labels, entry["course_id"].as_i64()),
        title: filled(item, &["title", "name"]).unwrap_or("(untitled)").into(),
        due_utc: due.map(String::from),
        url: absolute(base, entry),
        done: is_done(entry),
        ..Item::default()
    }
}

fn label_of(labels: &HashMap<i64, String>, id: Option<i64>) -> String {
    id.and_then(|id| labels.get(&id)).map_or("Canvas", String::as_str).into()
}

fn announcement(base: &str, labels: &HashMap<i64, String>, entry: &Value) -> Item {
    let course = entry["context_code"].as_str().and_then(|code| code.strip_prefix("course_")?.parse().ok());
    Item {
        id: format!("canvas:announcement:{}", text(entry, "id")),
        source: "canvas".into(),
        kind: "announcement".into(),
        course: label_of(labels, course),
        title: filled(entry, &["title"]).unwrap_or("(untitled)").into(),
        due_utc: entry["posted_at"].as_str().map(String::from),
        url: absolute(base, entry),
        body: Some(cut(&squash(&strip_tags(entry["message"].as_str().unwrap_or_default())), 400)),
        ..Item::default()
    }
}

fn grades(courses: &[Value], labels: &HashMap<i64, String>) -> Vec<Value> {
    let grade = |course: &Value| {
        let student = |e: &&Value| matches!(e["type"].as_str(), Some("student" | "StudentEnrollment"));
        let (score, grade) = ("computed_current_score", "computed_current_grade");
        let mine = course["enrollments"].as_array()?.iter().filter(student);
        let e = mine.into_iter().find(|e| !e[score].is_null() || filled(e, &[grade]).is_some())?;
        Some(json!({"course": label_of(labels, course["id"].as_i64()), "score": e[score], "grade": e[grade]}))
    };
    let mut out: Vec<_> = courses.iter().filter_map(grade).collect();
    out.sort_by(|a, b| {
        let score = |v: &Value| v["score"].as_f64().unwrap_or(f64::INFINITY);
        score(a).total_cmp(&score(b))
    });
    out
}

pub fn collect(settings: &CanvasSettings, schedule: &Schedule) -> Result<(Vec<Item>, Report)> {
    let api = Canvas::new(settings);
    let courses = api.courses()?;
    let labels = course_labels(&courses, schedule);
    let day = |offset| (Utc::now() + TimeDelta::days(offset)).format("%Y-%m-%d").to_string();
    let planner = api.get("planner/items", &[("start_date", &day(-14)), ("end_date", &day(45))])?;
    let mut items: Vec<_> = planner.rows.iter().map(|entry| planner_item(&api.base, &labels, entry)).collect();
    let mut note = None;
    if !labels.is_empty() {
        let (start, end) = (day(-14), day(1));
        let codes: Vec<_> = labels.keys().map(|id| format!("course_{id}")).collect();
        let mut params: Vec<_> = codes.iter().map(|code| ("context_codes[]", code.as_str())).collect();
        params.extend([("start_date", start.as_str()), ("end_date", end.as_str())]);
        match api.get("announcements", &params) {
            Ok(list) => items.extend(list.rows.iter().map(|entry| announcement(&api.base, &labels, entry))),
            Err(e) => note = Some(format!("announcements skipped: {e}")),
        }
    }
    // An account with courses and an empty planner is a partial answer, and must not clear the board.
    let complete = planner.complete && (!planner.rows.is_empty() || courses.is_empty());
    Ok((items, Report { courses: courses.len(), complete, note, grades: grades(&courses, &labels) }))
}

#[derive(Serialize, serde::Deserialize, Default, Clone)]
pub struct Description {
    pub text: String,
    pub files: Vec<LinkedFile>,
}

#[derive(Serialize, serde::Deserialize, Clone)]
pub struct LinkedFile {
    pub name: String,
    pub text: String,
}

fn html_to_text(html: &str) -> String {
    let html = re!(r"(?i)<br\s*/?>|</p>|</li>|</h\d>|</div>|</tr>").replace_all(html, "\n");
    let html = re!(r"(?i)<li[^>]*>").replace_all(&html, "- ");
    let html = re!(r"(?s)<[^>]+>").replace_all(&html, "");
    let text = html_escape::decode_html_entities(&html);
    text.lines().map(squash).filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n")
}

fn is_solution(name: &str) -> bool {
    let words = re!(r"[_.\-]+").replace_all(name, " ");
    re!(r"(?i)\bsolutions?\b|\bsol(?:n|ns|s)?\b|\bhws\d|answer key|\banswers\b|\bkey\b").is_match(&words)
}

const MAX_FILE_BYTES: u64 = 10_000_000;
const MAX_FILE_CHARS: usize = 40_000;

fn pdf_text(data: Vec<u8>) -> Result<String> {
    let mut child = Command::new("pdftotext")
        .args(["-layout", "-q", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdin = child.stdin.take().context("pdftotext has no stdin")?;
    let feed = std::thread::spawn(move || stdin.write_all(&data));
    let out = child.wait_with_output()?;
    // pdftotext may exit before it has read everything; the pages it printed still count.
    let _ = feed.join();
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn linked_file(api: &Canvas, course: &str, id: &str) -> Result<LinkedFile> {
    let (meta, _) = api.one(&format!("{}/api/v1/courses/{course}/files/{id}", api.base))?;
    let url = meta["url"].as_str().context("no download link")?;
    if meta["size"].as_u64().unwrap_or(0) > MAX_FILE_BYTES {
        bail!("too big");
    }
    let mut data = vec![];
    let reply = http().get(url).call().map_err(explain)?;
    std::io::Read::read_to_end(&mut std::io::Read::take(reply.into_reader(), MAX_FILE_BYTES), &mut data)?;
    let text = match meta["content-type"].as_str().unwrap_or_default() {
        "application/pdf" => pdf_text(data)?,
        kind if kind.starts_with("text/") => String::from_utf8_lossy(&data).into_owned(),
        kind => bail!("{kind} has no text"),
    };
    let name = filled(&meta, &["display_name", "filename"]).unwrap_or("file").to_string();
    Ok(LinkedFile { name, text: cut(&text, MAX_FILE_CHARS) })
}

pub fn describe(settings: &CanvasSettings, item_url: &str) -> Result<Description> {
    let Some(found) = re!(r"/courses/(\d+)/(assignments|discussion_topics|quizzes)/(\d+)").captures(item_url) else {
        return Ok(Description::default());
    };
    let api = Canvas::new(settings);
    let (data, _) = api.one(&format!("{}/api/v1/courses/{}/{}/{}", api.base, &found[1], &found[2], &found[3]))?;
    let html = data[if &found[2] == "discussion_topics" { "message" } else { "description" }].as_str().unwrap_or("");
    let link = re!(r#"(?is)<a\b([^>]*data-api-endpoint="[^"]*/api/v1/courses/(\d+)/files/(\d+)"[^>]*)>(.*?)</a>"#);
    let mut files: Vec<LinkedFile> = vec![];
    let mut seen = vec![];
    for link in link.captures_iter(html) {
        let (course, id) = (link[2].to_string(), link[3].to_string());
        if seen.contains(&id) || seen.len() >= 3 || is_solution(&format!("{} {}", &link[1], &link[4])) {
            continue;
        }
        // The address is rebuilt on the Canvas host: the link could name any host, and would be sent the token.
        if let Ok(file) = linked_file(&api, &course, &id) {
            if !file.text.trim().is_empty() && !is_solution(&file.name) {
                files.push(file);
            }
        }
        seen.push(id);
    }
    Ok(Description { text: html_to_text(html), files })
}
