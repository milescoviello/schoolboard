use std::io::{BufRead, Write};
use std::process::ExitCode;

use anyhow::{bail, ensure, Context, Result};
use chrono::Days;
use schoolboard::board::{health, Board};
use schoolboard::canvas::Canvas;
use schoolboard::config::{self, Config};
use schoolboard::notify::{self, Telegram};
use schoolboard::render::View;
use schoolboard::store::Store;
use schoolboard::timetable::{monday_of, Status};
use schoolboard::util::{at_time, clock, cut, parse_day, parse_stamp};
use schoolboard::{auth, coursesite, dining, server, sync};

const USAGE: &str = "schoolboard — one board for classes, assignments and announcements

  serve [--bind ADDRESS] [--port PORT]   run the web board
  sync                                   pull every source once
  today                                  print today's classes
  status                                 show configuration and sync state
  done TEXT [--all]                      mark work complete (writes to Canvas)
  undone TEXT [--all]                    reopen something marked complete
  notify [--test | --force]              run one notification pass
  sites                                  refresh public course sites
  meals                                  fetch and print the dining hall's menu
  connect [--token-file FILE]            add a Canvas access token
  set-password [--random]                set the password for the public URL
  page [--at TIME] [--week D] [--day D]  print the page as it is at TIME
  messages [--at TIME]                   print the notifications due at TIME, sending nothing
  selftest                               render the page across the term's days and hours";

struct Args(Vec<String>);

impl Args {
    fn flag(&self, name: &str) -> bool {
        self.0.iter().any(|arg| arg == name)
    }

    fn value(&self, name: &str) -> Option<&str> {
        let at = self.0.iter().position(|arg| arg == name)?;
        self.0.get(at + 1).map(String::as_str)
    }

    fn board(&self) -> Result<Board> {
        let mut board = Board::load()?;
        if let Some(at) = self.value("--at") {
            let (at, _) = parse_stamp(at).context("--at takes a time like 2026-09-09T13:30")?;
            board.now = at_time(at.date(), at.time(), board.now.timezone());
        }
        Ok(board)
    }
}

fn ask(prompt: &str) -> Result<String> {
    print!("{prompt}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim().into())
}

fn today() -> Result<()> {
    let Board { schedule, now, .. } = Board::load()?;
    println!("{}", now.format("%A %B %-d, %Y — %-I:%M %p %Z"));
    let meetings = schedule.meetings_on(now.date_naive(), now.timezone());
    if meetings.is_empty() {
        println!("  no classes today");
    }
    for m in &meetings {
        let mark = match m.status(&now) {
            Status::Current => ">>",
            Status::Past => "  ",
            Status::Upcoming => " ·",
        };
        println!("  {mark} {:>8} to {:<9} {:<10} {}", clock(&m.start), clock(&m.end), m.code(), m.course.room);
    }
    let (current, next) = schedule.current_and_next(&now);
    if let Some(m) = current {
        println!("\n  now: {} until {}", m.code(), clock(&m.end));
    }
    if let Some(m) = next {
        println!("  next: {} {} {} in {}", m.code(), m.start.format("%a"), clock(&m.start), m.course.room);
    }
    Ok(())
}

fn mark(args: &Args, done: bool) -> Result<()> {
    let text = args.0.iter().find(|arg| !arg.starts_with("--")).context("which one? give part of its title")?;
    let store = Store::open()?;
    let found = sync::find(&store, text, !done)?;
    ensure!(!found.is_empty(), "nothing matching {text:?} that is {}", if done { "still open" } else { "marked done" });
    if found.len() > 1 && !args.flag("--all") {
        for item in &found {
            println!("  {:<12} {}", item.course, cut(&item.title, 58));
        }
        bail!("{} matches: be more specific, or pass --all", found.len());
    }
    let config = Config::load()?;
    for item in &found {
        println!("  {}", sync::mark(&store, &config, item, done)?);
    }
    Ok(())
}

fn connect(args: &Args) -> Result<()> {
    let mut canvas = Config::load()?.canvas;
    ensure!(!canvas.base_url.is_empty(), "set canvas.base_url in config.json first");
    canvas.token = match args.value("--token-file") {
        Some(file) => std::fs::read_to_string(file).with_context(|| file.to_string())?.trim().into(),
        None => {
            println!("Create a token at {}: Account > Settings > New Access Token.", canvas.base_url);
            ask("Paste token: ")?
        }
    };
    ensure!(!canvas.token.is_empty(), "no token given; nothing changed");
    let who = Canvas::new(&canvas).profile()?;
    config::save("canvas", "token", &canvas.token)?;
    println!("Connected as {}. Token saved to config.json.", who["name"].as_str().unwrap_or("unknown"));
    println!("{}", sync::run()?);
    Ok(())
}

fn set_password(args: &Args) -> Result<()> {
    let password = if args.flag("--random") { auth::random_password()? } else { ask("New password: ")? };
    ensure!(password.chars().count() >= 8, "use at least 8 characters; nothing changed");
    if args.flag("--random") {
        println!("\nGenerated password:\n\n    {password}\n");
    }
    config::save("auth", "password_hash", &auth::hash_password(&password)?)?;
    // A cookie is good for 30 days whatever the password became, so a new secret signs every session out.
    config::save("auth", "session_secret", &auth::new_secret()?)?;
    println!("Saved, and every existing session is signed out.");
    Ok(())
}

fn status() -> Result<()> {
    let Board { config, now, .. } = Board::load()?;
    let store = Store::open()?;
    let meta = |key: &str| store.meta::<String>(key);
    println!("timezone     {}  (now {})", now.timezone(), now.format("%-I:%M %p %Z"));
    let connected = if config.canvas.ready() { "connected" } else { "NOT connected" };
    println!("canvas       {connected}  {}", config.canvas.base_url);
    println!("last sync    {}", meta("last_sync").unwrap_or_else(|| "never".into()));
    println!("             {}", meta("last_sync_note").unwrap_or_default());
    let mut counts = store.0.prepare("SELECT kind, COUNT(*) FROM items GROUP BY kind")?;
    let counts = counts.query_map([], |r| Ok(format!("{} {}", r.get::<_, i64>(1)?, r.get::<_, String>(0)?)))?;
    println!("items        {}", counts.collect::<Result<Vec<_>, _>>()?.join(", "));
    let settings = &config.notify;
    let state = if settings.enabled { "on" } else { "off" };
    println!(
        "notify       {state}  class -{}m, due {}h, digest {:?}, quiet {:?}-{:?}",
        settings.class_lead_minutes,
        notify::thresholds(settings),
        settings.digest_hour,
        settings.quiet_start,
        settings.quiet_end
    );
    if let Some(error) = meta("notify_error") {
        println!("notify error {error}");
    }
    let password = if config.auth.password_hash.is_empty() { "NOT SET (refuses everyone)" } else { "set" };
    println!(
        "serving on   {}:{} (trusted), {:?} (public, password {password})",
        config.bind, config.port, config.public_port
    );
    Ok(())
}

fn meals() -> Result<()> {
    let Board { config, now, .. } = Board::load()?;
    ensure!(!config.dining.location_id.is_empty(), "no dining hall configured (dining.location_id in config.json)");
    let (menus, note, _) = dining::refresh(&config.dining, now.date_naive())?;
    println!("{}: {note}", config.dining.name);
    let Some(pick) = dining::current(&menus, &now, &config.dining, None) else {
        println!("  nothing published from today on");
        return Ok(());
    };
    println!("\n{}", pick.day.format("%A %-d %B"));
    for meal in &pick.meals {
        println!("{} {}", if *meal == pick.meal { ">>" } else { "  " }, meal.name);
        let usual = dining::usual(&menus, pick.day, meal);
        for station in meal.stations.iter().filter(|s| !usual.contains(s.name.as_str())) {
            let dishes: Vec<_> = station.items.iter().map(|dish| dish.name.as_str()).collect();
            println!("     {:<16} {}", station.name, dishes.join(", "));
        }
    }
    Ok(())
}

/// The page changes with the clock, and a crash once hid in a branch that only runs during class hours.
fn selftest() -> Result<()> {
    let mut board = Board::load()?;
    let start = board.schedule.term_start.context("schedule.json has no term_start")?;
    let end = board.schedule.exam_end.or(board.schedule.term_end).context("schedule.json has no term_end")?;
    let wrong = regex::Regex::new(r#"Lec None|href="\s*javascript:|-\d+ days? (left|to go)"#)?;
    let days: Vec<_> = (start - Days::new(3)).iter_days().take_while(|day| *day <= end + Days::new(3)).collect();
    for (n, day) in days.iter().enumerate() {
        for hour in (0..24).skip(n % 6).step_by(6) {
            board.now = at_time(*day, chrono::NaiveTime::from_hms_opt(hour, 30, 0).unwrap(), board.now.timezone());
            let page =
                board.page(&View { week: None, day: None }, None, false).with_context(|| board.now.to_string())?;
            if let Some(wrong) = wrong.find(&page) {
                bail!("{}: the page says {:?}", board.now, wrong.as_str());
            }
            board.next_meeting();
            board.due()?;
        }
    }
    println!("all {} render states OK, live page {}", days.len() * 4, health()?);
    Ok(())
}

fn run(command: &str, args: &Args) -> Result<()> {
    match command {
        "serve" => {
            let port = args.value("--port").map(str::parse).transpose().context("--port takes a number")?;
            server::serve(args.value("--bind").map(String::from), port)?;
        }
        "sync" => println!("{}", sync::run()?),
        "today" => today()?,
        "status" => status()?,
        "done" => mark(args, true)?,
        "undone" => mark(args, false)?,
        "notify" if args.flag("--test") => {
            Telegram::load(&Config::load()?.notify).send("<b>schoolboard</b>\nNotifications are wired up.")?;
            println!("test message sent");
        }
        "notify" => println!("{}", server::notify_once(args.flag("--force"))?),
        "sites" => {
            println!("{}", coursesite::refresh(&Config::load()?.course_sites)?.0);
            for (course, entry) in coursesite::entries_for(Board::load()?.now.date_naive()) {
                println!("  today: {course} {} {}", entry.kind, entry.label);
            }
        }
        "meals" => meals()?,
        "connect" => connect(args)?,
        "set-password" => set_password(args)?,
        "page" => {
            let day = args.value("--day").and_then(parse_day);
            let week = args.value("--week").and_then(parse_day).or(day).map(monday_of);
            println!("{}", args.board()?.page(&View { week, day }, args.value("--meal"), false)?);
        }
        "messages" => {
            let board = args.board()?;
            print!("{}", notify::preview(&Store::open()?, &board.schedule, &board.config, &board.now)?);
        }
        "selftest" => selftest()?,
        _ => bail!("{USAGE}"),
    }
    Ok(())
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    match run(&command, &Args(args.collect())) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::FAILURE
        }
    }
}
