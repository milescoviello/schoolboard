use std::collections::HashMap;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use chrono::{Datelike, Utc};
use serde_json::json;

use crate::auth;
use crate::board::{health, Board};
use crate::config::Config;
use crate::http::{self, Request, Response};
use crate::notify::{self, Telegram};
use crate::render::{self, login_page, Login, View};
use crate::store::Store;
use crate::sync;
use crate::timetable::monday_of;
use crate::util::{cut, esc, expand, iso, parse_day};

#[derive(Clone, Copy, PartialEq)]
enum Door {
    Trusted,
    Public,
}

type Fields = HashMap<String, String>;

fn field<'a>(fields: &'a Fields, name: &str) -> &'a str {
    fields.get(name).map_or("", |value| value.trim())
}

fn not_found() -> Response {
    Response::html(404, "<h1>404</h1>")
}

fn signed_in(request: &Request, door: Door) -> Result<bool> {
    if door == Door::Trusted {
        return Ok(true);
    }
    let config = Config::load()?;
    // Closed, not open: with no password set, this listener is the internet.
    if config.auth.password_hash.is_empty() {
        return Ok(false);
    }
    let token = request.header("cookie").and_then(auth::read_cookie);
    Ok(token.is_some_and(|token| auth::valid(token, &config.auth.session_secret)))
}

/// The trusted listener has no cookie for SameSite to protect, so a page open in a browser there could post to it.
fn same_origin(request: &Request) -> bool {
    if let Some(site) = request.header("sec-fetch-site") {
        return site == "same-origin" || site == "none";
    }
    let Some(origin) = request.header("origin") else { return true };
    let host = origin.split_once("://").map_or("", |(_, host)| host);
    [request.header("host"), request.header("x-forwarded-host")].contains(&Some(host))
}

fn login(request: &Request, fields: &Fields, door: Door) -> Result<Response> {
    let config = Config::load()?;
    // Behind cloudflared every connection is from localhost; Cloudflare sets this header itself.
    let forwarded = request.header("cf-connecting-ip").filter(|_| door == Door::Public);
    let key = auth::client_key(forwarded.unwrap_or(&request.peer));
    if config.auth.password_hash.is_empty() {
        let why = "No password is set yet: run `schoolboard set-password` on the board machine.";
        return Ok(Response::html(503, login_page(Login::Failed(why))));
    }
    if !auth::admit(&key) {
        return Ok(Response::html(429, login_page(Login::Throttled)));
    }
    let password = fields.get("password").map_or("", String::as_str);
    if !auth::verify_password(password, &config.auth.password_hash) {
        println!("login failed from {key}");
        return Ok(Response::html(401, login_page(Login::Failed("That password is not right."))));
    }
    auth::forgive(&key);
    let token = auth::issue(&auth::secret(&config)?)?;
    Ok(Response::redirect(302, "/").with("Set-Cookie", auth::cookie(&token)))
}

/// Back to the section the form was in. Only a known one, or this would be an open redirect.
fn back(fields: &Fields) -> Response {
    let section = field(fields, "back");
    let to = if render::SECTIONS.contains(&section) { format!("/#{section}") } else { "/".into() };
    Response::redirect(303, &to)
}

fn post(request: &mut Request, door: Door) -> Result<Response> {
    if !same_origin(request) {
        return Ok(Response::html(403, "<h1>Cross-site request refused</h1>"));
    }
    if request.path != "/login" && !signed_in(request, door)? {
        return Ok(Response::redirect(302, "/login"));
    }
    let Some(fields) = request.form()? else { return Ok(Response::html(413, "<h1>Request too large</h1>")) };
    match request.path.as_str() {
        "/login" => return login(request, &fields, door),
        "/add" => {
            let title = field(&fields, "title");
            let zone = Board::load()?.now.timezone();
            let due = parse_day(field(&fields, "due")).map(|day| iso(&render::end_of_day(day, zone).to_utc()));
            if !title.is_empty() {
                Store::open()?.add_personal(title, due.clone())?;
                if due.is_some() {
                    return Ok(Response::redirect(303, "/#due"));
                }
            }
        }
        "/delete" => {
            let id = field(&fields, "id");
            Store::open()?.0.execute("DELETE FROM items WHERE id = ? AND source = 'local'", [id])?;
        }
        "/done" => {
            let store = Store::open()?;
            if let Some(item) = store.item(field(&fields, "id"))? {
                sync::mark(&store, &Config::load()?, &item, field(&fields, "undo") != "1")?;
            }
        }
        _ => return Ok(not_found()),
    }
    Ok(back(&fields))
}

fn library(request: &Request) -> Result<Response> {
    let root = expand(&Config::load()?.scribe_pod);
    let name = request.path.trim_start_matches("/lectures/");
    let name = percent_decode(if name.is_empty() { "index.html" } else { name });
    let kind = match Path::new(&name).extension().and_then(|ext| ext.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("m4a") => "audio/mp4",
        Some("xml") => "application/rss+xml; charset=utf-8",
        Some("json") => "application/json",
        _ => return Ok(not_found()),
    };
    match (root.canonicalize(), root.join(name).canonicalize()) {
        (Ok(root), Ok(target)) if target.starts_with(&root) && target.is_file() => {
            http::file(&target, kind, request.header("range"))
        }
        _ => Ok(not_found()),
    }
}

fn percent_decode(text: &str) -> String {
    let mut out = vec![];
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        let mut ahead = bytes.clone();
        let hex = |b: Option<u8>| (b? as char).to_digit(16);
        match (byte, hex(ahead.next()), hex(ahead.next())) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                bytes = ahead;
            }
            _ => out.push(byte),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn page(request: &Request, door: Door) -> Result<Response> {
    let day = |name| parse_day(field(&request.query, name)).filter(|day| (2000..=2100).contains(&day.year()));
    let (focus, week) = (day("day"), day("week"));
    let view = View { week: week.or(focus).map(monday_of), day: focus };
    let meal = cut(field(&request.query, "meal"), 40);
    let meal = Some(meal.as_str()).filter(|meal| !meal.is_empty());
    Ok(Response::html(200, Board::load()?.page(&view, meal, door == Door::Public)?))
}

fn get(request: &Request, door: Door) -> Result<Response> {
    match request.path.as_str() {
        "/login" if signed_in(request, door)? => return Ok(Response::redirect(302, "/")),
        "/login" => return Ok(Response::html(200, login_page(Login::Ask))),
        "/logout" => return Ok(Response::redirect(302, "/login").with("Set-Cookie", auth::cleared_cookie())),
        "/healthz" => {
            let (status, detail) = cached_health();
            return Ok(Response::text(status, "text/plain; charset=utf-8", detail));
        }
        "/manifest.webmanifest" => {
            let manifest = json!({
                "name": "schoolboard", "short_name": "school", "start_url": "/", "display": "standalone",
                "background_color": "#F3F4F6", "theme_color": "#F3F4F6",
                "icons": [{"src": render::ICON, "sizes": "any", "type": "image/svg+xml"}],
            });
            return Ok(Response::text(200, "application/manifest+json", manifest.to_string()));
        }
        _ if !signed_in(request, door)? => return Ok(Response::redirect(302, "/login")),
        _ => {}
    }
    Ok(match request.path.as_str() {
        "/" | "/index.html" => page(request, door)?,
        "/next.json" => Response::json(&Board::load()?.next_meeting()),
        "/due.json" => Response::json(&Board::load()?.due()?),
        "/work.json" => {
            let course = request.query.get("course").map(String::as_str);
            let days = field(&request.query, "days").parse().unwrap_or(14);
            Response::json(&Board::load()?.work(course, i64::clamp(days, 1, 60))?)
        }
        "/lectures" => Response::redirect(303, "/lectures/"),
        "/sync" => Response::html(200, format!("<pre>{}</pre><p><a href='/'>back</a></p>", esc(&sync::run()?))),
        path if path.starts_with("/lectures/") => library(request)?,
        _ => not_found(),
    })
}

fn route(request: &mut Request, door: Door) -> Result<Response> {
    let changes = ["/sync", "/logout", "/work.json"].contains(&request.path.as_str());
    match request.method.as_str() {
        "GET" => get(request, door),
        "HEAD" if !changes => get(request, door),
        "POST" => post(request, door),
        _ => Ok(Response::html(405, "").with("Allow", "GET")),
    }
}

fn handle(stream: TcpStream, door: Door) {
    let Ok(mut request) = Request::read(stream) else { return };
    let outcome = catch_unwind(AssertUnwindSafe(|| route(&mut request, door)));
    let response = outcome.unwrap_or_else(|_| Err(anyhow::anyhow!("the page crashed"))).unwrap_or_else(|e| {
        eprintln!("{} {}: {e:#}", request.method, request.path);
        let detail = if door == Door::Trusted { esc(&format!("{e:#}")) } else { "It has been logged.".into() };
        Response::html(500, format!("<h1>Something broke</h1><p>{detail}</p>"))
    });
    let _ = request.answer(response);
}

fn listen(address: &str, port: u16, door: Door, label: &str) -> std::io::Result<()> {
    let listener = TcpListener::bind((address, port))?;
    println!("schoolboard listening on http://{address}:{port}  ({label})");
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || handle(stream, door));
        }
    });
    Ok(())
}

static HEALTH: Mutex<Option<(Instant, u16, String)>> = Mutex::new(None);

fn check_health() -> (u16, String) {
    let outcome = catch_unwind(health).unwrap_or_else(|_| Err(anyhow::anyhow!("the page crashed")));
    outcome.map_or_else(|e| (500, cut(&format!("render failed: {e:#}"), 300)), |detail| (200, detail))
}

fn cached_health() -> (u16, String) {
    let mut last = HEALTH.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, status, detail)) = last.as_ref().filter(|(at, ..)| at.elapsed() < Duration::from_secs(20)) {
        return (*status, detail.clone());
    }
    let (status, detail) = check_health();
    *last = Some((Instant::now(), status, detail.clone()));
    (status, detail)
}

fn health_alert() -> Result<()> {
    let (200, _) = check_health() else {
        let (_, detail) = check_health();
        let store = Store::open()?;
        let key = format!("health:{}", Utc::now().format("%Y-%m-%dT%H"));
        if !notify::was_sent(&store, &key)? {
            Telegram::load(&Config::load()?.notify).send(&format!("<b>schoolboard is broken</b>\n{}", esc(&detail)))?;
            notify::mark_sent(&store, &key, &detail)?;
        }
        return Ok(());
    };
    Ok(())
}

pub fn notify_once(force: bool) -> Result<String> {
    let board = Board::load()?;
    notify::tick(&Store::open()?, &board.schedule, &board.config, &board.now, force)
}

fn repeat(every: Duration, name: &'static str, job: fn() -> Result<()>) {
    thread::spawn(move || loop {
        match catch_unwind(job) {
            Ok(Err(e)) => eprintln!("{name}: {e:#}"),
            Err(_) => eprintln!("{name} crashed"),
            Ok(Ok(())) => {}
        }
        thread::sleep(every);
    });
}

fn tailnet_address() -> Result<Ipv4Addr> {
    let out = Command::new("tailscale").args(["ip", "-4"]).output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.lines().next().context("no tailnet address yet")?.trim().parse()?)
}

/// Tailscale is often not up yet at boot, and can name its address before the interface has it.
fn listen_on_tailnet(port: u16) {
    thread::spawn(move || {
        for tries in 0.. {
            let bound = tailnet_address().and_then(|ip| Ok(listen(&ip.to_string(), port, Door::Trusted, "tailnet")?));
            match bound {
                Ok(()) => return,
                Err(e) if tries % 30 == 0 => eprintln!("tailnet: {e:#}; retrying"),
                Err(_) => {}
            }
            thread::sleep(Duration::from_secs(if tries < 60 { 10 } else { 300 }));
        }
    });
}

pub fn serve(bind: Option<String>, port: Option<u16>) -> Result<()> {
    let config = Config::load()?;
    let port = port.unwrap_or(config.port);
    listen(bind.as_deref().unwrap_or(&config.bind), port, Door::Trusted, "local")?;
    if let Some(public) = config.public_port {
        listen("127.0.0.1", public, Door::Public, "public, login required")?;
    }
    if config.bind_tailnet {
        listen_on_tailnet(port);
    }
    repeat(Duration::from_secs(config.sync_minutes.max(1) * 60), "sync", || sync::run().map(drop));
    if config.notify.enabled {
        repeat(Duration::from_secs(60), "notify", || notify_once(false).map(drop));
        repeat(Duration::from_secs(60), "health", health_alert);
    }
    loop {
        thread::park();
    }
}
