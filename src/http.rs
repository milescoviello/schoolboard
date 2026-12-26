use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};

const MAX_BODY: usize = 16 * 1024;

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub peer: String,
    headers: HashMap<String, String>,
    stream: BufReader<TcpStream>,
}

pub enum Body {
    Text(String),
    File(std::io::Take<File>),
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Body,
}

pub fn pairs(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for (key, value) in url::form_urlencoded::parse(text.as_bytes()) {
        out.entry(key.into_owned()).or_insert(value.into_owned());
    }
    out
}

impl Request {
    pub fn read(stream: TcpStream) -> Result<Request> {
        // A client that connects and sends nothing would hold its thread forever.
        stream.set_read_timeout(Some(Duration::from_secs(30)))?;
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        let peer = stream.peer_addr()?.ip().to_string();
        let mut stream = BufReader::new(stream);
        let mut head = vec![];
        for line in (&mut stream).take(64 * 1024).lines() {
            match line? {
                line if line.is_empty() => break,
                line => head.push(line),
            }
        }
        let mut first = head.first().context("empty request")?.split(' ');
        let (Some(method), Some(target)) = (first.next(), first.next()) else { bail!("not HTTP") };
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let header = |line: &String| {
            let (name, value) = line.split_once(':')?;
            Some((name.to_lowercase(), value.trim().to_string()))
        };
        Ok(Request {
            method: method.into(),
            path: path.into(),
            query: pairs(query),
            peer,
            headers: head[1..].iter().filter_map(header).collect(),
            stream,
        })
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    pub fn form(&mut self) -> Result<Option<HashMap<String, String>>> {
        let length = self.header("content-length").unwrap_or("0").parse().unwrap_or(usize::MAX);
        if length > MAX_BODY {
            return Ok(None);
        }
        let mut body = vec![0; length];
        self.stream.read_exact(&mut body)?;
        Ok(Some(pairs(&String::from_utf8_lossy(&body))))
    }

    pub fn answer(self, response: Response) -> Result<()> {
        let mut stream = self.stream.into_inner();
        let mut head = format!("HTTP/1.0 {} {}\r\nServer: schoolboard\r\n", response.status, reason(response.status));
        for (name, value) in &response.headers {
            head += &format!("{name}: {value}\r\n");
        }
        let length = match &response.body {
            Body::Text(text) => text.len() as u64,
            Body::File(file) => file.limit(),
        };
        stream.write_all(format!("{head}Content-Length: {length}\r\n\r\n").as_bytes())?;
        match response.body {
            _ if self.method == "HEAD" => {}
            Body::Text(text) => stream.write_all(text.as_bytes())?,
            Body::File(mut file) => drop(std::io::copy(&mut file, &mut stream)?),
        }
        // Closing with part of the request unread resets the connection, and the client loses the answer.
        stream.shutdown(std::net::Shutdown::Write)?;
        stream.set_read_timeout(Some(Duration::from_secs(1)))?;
        std::io::copy(&mut stream.take(MAX_BODY as u64), &mut std::io::sink())?;
        Ok(())
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        206 => "Partial Content",
        302 => "Found",
        303 => "See Other",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        416 => "Range Not Satisfiable",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    }
}

impl Response {
    pub fn text(status: u16, kind: &str, body: impl Into<String>) -> Response {
        let headers = vec![("Content-Type", kind.to_string()), ("Cache-Control", "no-store".to_string())];
        Response { status, headers, body: Body::Text(body.into()) }
    }

    pub fn html(status: u16, body: impl Into<String>) -> Response {
        Response::text(status, "text/html; charset=utf-8", body)
    }

    pub fn json(value: &serde_json::Value) -> Response {
        Response::text(200, "application/json", value.to_string())
    }

    pub fn redirect(status: u16, to: &str) -> Response {
        Response::html(status, "").with("Location", to)
    }

    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Response {
        self.headers.push((name, value.into()));
        self
    }
}

/// Byte ranges because Safari needs them to play and seek audio.
pub fn file(path: &Path, kind: &str, range: Option<&str>) -> Result<Response> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let (mut start, mut end, mut status) = (0, size, 200);
    if let Some((from, to)) = range.and_then(|range| range.trim().strip_prefix("bytes=")?.split_once('-')) {
        match (from.parse::<u64>(), to.parse::<u64>()) {
            (Ok(from), to) => (start, end, status) = (from, to.map_or(size, |to| size.min(to + 1)), 206),
            (Err(_), Ok(last)) if from.is_empty() => (start, status) = (size.saturating_sub(last), 206),
            _ => {}
        }
        if status == 206 && start >= end {
            return Ok(Response::html(416, "").with("Content-Range", format!("bytes */{size}")));
        }
    }
    file.seek(SeekFrom::Start(start))?;
    // Private: these pages are behind the login, so no shared cache may hand them to someone who isn't.
    let cache = if kind.starts_with("audio/") { "private, max-age=3600" } else { "private, no-cache" };
    let mut headers =
        vec![("Content-Type", kind.to_string()), ("Accept-Ranges", "bytes".into()), ("Cache-Control", cache.into())];
    if status == 206 {
        headers.push(("Content-Range", format!("bytes {start}-{}/{size}", end - 1)));
    }
    Ok(Response { status, headers, body: Body::File(file.take(end - start)) })
}
