//! The tailnet and localhost are trusted; the tunnel has a listener of its own where a session is required. Which
//! socket accepted the connection decides that, never a header, because a header is only a claim.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Result;
use base64::prelude::{Engine, BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD};
use chrono::Utc;
use hmac::{Hmac, Mac};
use scrypt::Params;
use sha2::Sha256;

use crate::config::{self, Config};

const COOKIE: &str = "sb_session";
const DAYS: i64 = 30;
pub const WINDOW: Duration = Duration::from_secs(900);
const TRIES: usize = 6;

pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::getrandom(&mut bytes)?;
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn digest(password: &str, salt: &[u8]) -> Result<[u8; 32]> {
    let mut out = [0; 32];
    scrypt::scrypt(password.as_bytes(), salt, &Params::new(14, 8, 1, 32)?, &mut out)?;
    Ok(out)
}

pub fn hash_password(password: &str) -> Result<String> {
    let salt: [u8; 16] = random()?;
    let digest = digest(password, &salt)?;
    Ok(format!("scrypt${}${}", BASE64_STANDARD.encode(salt), BASE64_STANDARD.encode(digest)))
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (x, y)| diff | (x ^ y)) == 0
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    let check = || {
        let (salt, expected) = stored.strip_prefix("scrypt$")?.split_once('$')?;
        let digest = digest(password, &BASE64_STANDARD.decode(salt).ok()?).ok()?;
        Some(same(&digest, &BASE64_STANDARD.decode(expected).ok()?))
    };
    check().unwrap_or(false)
}

fn mac(payload: &str, secret: &str) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes a key of any length");
    mac.update(payload.as_bytes());
    mac
}

pub fn issue(secret: &str) -> Result<String> {
    let payload = format!("{}.{}", Utc::now().timestamp() + DAYS * 86400, hex(&random::<8>()?));
    let signature = hex(&mac(&payload, secret).finalize().into_bytes());
    Ok(format!("{payload}.{signature}"))
}

pub fn valid(token: &str, secret: &str) -> bool {
    let check = || {
        let (payload, signature) = token.rsplit_once('.')?;
        let expires: i64 = payload.split_once('.')?.0.parse().ok()?;
        let expected = hex(&mac(payload, secret).finalize().into_bytes());
        Some(same(expected.as_bytes(), signature.as_bytes()) && expires > Utc::now().timestamp())
    };
    !secret.is_empty() && check().unwrap_or(false)
}

pub fn cookie(token: &str) -> String {
    format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}; Secure", DAYS * 86400)
}

pub fn cleared_cookie() -> String {
    format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
}

pub fn read_cookie(header: &str) -> Option<&str> {
    header.split(';').filter_map(|part| part.trim().split_once('=')).find(|(name, _)| *name == COOKIE).map(|(_, v)| v)
}

/// IPv6 counts by /64: one host is handed the whole block and could start afresh at every address.
pub fn client_key(address: &str) -> String {
    match address.trim().parse() {
        Ok(IpAddr::V6(ip)) => ip.segments()[..4].iter().map(|part| format!("{part:x}:")).collect(),
        _ => address.trim().into(),
    }
}

static ATTEMPTS: Mutex<Option<HashMap<String, Vec<Instant>>>> = Mutex::new(None);

/// An attempt takes its slot before the password is checked: checked after, a burst all got through while scrypt ran.
pub fn admit(key: &str) -> bool {
    let mut attempts = ATTEMPTS.lock().unwrap();
    let tries = attempts.get_or_insert_with(HashMap::new).entry(key.into()).or_default();
    tries.retain(|at| at.elapsed() < WINDOW);
    let free = tries.len() < TRIES;
    if free {
        tries.push(Instant::now());
    }
    free
}

pub fn forgive(key: &str) {
    if let Some(attempts) = ATTEMPTS.lock().unwrap().as_mut() {
        attempts.remove(key);
    }
}

pub fn random_password() -> Result<String> {
    const LETTERS: &[u8; 31] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut out = String::new();
    while out.len() < 19 {
        // 248 is the last multiple of 31 in a byte; taking the rest too would favour the first letters.
        for byte in random::<32>()?.into_iter().filter(|b| *b < 248) {
            if out.len() < 19 {
                if out.len() % 5 == 4 {
                    out.push('-');
                }
                out.push(LETTERS[usize::from(byte) % 31] as char);
            }
        }
    }
    Ok(out)
}

pub fn new_secret() -> Result<String> {
    Ok(BASE64_URL_SAFE_NO_PAD.encode(random::<32>()?))
}

pub fn secret(config: &Config) -> Result<String> {
    if !config.auth.session_secret.is_empty() {
        return Ok(config.auth.session_secret.clone());
    }
    let secret = new_secret()?;
    config::save("auth", "session_secret", &secret)?;
    Ok(secret)
}
