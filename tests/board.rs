use std::fs::File;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use flate2::write::GzEncoder;
use flate2::Compression;
use schoolboard::auth::hash_password;
use schoolboard::store::{Item, Store};
use schoolboard::util::iso;

const TRUSTED: u16 = 28888;
const PUBLIC: u16 = 28889;

fn folder() -> PathBuf {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("board");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(folder.join("pod")).unwrap();
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/schedule.example.json"), folder.join("schedule.json")).unwrap();
    std::fs::write(folder.join("pod/a.m4a"), "0123456789").unwrap();
    invented_desk(&folder.join("radar"));
    let config = serde_json::json!({
        "public_port": PUBLIC, "bind_tailnet": false, "notify": {"enabled": false},
        "scribe_pod": folder.join("pod"), "scribe_index": folder.join("none.json"),
        "desk": {"log_dir": folder.join("radar"), "since": 1789400000},
        "auth": {"password_hash": hash_password("correct horse").unwrap()},
    });
    std::fs::write(folder.join("config.json"), config.to_string()).unwrap();
    std::env::set_var("SCHOOLBOARD_DIR", &folder);
    folder
}

fn invented_desk(folder: &Path) {
    let change = |time: &str, zone: &str, present: &str| {
        let at = DateTime::parse_from_rfc3339(&format!("2026-09-{time}:00-07:00")).unwrap().timestamp();
        format!("{{\"t\": {at}, \"zone\": \"{zone}\", \"present\": {present}}}\n")
    };
    std::fs::create_dir_all(folder).unwrap();
    let monday = change("14T09:00", "room", "true") + &change("14T23:30", "desk", "true");
    let mut packed = GzEncoder::new(File::create(folder.join("rec-20260914.jsonl.gz")).unwrap(), Compression::fast());
    packed.write_all(monday.as_bytes()).unwrap();
    packed.finish().unwrap();
    let tuesday = [("15T00:45", "false"), ("15T13:00", "true"), ("15T13:20", "null")];
    let tuesday: String = tuesday.iter().map(|(time, present)| change(time, "desk", present)).collect();
    std::fs::write(folder.join("rec-20260915.jsonl"), tuesday + "{\"t\": 1, \"zone\": \"de").unwrap();
}

fn invented_work() {
    let item = |n: i64, hours: i64| Item {
        id: format!("canvas:assignment:{n}"),
        source: "canvas".into(),
        kind: if n == 2 { "quiz" } else { "assignment" }.into(),
        course: "CS 1000".into(),
        title: format!("Sample <{n}>"),
        due_utc: Some(iso(&(Utc::now() + TimeDelta::hours(hours)))),
        url: Some(if n == 1 { "java\tscript:alert(1)" } else { "https://example.edu/a" }.into()),
        ..Item::default()
    };
    Store::open().unwrap().upsert(&[item(0, -30), item(1, 2), item(2, 30), item(3, 24 * 20)]).unwrap();
}

fn ask(port: u16, method: &str, path: &str, extra: &str) -> String {
    let mut stream = (0..50)
        .find_map(|_| {
            TcpStream::connect(("127.0.0.1", port)).map_err(|_| std::thread::sleep(Duration::from_millis(50))).ok()
        })
        .expect("the server is up");
    write!(stream, "{method} {path} HTTP/1.1\r\nHost: board\r\n{extra}\r\n").unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).unwrap();
    out
}

fn form(port: u16, path: &str, body: &str, extra: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(stream, "POST {path} HTTP/1.1\r\nHost: board\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len())
        .unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).unwrap();
    out
}

#[test]
fn the_board_end_to_end() {
    let folder = folder();
    invented_work();

    let sweep = Command::new(env!("CARGO_BIN_EXE_schoolboard")).arg("selftest").output().unwrap();
    assert!(sweep.status.success(), "{}", String::from_utf8_lossy(&sweep.stderr));

    let page =
        Command::new(env!("CARGO_BIN_EXE_schoolboard")).args(["page", "--at", "2026-09-16T12:00"]).output().unwrap();
    let page = String::from_utf8(page.stdout).unwrap();
    for shown in ["this week 1h 35m", r#"<div class="v">30m</div>"#, r#"<div class="v">1h 05m</div>"#] {
        assert!(page.contains(shown), "no {shown}");
    }

    std::thread::spawn(|| schoolboard::server::serve(None, Some(TRUSTED)));
    let page = ask(TRUSTED, "GET", "/?day=2026-09-16", "");
    assert!(page.starts_with("HTTP/1.0 200"), "{page}");
    assert!(
        page.contains("Sample &lt;0&gt;") && page.contains("1 more piece of work further out")
            || page.contains("1 further out")
    );
    assert!(!page.contains("script:alert"));
    assert!(ask(TRUSTED, "HEAD", "/healthz", "").ends_with("\r\n\r\n"));
    assert!(ask(TRUSTED, "HEAD", "/sync", "").starts_with("HTTP/1.0 405"));

    let part = ask(TRUSTED, "GET", "/lectures/a.m4a", "Range: bytes=2-4\r\n");
    assert!(
        part.starts_with("HTTP/1.0 206")
            && part.contains("Content-Range: bytes 2-4/10")
            && part.ends_with("\r\n\r\n234")
    );
    assert!(ask(TRUSTED, "GET", "/lectures/a.m4a", "Range: bytes=-3\r\n").ends_with("\r\n\r\n789"));
    assert!(ask(TRUSTED, "GET", "/lectures/a.m4a", "Range: bytes=20-\r\n").starts_with("HTTP/1.0 416"));
    assert!(ask(TRUSTED, "GET", "/lectures/..%2Fconfig.json", "").starts_with("HTTP/1.0 404"));

    assert!(
        form(TRUSTED, "/add", "title=Read&back=mine", "Origin: https://evil.example\r\n").starts_with("HTTP/1.0 403")
    );
    assert!(form(TRUSTED, "/add", "title=Read+%26+rest&back=//evil", "").contains("Location: /\r\n"));
    let mine = Store::open().unwrap().personal().unwrap();
    assert_eq!(mine[0].title, "Read & rest");
    form(TRUSTED, "/done", &format!("id={}&back=mine", mine[0].id), "");
    assert!(Store::open().unwrap().item(&mine[0].id).unwrap().unwrap().done);
    form(TRUSTED, "/delete", "id=canvas:assignment:0", "");
    assert!(Store::open().unwrap().item("canvas:assignment:0").unwrap().is_some());

    for path in ["/", "/due.json", "/lectures/a.m4a", "/sync"] {
        assert!(ask(PUBLIC, "GET", path, "").contains("Location: /login\r\n"), "{path} is open to anyone");
    }
    assert!(form(PUBLIC, "/done", "id=canvas:assignment:1", "").contains("Location: /login\r\n"));
    assert!(form(PUBLIC, "/login", "password=wrong", "").starts_with("HTTP/1.0 401"));
    let login = form(PUBLIC, "/login", "password=correct+horse", "");
    let cookie = login.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap();
    assert!(ask(PUBLIC, "GET", "/", &format!("Cookie: other=a b; {cookie}\r\n")).contains("Sign out"));
    assert!(ask(PUBLIC, "GET", "/", &format!("Cookie: {cookie}0\r\n")).contains("Location: /login"));
    for _ in 0..6 {
        form(PUBLIC, "/login", "password=wrong", "CF-Connecting-IP: 2001:db8::1\r\n");
    }
    let other_address = "CF-Connecting-IP: 2001:db8::2\r\n";
    assert!(form(PUBLIC, "/login", "password=correct+horse", other_address).starts_with("HTTP/1.0 429"));
    assert!(std::fs::read_to_string(folder.join("config.json")).unwrap().contains("session_secret"));
}
