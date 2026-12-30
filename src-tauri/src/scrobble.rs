// Scrobbling to Last.fm, ListenBrainz and Resonance, ported from
// desktop/src/scrobble.ts + scrobbleCore.ts (which mirror the phone's
// data/scrobbling/*). Credentials stay in the Rust backend (DPAPI via
// save_session/load_session) and never go back to the page. Listens are
// queued on disk first and flushed with backoff, so a dropped connection
// or a quit doesn't lose plays.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use tauri::{AppHandle, Emitter};

use crate::{load_session, save_session};

const LASTFM_ENDPOINT: &str = "https://ws.audioscrobbler.com/2.0/";
const LISTENBRAINZ_API: &str = "https://api.listenbrainz.org/1";
const MIN_LISTEN_TIMESTAMP: i64 = 1_033_430_400;
const RATE_LIMIT_RETRY_MS: i64 = 15 * 60 * 1000;
const BASE_BACKOFF_MS: i64 = 30_000;
const MAX_BACKOFF_MS: i64 = 6 * 60 * 60 * 1000;
const TRANSPORT_FAILURE: i32 = -1;
const SIGN_IN_POLL_MS: u64 = 2_500;
const SIGN_IN_TIMEOUT_MS: i64 = 10 * 60 * 1000;
const MAX_QUEUE_AGE_MS: i64 = 14 * 24 * 60 * 60 * 1000;
const MAX_QUEUE: usize = 2_000;
const MAX_TEXT: usize = 1_024;
const DEFAULT_RESONANCE_THRESHOLD: i64 = 45;
const SERVICES: [&str; 3] = ["lastfm", "listenbrainz", "resonance"];
const LASTFM_API_URL: &str = "https://www.last.fm/api/auth/";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn lastfm_key() -> String {
    std::env::var("BITCHORD_LASTFM_API_KEY").unwrap_or_default().trim().to_string()
}

fn lastfm_secret() -> String {
    std::env::var("BITCHORD_LASTFM_SECRET").unwrap_or_default().trim().to_string()
}

fn user_agent() -> String {
    format!("RustChord/1.12.0 (https://github.com/baconroblox9999-alt/RustChord)")
}

// ---- pure helpers (scrobbleCore.ts) ----------------------------------------

fn clamp_listened_at(sec: i64) -> i64 {
    if sec >= MIN_LISTEN_TIMESTAMP {
        sec
    } else {
        now_ms() / 1000
    }
}

fn primary_artist(artist: &str) -> String {
    // first credited artist, split on ", " or " & " (fullwidth ＆ too)
    let s = artist.replace('\u{FF06}', "&");
    for sep in [", ", " & "] {
        if let Some(pos) = s.find(sep) {
            let first = s[..pos].trim();
            if !first.is_empty() {
                return first.to_string();
            }
        }
    }
    artist.to_string()
}

fn fingerprint(text: &str) -> String {
    use sha1::Digest;
    let mut chars = String::new();
    // SHA-256 is not in the dep set; SHA-1 of the credential is only a
    // short account fingerprint (16 hex chars), which is all it's used for.
    let _ = &chars;
    let mut h = sha1::Sha1::new();
    h.update(text.as_bytes());
    let out = h.finalize();
    let hex: String = out.iter().map(|b| format!("{b:02x}")).collect();
    hex[..16].to_string()
}

fn next_attempt_at(attempts: i64, now: i64, retry_after_ms: Option<i64>) -> i64 {
    let exp = attempts.saturating_sub(1).max(0) as u32;
    let backoff = BASE_BACKOFF_MS.saturating_mul(2i64.saturating_pow(exp.min(20))).min(MAX_BACKOFF_MS);
    now + backoff.max(retry_after_ms.unwrap_or(0))
}

fn scrobble_key(item: &Value) -> String {
    format!(
        "{}\u{0}{}\u{0}{}\u{0}{}\u{0}{}",
        item.get("service").and_then(|v| v.as_str()).unwrap_or(""),
        item.get("account").and_then(|v| v.as_str()).unwrap_or(""),
        item.get("artist").and_then(|v| v.as_str()).unwrap_or(""),
        item.get("track").and_then(|v| v.as_str()).unwrap_or(""),
        item.get("startedAt").and_then(|v| v.as_i64()).unwrap_or(0),
    )
}

#[derive(Clone, Debug)]
enum Delivery {
    Sent,
    Transient { reason: String, retry_after_ms: Option<i64> },
    Permanent { reason: String },
}

fn classify_lastfm(code: Option<i64>, reason: &str) -> Delivery {
    let Some(code) = code else {
        return Delivery::Transient { reason: reason.to_string(), retry_after_ms: None };
    };
    if code == 29 || code == 429 {
        return Delivery::Transient { reason: "rate limited".into(), retry_after_ms: Some(RATE_LIMIT_RETRY_MS) };
    }
    if code == 408 || (500..=599).contains(&code) || code == 8 || code == 11 || code == 16 {
        return Delivery::Transient { reason: reason.to_string(), retry_after_ms: None };
    }
    Delivery::Permanent { reason: reason.to_string() }
}

fn classify_listenbrainz(status: i32) -> Delivery {
    if (200..=299).contains(&status) {
        return Delivery::Sent;
    }
    if status == TRANSPORT_FAILURE {
        return Delivery::Transient { reason: "no response".into(), retry_after_ms: None };
    }
    if status == 429 {
        return Delivery::Transient { reason: "rate limited".into(), retry_after_ms: Some(RATE_LIMIT_RETRY_MS) };
    }
    if status == 401 || status == 403 {
        return Delivery::Permanent { reason: "token rejected".into() };
    }
    if status == 408 || (500..=599).contains(&status) {
        return Delivery::Transient { reason: format!("HTTP {status}"), retry_after_ms: None };
    }
    if (400..=499).contains(&status) {
        return Delivery::Permanent { reason: format!("HTTP {status}") };
    }
    Delivery::Transient { reason: format!("HTTP {status}"), retry_after_ms: None }
}

fn classify_resonance(status: i32) -> Delivery {
    if (200..=299).contains(&status) {
        return Delivery::Sent;
    }
    if status == TRANSPORT_FAILURE {
        return Delivery::Transient { reason: "no response".into(), retry_after_ms: None };
    }
    if status == 429 {
        return Delivery::Transient { reason: "rate limited".into(), retry_after_ms: Some(RATE_LIMIT_RETRY_MS) };
    }
    if status == 401 || status == 403 || status == 404 {
        return Delivery::Permanent { reason: "credential rejected".into() };
    }
    if status == 408 || (500..=599).contains(&status) {
        return Delivery::Transient { reason: format!("HTTP {status}"), retry_after_ms: None };
    }
    if (400..=499).contains(&status) {
        return Delivery::Permanent { reason: format!("HTTP {status}") };
    }
    Delivery::Transient { reason: format!("HTTP {status}"), retry_after_ms: None }
}

fn normalize_resonance_server(raw: &str) -> String {
    let mut candidate = raw.trim().trim_end_matches('/').to_string();
    if candidate.is_empty() {
        return String::new();
    }
    if !candidate.contains("://") {
        candidate = format!("https://{candidate}");
    }
    let Some(at) = candidate.find("://") else { return String::new() };
    let scheme = candidate[..at].to_lowercase();
    if scheme != "http" && scheme != "https" {
        return String::new();
    }
    let rest = &candidate[at + 3..];
    if rest.is_empty() || rest.chars().any(|c| c.is_whitespace() || c == '/') {
        return String::new();
    }
    format!("{scheme}://{rest}")[..500.min(candidate.len())].to_string()
}

fn resonance_url(server: &str, username: &str, path: &str) -> String {
    // encodeURIComponent equivalent for the username segment
    let mut enc = String::new();
    for b in username.trim().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => enc.push(b as char),
            _ => enc.push_str(&format!("%{b:02X}")),
        }
    }
    format!("{}/api/v1/users/{enc}/{path}", normalize_resonance_server(server))
}

fn lastfm_signature(params: &[(String, String)], secret: &str) -> String {
    let mut keys: Vec<&(String, String)> = params
        .iter()
        .filter(|(k, _)| k != "format" && k != "callback")
        .collect();
    keys.sort_by(|a, b| a.0.cmp(&b.0));
    let mut text = String::new();
    for (k, v) in keys {
        text.push_str(k);
        text.push_str(v);
    }
    text.push_str(secret);
    format!("{:x}", md5::compute(text.as_bytes()))
}

fn listenbrainz_body(listen_type: &str, artist: &str, track: &str, album: Option<&str>, duration_sec: i64, timing: (i64, Option<i64>, Option<i64>, Option<i64>)) -> String {
    let (listened_at, start_ms, end_ms, position_ms) = timing;
    let mut additional = Map::new();
    if duration_sec > 0 {
        let ms = if listen_type == "single" {
            duration_sec * 1000
        } else {
            duration_sec * 1000
        };
        additional.insert("duration_ms".into(), json!(ms));
    }
    if listen_type == "single" {
        additional.insert("start_ms".into(), json!(start_ms.unwrap_or(listened_at * 1000)));
        additional.insert("end_ms".into(), json!(end_ms.or(start_ms).unwrap_or(listened_at * 1000)));
    } else {
        additional.insert("position_ms".into(), json!(position_ms.unwrap_or(0).max(0)));
    }
    additional.insert("submission_client".into(), json!("RustChord"));
    let mut metadata = Map::new();
    metadata.insert("artist_name".into(), json!(artist));
    metadata.insert("track_name".into(), json!(track));
    if let Some(album) = album {
        metadata.insert("release_name".into(), json!(album));
    }
    metadata.insert("additional_info".into(), Value::Object(additional));
    let mut listen = Map::new();
    listen.insert("track_metadata".into(), Value::Object(metadata));
    if listen_type == "single" {
        listen.insert("listened_at".into(), json!(clamp_listened_at(listened_at)));
    }
    json!({ "listen_type": listen_type, "payload": [Value::Object(listen)] }).to_string()
}

fn resonance_listen_body(item: &Value) -> String {
    let artist = item.get("artist").and_then(|v| v.as_str()).unwrap_or("");
    let track = item.get("track").and_then(|v| v.as_str()).unwrap_or("");
    let album = item.get("album").and_then(|v| v.as_str());
    let duration_sec = item.get("durationSec").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let started_at = item.get("startedAt").and_then(|v| v.as_i64()).unwrap_or(0);
    let mut body = Map::new();
    body.insert("artist".into(), json!(artist));
    body.insert("track".into(), json!(track));
    if let Some(album) = album {
        body.insert("album".into(), json!(album));
    }
    if duration_sec > 0.0 {
        body.insert("duration_ms".into(), json!((duration_sec * 1000.0).round() as i64));
    }
    let ts = clamp_listened_at(started_at);
    let iso = format_iso8601(ts);
    body.insert("listened_at".into(), json!(iso));
    Value::Object(body).to_string()
}

fn format_iso8601(secs: i64) -> String {
    // days since epoch -> civil date (Howard Hinnant's algorithm)
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (hh, mm, ss) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

// ---- store (scrobbling-store.dat, DPAPI) ------------------------------------

fn defaults() -> Value {
    json!({
        "lastfm": { "username": null, "session": null, "scrobble": true, "nowPlaying": true, "primaryArtistOnly": false },
        "listenbrainz": { "username": null, "token": null, "enabled": true, "primaryArtistOnly": false },
        "resonance": { "server": "", "username": "", "apiKey": null, "enabled": true, "nowPlaying": true, "primaryArtistOnly": false, "thresholdPercent": DEFAULT_RESONANCE_THRESHOLD },
        "rules": { "minDurationSec": 30, "delayPercent": 0.5, "delaySeconds": 180 },
        "outbox": [],
    })
}

fn store_slot() -> &'static Mutex<Option<Value>> {
    static SLOT: OnceLock<Mutex<Option<Value>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn read_store(app: &AppHandle) -> Value {
    let guard = store_slot().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = guard.as_ref() {
        return s.clone();
    }
    drop(guard);
    let mut store = defaults();
    if let Some(raw) = load_session(app, "scrobbling-store.dat") {
        if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
            for key in ["lastfm", "listenbrainz", "resonance", "rules"] {
                if let (Some(dst), Some(src)) = (store.get_mut(key).and_then(|v| v.as_object_mut()), parsed.get(key).and_then(|v| v.as_object())) {
                    for (k, v) in src {
                        dst.insert(k.clone(), v.clone());
                    }
                }
            }
            if let Some(outbox) = parsed.get("outbox").and_then(|v| v.as_array()) {
                store["outbox"] = Value::Array(outbox.clone());
            }
        }
    }
    *store_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(store.clone());
    store
}

fn write_store(app: &AppHandle, store: &Value) {
    *store_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(store.clone());
    save_session(app, "scrobbling-store.dat", &store.to_string());
}

fn update_store(app: &AppHandle, f: impl FnOnce(&mut Map<String, Value>)) -> Value {
    let mut store = read_store(app);
    if let Some(obj) = store.as_object_mut() {
        f(obj);
    }
    write_store(app, &store);
    store
}

// ---- accounts -----------------------------------------------------------------

fn lastfm_session(app: &AppHandle) -> Option<String> {
    read_store(app)
        .get("lastfm")
        .and_then(|v| v.get("session"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn listenbrainz_token(app: &AppHandle) -> Option<String> {
    read_store(app)
        .get("listenbrainz")
        .and_then(|v| v.get("token"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn resonance_credentials(app: &AppHandle) -> Option<(String, String, String)> {
    let store = read_store(app);
    let r = store.get("resonance")?;
    let server = normalize_resonance_server(r.get("server").and_then(|v| v.as_str()).unwrap_or(""));
    let username = r.get("username").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let key = r.get("apiKey").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if server.is_empty() || username.is_empty() || key.is_empty() {
        None
    } else {
        Some((server, username, key))
    }
}

fn account_of(app: &AppHandle, service: &str) -> String {
    let store = read_store(app);
    match service {
        "lastfm" => match lastfm_session(app) {
            Some(session) => {
                let name = store
                    .get("lastfm")
                    .and_then(|v| v.get("username"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| fingerprint(&session));
                format!("lastfm:{name}")
            }
            None => String::new(),
        },
        "listenbrainz" => match listenbrainz_token(app) {
            Some(token) => format!("listenbrainz:{}", fingerprint(&token)),
            None => String::new(),
        },
        _ => match resonance_credentials(app) {
            Some((server, username, key)) => format!(
                "resonance:{}",
                fingerprint(&format!("{server}\u{0}{username}\u{0}{key}"))
            ),
            None => String::new(),
        },
    }
}

fn scrobbling_on(app: &AppHandle, service: &str) -> bool {
    let store = read_store(app);
    let on = match service {
        "lastfm" => store.get("lastfm").and_then(|v| v.get("scrobble")).and_then(|v| v.as_bool()).unwrap_or(true),
        "listenbrainz" => store.get("listenbrainz").and_then(|v| v.get("enabled")).and_then(|v| v.as_bool()).unwrap_or(true),
        _ => store.get("resonance").and_then(|v| v.get("enabled")).and_then(|v| v.as_bool()).unwrap_or(true),
    };
    on && !account_of(app, service).is_empty()
}

fn artist_for(app: &AppHandle, service: &str, artist: &str) -> String {
    let store = read_store(app);
    let primary_only = match service {
        "lastfm" => store.get("lastfm").and_then(|v| v.get("primaryArtistOnly")).and_then(|v| v.as_bool()).unwrap_or(false),
        "listenbrainz" => store.get("listenbrainz").and_then(|v| v.get("primaryArtistOnly")).and_then(|v| v.as_bool()).unwrap_or(false),
        _ => store.get("resonance").and_then(|v| v.get("primaryArtistOnly")).and_then(|v| v.as_bool()).unwrap_or(false),
    };
    if primary_only {
        primary_artist(artist)
    } else {
        artist.to_string()
    }
}

// ---- snapshot ------------------------------------------------------------------

fn signin_slot() -> &'static Mutex<Option<(u64, bool)>> {
    static SLOT: OnceLock<Mutex<Option<(u64, bool)>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn signin_error_slot() -> &'static Mutex<Option<String>> {
    static SLOT: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

pub fn snapshot(app: &AppHandle) -> Value {
    let store = read_store(app);
    let signing_in = signin_slot().lock().unwrap_or_else(|e| e.into_inner()).is_some();
    let error = signin_error_slot().lock().unwrap_or_else(|e| e.into_inner()).clone();
    json!({
        "lastfm": {
            "available": !lastfm_key().is_empty() && !lastfm_secret().is_empty(),
            "username": store.pointer("/lastfm/username").cloned().unwrap_or(Value::Null),
            "connected": lastfm_session(app).is_some(),
            "scrobble": store.pointer("/lastfm/scrobble").and_then(|v| v.as_bool()).unwrap_or(true),
            "nowPlaying": store.pointer("/lastfm/nowPlaying").and_then(|v| v.as_bool()).unwrap_or(true),
            "primaryArtistOnly": store.pointer("/lastfm/primaryArtistOnly").and_then(|v| v.as_bool()).unwrap_or(false),
            "signingIn": signing_in,
            "error": error,
        },
        "listenbrainz": {
            "connected": listenbrainz_token(app).is_some(),
            "username": store.pointer("/listenbrainz/username").cloned().unwrap_or(Value::Null),
            "enabled": store.pointer("/listenbrainz/enabled").and_then(|v| v.as_bool()).unwrap_or(true),
            "primaryArtistOnly": store.pointer("/listenbrainz/primaryArtistOnly").and_then(|v| v.as_bool()).unwrap_or(false),
        },
        "resonance": {
            "connected": resonance_credentials(app).is_some(),
            "server": store.pointer("/resonance/server").and_then(|v| v.as_str()).unwrap_or(""),
            "username": store.pointer("/resonance/username").and_then(|v| v.as_str()).unwrap_or(""),
            "enabled": store.pointer("/resonance/enabled").and_then(|v| v.as_bool()).unwrap_or(true),
            "nowPlaying": store.pointer("/resonance/nowPlaying").and_then(|v| v.as_bool()).unwrap_or(true),
            "primaryArtistOnly": store.pointer("/resonance/primaryArtistOnly").and_then(|v| v.as_bool()).unwrap_or(false),
            "thresholdPercent": store.pointer("/resonance/thresholdPercent").and_then(|v| v.as_i64()).unwrap_or(DEFAULT_RESONANCE_THRESHOLD),
        },
        "rules": store.get("rules").cloned().unwrap_or(json!({})),
        "pending": store.get("outbox").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
    })
}

fn emit_changed(app: &AppHandle) {
    let _ = app.emit("scrobble-event", snapshot(app));
}

// ---- HTTP -----------------------------------------------------------------------

async fn http_request(app: &AppHandle, url: &str, method: &str, headers: &[(&str, String)], body: Option<String>) -> (i32, String) {
    let client = crate::http_client(app);
    let mut req = match method {
        "POST" => client.post(url),
        _ => client.get(url),
    }
    .header("User-Agent", user_agent());
    for (k, v) in headers {
        req = req.header(*k, v.clone());
    }
    if let Some(b) = body {
        req = req.body(b);
    }
    match req.send().await {
        Ok(resp) => {
            let status = resp.status().as_u16() as i32;
            let text = resp.text().await.unwrap_or_default();
            (status, text)
        }
        Err(_) => (TRANSPORT_FAILURE, String::new()),
    }
}

struct LastfmError {
    code: Option<i64>,
    message: String,
}

async fn lastfm_call(app: &AppHandle, method: &str, extra: &[(String, String)], session_key: Option<&str>) -> Result<Value, LastfmError> {
    let api_key = lastfm_key();
    let secret = lastfm_secret();
    if api_key.is_empty() || secret.is_empty() {
        return Err(LastfmError { code: Some(10), message: "Last.fm isn't set up in this build".into() });
    }
    let mut params: Vec<(String, String)> = vec![
        ("method".into(), method.to_string()),
        ("api_key".into(), api_key.clone()),
    ];
    params.extend(extra.iter().cloned());
    if let Some(sk) = session_key {
        params.push(("sk".into(), sk.to_string()));
    }
    let sig = lastfm_signature(&params, &secret);
    params.push(("api_sig".into(), sig));
    params.push(("format".into(), "json".into()));
    let body = params
        .iter()
        .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let (status, text) = http_request(
        app,
        LASTFM_ENDPOINT,
        "POST",
        &[("Content-Type", "application/x-www-form-urlencoded".into())],
        Some(body),
    )
    .await;
    if status == TRANSPORT_FAILURE {
        return Err(LastfmError { code: None, message: "no response".into() });
    }
    let json: Option<Value> = serde_json::from_str(&text).ok();
    if let Some(j) = &json {
        if let Some(code) = j.get("error").and_then(|v| v.as_i64()) {
            let msg = j.get("message").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or_else(|| format!("Last.fm error {code}"));
            return Err(LastfmError { code: Some(code), message: msg });
        }
    }
    if !(200..=299).contains(&status) || json.is_none() {
        return Err(LastfmError { code: Some(status as i64), message: format!("HTTP {status}") });
    }
    Ok(json.unwrap())
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn lastfm_still_waiting(code: Option<i64>) -> bool {
    match code {
        None => true,
        Some(14) | Some(8) | Some(11) | Some(16) => true,
        Some(c) => (500..=599).contains(&c),
    }
}

// ---- sign-in (Last.fm web approval) -------------------------------------------

fn open_external_url(url: &str) {
    let _ = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
}

static SIGNIN_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub async fn connect_lastfm(app: AppHandle) {
    {
        let mut slot = signin_slot().lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return;
        }
        let seq = SIGNIN_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *slot = Some((seq, false));
    }
    *signin_error_slot().lock().unwrap_or_else(|e| e.into_inner()) = None;
    emit_changed(&app);
    let run = async {
        let token_json = lastfm_call(&app, "auth.getToken", &[], None).await?;
        let token = token_json
            .get("token")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| LastfmError { code: None, message: "Last.fm didn't issue a sign-in token".into() })?;
        let cancelled = || {
            signin_slot()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .map(|(_, c)| c)
                .unwrap_or(true)
        };
        if cancelled() {
            return Ok::<(), LastfmError>(());
        }
        open_external_url(&format!(
            "{LASTFM_API_URL}?api_key={}&token={}",
            url_encode(&lastfm_key()),
            url_encode(&token)
        ));
        let deadline = now_ms() + SIGN_IN_TIMEOUT_MS;
        loop {
            tokio::time::sleep(Duration::from_millis(SIGN_IN_POLL_MS)).await;
            if cancelled() {
                return Ok(());
            }
            match lastfm_call(&app, "auth.getSession", &[("token".into(), token.clone())], None).await {
                Ok(answer) => {
                    let key = answer.pointer("/session/key").and_then(|v| v.as_str()).map(|s| s.to_string());
                    let name = answer.pointer("/session/name").and_then(|v| v.as_str()).map(|s| s.to_string());
                    let Some(key) = key else {
                        return Err(LastfmError { code: None, message: "Last.fm sent no session".into() });
                    };
                    update_store(&app, |store| {
                        if let Some(lf) = store.get_mut("lastfm").and_then(|v| v.as_object_mut()) {
                            lf.insert("session".into(), Value::String(key));
                            lf.insert("username".into(), name.map(Value::String).unwrap_or(Value::Null));
                            lf.insert("scrobble".into(), Value::Bool(true));
                        }
                    });
                    return Ok(());
                }
                Err(e) => {
                    if !lastfm_still_waiting(e.code) {
                        return Err(e);
                    }
                    if now_ms() > deadline {
                        return Err(LastfmError { code: Some(15), message: "Sign-in timed out. Try again.".into() });
                    }
                }
            }
        }
    };
    let result = run.await;
    {
        let mut slot = signin_slot().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, cancelled)) = *slot {
            if !cancelled {
                if let Err(e) = result {
                    *signin_error_slot().lock().unwrap_or_else(|x| x.into_inner()) = Some(e.message);
                }
            }
            *slot = None;
        }
    }
    emit_changed(&app);
}

pub fn cancel_lastfm(app: &AppHandle) -> Value {
    {
        let mut slot = signin_slot().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((seq, _)) = *slot {
            *slot = Some((seq, true));
        }
    }
    *signin_error_slot().lock().unwrap_or_else(|e| e.into_inner()) = None;
    emit_changed(app);
    snapshot(app)
}

// ---- connect flows --------------------------------------------------------------

pub async fn connect_listenbrainz(app: &AppHandle, raw_token: &str) -> Value {
    let token = raw_token.trim();
    if token.is_empty() || token.chars().count() > 200 {
        return json!({ "ok": false, "error": "Paste your user token from listenbrainz.org/settings." });
    }
    let (status, text) = http_request(
        app,
        &format!("{LISTENBRAINZ_API}/validate-token"),
        "GET",
        &[("Authorization", format!("Token {token}"))],
        None,
    )
    .await;
    if status == TRANSPORT_FAILURE {
        return json!({ "ok": false, "error": "Couldn't reach ListenBrainz. Check your connection." });
    }
    let answer: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if answer.get("valid").and_then(|v| v.as_bool()) != Some(true) {
        return json!({ "ok": false, "error": "ListenBrainz didn't accept that token." });
    }
    let username = answer.get("user_name").and_then(|v| v.as_str()).map(|s| s.to_string());
    update_store(app, |store| {
        if let Some(lb) = store.get_mut("listenbrainz").and_then(|v| v.as_object_mut()) {
            lb.insert("token".into(), Value::String(token.to_string()));
            lb.insert("username".into(), username.map(Value::String).unwrap_or(Value::Null));
            lb.insert("enabled".into(), Value::Bool(true));
        }
    });
    emit_changed(app);
    json!({ "ok": true })
}

pub async fn connect_resonance(app: &AppHandle, details: &Value) -> Value {
    let server = normalize_resonance_server(details.get("server").and_then(|v| v.as_str()).unwrap_or(""));
    let username = details.get("username").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let api_key = details.get("apiKey").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if server.is_empty() {
        return json!({ "ok": false, "error": "Enter your server's address, like https://resonance.example.com." });
    }
    if username.is_empty() || api_key.is_empty() {
        return json!({ "ok": false, "error": "Enter your username and API key." });
    }
    let (status, _) = http_request(
        app,
        &resonance_url(&server, &username, "profile"),
        "GET",
        &[("Authorization", format!("Bearer {api_key}"))],
        None,
    )
    .await;
    if status == TRANSPORT_FAILURE {
        return json!({ "ok": false, "error": "Couldn't reach that server." });
    }
    if !(200..=299).contains(&status) {
        return json!({ "ok": false, "error": format!("The server didn't accept those details (HTTP {status}).") });
    }
    update_store(app, |store| {
        if let Some(r) = store.get_mut("resonance").and_then(|v| v.as_object_mut()) {
            r.insert("server".into(), Value::String(server));
            r.insert("username".into(), Value::String(username));
            r.insert("apiKey".into(), Value::String(api_key));
            r.insert("enabled".into(), Value::Bool(true));
        }
    });
    emit_changed(app);
    json!({ "ok": true })
}

pub fn disconnect(app: &AppHandle, service: &str) -> Value {
    if !SERVICES.contains(&service) {
        return snapshot(app);
    }
    if service == "lastfm" {
        {
            let mut slot = signin_slot().lock().unwrap_or_else(|e| e.into_inner());
            if let Some((seq, _)) = *slot {
                *slot = Some((seq, true));
            }
        }
        *signin_error_slot().lock().unwrap_or_else(|e| e.into_inner()) = None;
        update_store(app, |store| {
            if let Some(lf) = store.get_mut("lastfm").and_then(|v| v.as_object_mut()) {
                lf.insert("session".into(), Value::Null);
                lf.insert("username".into(), Value::Null);
            }
        });
    } else if service == "listenbrainz" {
        update_store(app, |store| {
            if let Some(lb) = store.get_mut("listenbrainz").and_then(|v| v.as_object_mut()) {
                lb.insert("token".into(), Value::Null);
                lb.insert("username".into(), Value::Null);
            }
        });
    } else {
        update_store(app, |store| {
            if let Some(r) = store.get_mut("resonance").and_then(|v| v.as_object_mut()) {
                r.insert("apiKey".into(), Value::Null);
            }
        });
    }
    // queued listens belong to the account that just left
    update_store(app, |store| {
        if let Some(outbox) = store.get_mut("outbox").and_then(|v| v.as_array_mut()) {
            outbox.retain(|item| item.get("service").and_then(|v| v.as_str()) != Some(service));
        }
    });
    emit_changed(app);
    snapshot(app)
}

pub fn apply_settings(app: &AppHandle, change: &Value) -> Value {
    let Some(change_obj) = change.as_object() else {
        return snapshot(app);
    };
    update_store(app, |store| {
        let bools = |target: &mut Map<String, Value>, src: Option<&Map<String, Value>>, keys: &[&str]| {
            if let Some(src) = src {
                for k in keys {
                    if let Some(b) = src.get(*k).and_then(|v| v.as_bool()) {
                        target.insert(k.to_string(), Value::Bool(b));
                    }
                }
            }
        };
        if let Some(lf) = store.get_mut("lastfm").and_then(|v| v.as_object_mut()) {
            bools(lf, change_obj.get("lastfm").and_then(|v| v.as_object()), &["scrobble", "nowPlaying", "primaryArtistOnly"]);
        }
        if let Some(lb) = store.get_mut("listenbrainz").and_then(|v| v.as_object_mut()) {
            bools(lb, change_obj.get("listenbrainz").and_then(|v| v.as_object()), &["enabled", "primaryArtistOnly"]);
        }
        if let Some(r) = store.get_mut("resonance").and_then(|v| v.as_object_mut()) {
            bools(r, change_obj.get("resonance").and_then(|v| v.as_object()), &["enabled", "nowPlaying", "primaryArtistOnly"]);
            if let Some(t) = change_obj.get("resonance").and_then(|r| r.get("thresholdPercent")).and_then(|v| v.as_f64()) {
                if t.is_finite() {
                    r.insert("thresholdPercent".into(), json!(t.round().clamp(10.0, 100.0) as i64));
                }
            }
        }
        if let Some(rules_change) = change_obj.get("rules").and_then(|v| v.as_object()) {
            if let Some(rules) = store.get_mut("rules").and_then(|v| v.as_object_mut()) {
                if let Some(v) = rules_change.get("minDurationSec").and_then(|v| v.as_f64()) {
                    if v.is_finite() {
                        rules.insert("minDurationSec".into(), json!(v.round().clamp(0.0, 600.0) as i64));
                    }
                }
                if let Some(v) = rules_change.get("delayPercent").and_then(|v| v.as_f64()) {
                    if v.is_finite() {
                        rules.insert("delayPercent".into(), json!(v.clamp(0.1, 1.0)));
                    }
                }
                if let Some(v) = rules_change.get("delaySeconds").and_then(|v| v.as_f64()) {
                    if v.is_finite() {
                        rules.insert("delaySeconds".into(), json!(v.round().clamp(30.0, 1200.0) as i64));
                    }
                }
            }
        }
    });
    emit_changed(app);
    snapshot(app)
}

// ---- plays from the page ---------------------------------------------------------

fn read_track(raw: &Value) -> Option<Value> {
    let obj = raw.as_object()?;
    let clean = |k: &str| -> String {
        obj.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .chars()
            .take(MAX_TEXT)
            .collect()
    };
    let title = clean("title");
    let artist = clean("artist");
    if title.is_empty() || artist.is_empty() {
        return None;
    }
    let duration_sec = obj
        .get("durationSec")
        .and_then(|v| v.as_f64())
        .filter(|d| d.is_finite() && *d > 0.0)
        .unwrap_or(0.0);
    let album = clean("album");
    Some(json!({
        "title": title,
        "artist": artist,
        "album": if album.is_empty() { Value::Null } else { Value::String(album) },
        "durationSec": duration_sec,
    }))
}

pub async fn now_playing(app: &AppHandle, raw_track: &Value, raw_position: &Value) {
    let Some(track) = read_track(raw_track) else { return };
    let position_sec = raw_position.as_f64().filter(|v| v.is_finite()).unwrap_or(0.0);
    let store = read_store(app);
    let title = track.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let artist_raw = track.get("artist").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let album = track.get("album").and_then(|v| v.as_str()).map(|s| s.to_string());
    let duration_sec = track.get("durationSec").and_then(|v| v.as_f64()).unwrap_or(0.0);

    if scrobbling_on(app, "lastfm")
        && store.pointer("/lastfm/nowPlaying").and_then(|v| v.as_bool()).unwrap_or(true)
    {
        if let Some(session) = lastfm_session(app) {
            let mut extra = vec![
                ("artist".to_string(), artist_for(app, "lastfm", &artist_raw)),
                ("track".to_string(), title.clone()),
            ];
            if let Some(album) = &album {
                extra.push(("album".to_string(), album.clone()));
            }
            if duration_sec > 0.0 {
                extra.push(("duration".to_string(), duration_sec.round().to_string()));
            }
            let _ = lastfm_call(app, "track.updateNowPlaying", &extra, Some(&session)).await;
        }
    }

    if scrobbling_on(app, "listenbrainz") {
        if let Some(token) = listenbrainz_token(app) {
            let body = listenbrainz_body(
                "playing_now",
                &artist_for(app, "listenbrainz", &artist_raw),
                &title,
                album.as_deref(),
                duration_sec as i64,
                (0, None, None, Some((position_sec * 1000.0).round() as i64)),
            );
            let _ = http_request(
                app,
                &format!("{LISTENBRAINZ_API}/submit-listens"),
                "POST",
                &[("Content-Type", "application/json".into()), ("Authorization", format!("Token {token}"))],
                Some(body),
            )
            .await;
        }
    }

    if scrobbling_on(app, "resonance")
        && store.pointer("/resonance/nowPlaying").and_then(|v| v.as_bool()).unwrap_or(true)
    {
        if let Some((server, username, key)) = resonance_credentials(app) {
            let expires = if duration_sec > 0.0 {
                ((duration_sec - position_sec.max(0.0)).round() as i64).clamp(1, 86_400)
            } else {
                60
            };
            let body = json!({
                "artist": artist_for(app, "resonance", &artist_raw),
                "track": title,
                "expires_in": expires,
            })
            .to_string();
            let _ = http_request(
                app,
                &resonance_url(&server, &username, "nowplaying"),
                "POST",
                &[("Content-Type", "application/json".into()), ("Authorization", format!("Bearer {key}"))],
                Some(body),
            )
            .await;
        }
    }
}

pub async fn listen(app: &AppHandle, raw: &Value) {
    let Some(obj) = raw.as_object() else { return };
    let Some(track_raw) = obj.get("track") else { return };
    let Some(track) = read_track(track_raw) else { return };
    let services: Vec<String> = obj
        .get("services")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .filter(|s| SERVICES.contains(s))
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();
    if services.is_empty() {
        return;
    }
    let started_at = clamp_listened_at(obj.get("startedAt").and_then(|v| v.as_i64()).unwrap_or(0));
    let ms = |k: &str| -> Option<i64> {
        obj.get(k)
            .and_then(|v| v.as_f64())
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v.round() as i64)
    };
    let start_ms = ms("startedAtMs");
    let end_ms = ms("endedAtMs");
    let now = now_ms();
    let title = track.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let artist_raw = track.get("artist").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let album = track.get("album").cloned().unwrap_or(Value::Null);
    let duration_sec = track.get("durationSec").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let mut added = false;
    update_store(app, |store| {
        let mut keys: std::collections::HashSet<String> = store
            .get("outbox")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().map(scrobble_key).collect())
            .unwrap_or_default();
        let outbox = store
            .entry("outbox")
            .or_insert_with(|| Value::Array(vec![]));
        let Some(outbox) = outbox.as_array_mut() else { return };
        for service in &services {
            if !scrobbling_on(app, service) {
                continue;
            }
            let mut item = json!({
                "service": service,
                "account": account_of(app, service),
                "artist": artist_for(app, service, &artist_raw),
                "track": title,
                "album": album,
                "durationSec": duration_sec,
                "startedAt": started_at,
                "attempts": 0,
                "nextAttemptAt": 0,
                "queuedAt": now,
                "lastError": null,
            });
            if service == "listenbrainz" {
                if let Some(o) = item.as_object_mut() {
                    o.insert("startMs".into(), json!(start_ms.unwrap_or(started_at * 1000)));
                    o.insert("endMs".into(), json!(end_ms.unwrap_or(now_ms())));
                }
            }
            let key = scrobble_key(&item);
            if keys.contains(&key) {
                continue;
            }
            keys.insert(key);
            outbox.push(item);
            added = true;
        }
        if added && outbox.len() > MAX_QUEUE {
            let excess = outbox.len() - MAX_QUEUE;
            outbox.drain(..excess);
        }
    });
    if !added {
        return;
    }
    emit_changed(app);
    flush(app).await;
}

// ---- delivery ---------------------------------------------------------------------

async fn deliver(app: &AppHandle, item: &Value) -> Delivery {
    let service = item.get("service").and_then(|v| v.as_str()).unwrap_or("");
    if service == "lastfm" {
        let Some(session) = lastfm_session(app) else {
            return Delivery::Permanent { reason: "signed out".into() };
        };
        let mut extra: Vec<(String, String)> = vec![
            ("artist[0]".into(), item.get("artist").and_then(|v| v.as_str()).unwrap_or("").to_string()),
            ("track[0]".into(), item.get("track").and_then(|v| v.as_str()).unwrap_or("").to_string()),
            (
                "timestamp[0]".into(),
                item.get("startedAt").and_then(|v| v.as_i64()).unwrap_or(0).to_string(),
            ),
        ];
        if let Some(album) = item.get("album").and_then(|v| v.as_str()) {
            extra.push(("album[0]".into(), album.to_string()));
        }
        let dur = item.get("durationSec").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if dur > 0.0 {
            extra.push(("duration[0]".into(), dur.round().to_string()));
        }
        return match lastfm_call(app, "track.scrobble", &extra, Some(&session)).await {
            Ok(_) => Delivery::Sent,
            Err(e) => classify_lastfm(e.code, &e.message),
        };
    }
    if service == "listenbrainz" {
        let Some(token) = listenbrainz_token(app) else {
            return Delivery::Permanent { reason: "signed out".into() };
        };
        let body = listenbrainz_body(
            "single",
            item.get("artist").and_then(|v| v.as_str()).unwrap_or(""),
            item.get("track").and_then(|v| v.as_str()).unwrap_or(""),
            item.get("album").and_then(|v| v.as_str()),
            item.get("durationSec").and_then(|v| v.as_f64()).unwrap_or(0.0) as i64,
            (
                item.get("startedAt").and_then(|v| v.as_i64()).unwrap_or(0),
                item.get("startMs").and_then(|v| v.as_i64()),
                item.get("endMs").and_then(|v| v.as_i64()),
                None,
            ),
        );
        let (status, _) = http_request(
            app,
            &format!("{LISTENBRAINZ_API}/submit-listens"),
            "POST",
            &[("Content-Type", "application/json".into()), ("Authorization", format!("Token {token}"))],
            Some(body),
        )
        .await;
        return classify_listenbrainz(status);
    }
    let Some((server, username, key)) = resonance_credentials(app) else {
        return Delivery::Permanent { reason: "signed out".into() };
    };
    let (status, _) = http_request(
        app,
        &resonance_url(&server, &username, "listens"),
        "POST",
        &[("Content-Type", "application/json".into()), ("Authorization", format!("Bearer {key}"))],
        Some(resonance_listen_body(item)),
    )
    .await;
    classify_resonance(status)
}

fn flushing_slot() -> &'static Mutex<bool> {
    static SLOT: OnceLock<Mutex<bool>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(false))
}

pub async fn flush(app: &AppHandle) {
    {
        let mut busy = flushing_slot().lock().unwrap_or_else(|e| e.into_inner());
        if *busy {
            return;
        }
        *busy = true;
    }
    let result = flush_inner(app).await;
    *flushing_slot().lock().unwrap_or_else(|e| e.into_inner()) = false;
    result
}

async fn flush_inner(app: &AppHandle) {
    // prune stale / dead-account items
    {
        let now = now_ms();
        let live: std::collections::HashSet<String> = SERVICES
            .iter()
            .filter(|s| scrobbling_on(app, s))
            .map(|s| account_of(app, s))
            .collect();
        update_store(app, |store| {
            if let Some(outbox) = store.get_mut("outbox").and_then(|v| v.as_array_mut()) {
                outbox.retain(|item| {
                    let account = item.get("account").and_then(|v| v.as_str()).unwrap_or("");
                    let queued = item.get("queuedAt").and_then(|v| v.as_i64()).unwrap_or(0);
                    live.contains(account) && now - queued < MAX_QUEUE_AGE_MS
                });
            }
        });
    }

    loop {
        let due = {
            let store = read_store(app);
            let now = now_ms();
            store
                .get("outbox")
                .and_then(|v| v.as_array())
                .and_then(|a| {
                    a.iter()
                        .find(|item| item.get("nextAttemptAt").and_then(|v| v.as_i64()).unwrap_or(0) <= now)
                        .cloned()
                })
        };
        let Some(item) = due else { break };
        let result = deliver(app, &item).await;
        let account_key = scrobble_key(&item);
        match result {
            Delivery::Sent => {
                update_store(app, |store| {
                    if let Some(outbox) = store.get_mut("outbox").and_then(|v| v.as_array_mut()) {
                        outbox.retain(|other| scrobble_key(other) != account_key);
                    }
                });
            }
            Delivery::Permanent { reason } => {
                let _ = reason;
                update_store(app, |store| {
                    if let Some(outbox) = store.get_mut("outbox").and_then(|v| v.as_array_mut()) {
                        outbox.retain(|other| scrobble_key(other) != account_key);
                    }
                });
            }
            Delivery::Transient { reason, retry_after_ms } => {
                let service = item.get("service").and_then(|v| v.as_str()).unwrap_or("").to_string();
                update_store(app, |store| {
                    if let Some(outbox) = store.get_mut("outbox").and_then(|v| v.as_array_mut()) {
                        for other in outbox.iter_mut() {
                            if scrobble_key(other) == account_key {
                                let attempts = other.get("attempts").and_then(|v| v.as_i64()).unwrap_or(0) + 1;
                                let next = next_attempt_at(attempts, now_ms(), retry_after_ms);
                                if let Some(o) = other.as_object_mut() {
                                    o.insert("attempts".into(), json!(attempts));
                                    o.insert("lastError".into(), json!(reason));
                                    o.insert("nextAttemptAt".into(), json!(next));
                                }
                            } else if retry_after_ms.is_some()
                                && other.get("service").and_then(|v| v.as_str()) == Some(service.as_str())
                            {
                                let attempts = other.get("attempts").and_then(|v| v.as_i64()).unwrap_or(0);
                                let next = next_attempt_at(attempts, now_ms(), retry_after_ms);
                                if let Some(o) = other.as_object_mut() {
                                    let cur = o.get("nextAttemptAt").and_then(|v| v.as_i64()).unwrap_or(0);
                                    o.insert("nextAttemptAt".into(), json!(cur.max(next)));
                                }
                            }
                        }
                    }
                });
            }
        }
    }
    emit_changed(app);
}

pub fn start_flush_timer(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(10)).await;
        flush(&app).await;
    });
}

// keep HashMap referenced for signature params ordering parity with upstream
#[allow(dead_code)]
fn _unused(_: HashMap<String, String>) {}
