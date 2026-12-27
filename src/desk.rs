use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Days, NaiveDate, NaiveTime, Utc};
use flate2::read::GzDecoder;
use serde_json::Value;

use crate::config::Config;
use crate::timetable::monday_of;
use crate::util::{at_time, expand, Local};

type Change = (f64, bool);

#[derive(Default)]
struct Log {
    read: u64,
    changes: Vec<Change>,
}

/// Today's log grows to tens of MB, so each look parses only what was added since the last one.
static LOGS: Mutex<BTreeMap<PathBuf, Log>> = Mutex::new(BTreeMap::new());

fn change(line: &[u8]) -> Option<Change> {
    if !line.windows(6).any(|part| part == b"\"zone\"") {
        return None;
    }
    let row: Value = serde_json::from_slice(line).ok()?;
    (row["zone"] == "desk").then(|| Some((row["t"].as_f64()?, row["present"].as_bool().unwrap_or(false))))?
}

fn follow(path: &Path, log: &mut Log) -> std::io::Result<()> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    if size < log.read {
        *log = Log::default();
    }
    if size == log.read {
        return Ok(());
    }
    let packed = path.extension().is_some_and(|ext| ext == "gz");
    let mut input: Box<dyn BufRead> = if packed {
        (log.read, log.changes) = (size, vec![]);
        Box::new(BufReader::new(GzDecoder::new(file)))
    } else {
        file.seek(SeekFrom::Start(log.read))?;
        Box::new(BufReader::new(file.take(size - log.read)))
    };
    let mut line = vec![];
    while input.read_until(b'\n', &mut line)? > 0 {
        // A line still being written is left for the next look.
        if !line.ends_with(b"\n") {
            break;
        }
        log.read += if packed { 0 } else { line.len() as u64 };
        log.changes.extend(change(&line));
        line.clear();
    }
    Ok(())
}

fn changes(folder: &Path, since: f64) -> Vec<Change> {
    let first =
        DateTime::from_timestamp(since as i64 - 2 * 86400, 0).unwrap_or_default().format("rec-%Y%m%d").to_string();
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
    let named = |path: &PathBuf| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with("rec-") && name.contains(".jsonl") && *name >= *first
    };
    let mut logs = LOGS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut old = std::mem::take(&mut *logs);
    for path in files.filter(named) {
        let mut log = old.remove(&path).unwrap_or_default();
        if follow(&path, &mut log).is_ok() {
            logs.insert(path, log);
        }
    }
    let mut out: Vec<_> = logs.values().flat_map(|log| &log.changes).copied().filter(|(at, _)| *at >= since).collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

fn sessions(changes: &[Change], open_end: f64) -> Vec<(f64, f64)> {
    let (mut out, mut start) = (vec![], None);
    for (at, present) in changes {
        match (present, start) {
            (true, None) => start = Some(*at),
            (false, Some(from)) => {
                out.push((from, *at));
                start = None;
            }
            _ => {}
        }
    }
    out.extend(start.filter(|from| open_end > *from).map(|from| (from, open_end)));
    out
}

pub struct Summary {
    pub week: Vec<(NaiveDate, f64)>,
    pub today: f64,
    pub total: f64,
    pub sitting_for: Option<f64>,
}

pub fn summary(config: &Config, now: &Local) -> Option<Summary> {
    let settings = &config.desk;
    if settings.log_dir.is_empty() {
        return None;
    }
    let changes = changes(&expand(&settings.log_dir), settings.since);
    let last = changes.last()?;
    let live = std::fs::read(expand(&settings.live_file)).unwrap_or_default();
    let live: Value = serde_json::from_slice(&live).unwrap_or_default();
    let wrote = live["ts"].as_f64();
    let clock = Utc::now().timestamp_millis() as f64 / 1000.0;
    let fresh = wrote.is_some_and(|at| (-5.0..15.0).contains(&(clock - at)));
    let upto = now.timestamp() as f64;
    let open_end = upto.min(if fresh { clock } else { wrote.unwrap_or(last.0) });
    let sessions = sessions(&changes, open_end);
    let seconds = |day: NaiveDate| {
        let edge = |day| at_time(day, NaiveTime::MIN, now.timezone()).timestamp() as f64;
        let (from, to) = (edge(day), edge(day + Days::new(1)).min(upto));
        sessions.iter().map(|(start, end)| (end.min(to) - start.max(from)).max(0.0)).sum::<f64>()
    };
    let week: Vec<_> = monday_of(now.date_naive()).iter_days().take(7).map(|day| (day, seconds(day))).collect();
    let here = fresh && last.1 && live["zones"]["desk"]["present"] == true;
    Some(Summary {
        today: seconds(now.date_naive()),
        total: week.iter().map(|(_, seconds)| seconds).sum(),
        sitting_for: sessions.last().filter(|_| here).map(|(start, _)| open_end - start),
        week,
    })
}

pub fn hours(seconds: f64) -> String {
    match (seconds / 60.0).round_ties_even() as i64 {
        minutes @ 0..60 => format!("{minutes}m"),
        minutes => format!("{}h {:02}m", minutes / 60, minutes % 60),
    }
}
