// Discord Rich Presence + Spotify, ported from the official PC app's
// extension services (TeamBitChord/BitChord-PC, extension/lib/discord.ts and
// extension/lib/spotify.ts), running in the Rust backend:
//
// - Discord: user-token gateway (wss://gateway.discord.gg), Kizzy-style.
//   The token is harvested from the discord.com login window's cookies and
//   kept DPAPI-encrypted; the page never sees it.
// - Spotify: the `sp_dc` cookie from the open.spotify.com login window,
//   an access token minted from it (TOTP over the web player's secret),
//   and Pathfinder GraphQL for library/playlists/tracks/canvas.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use hmac::{Hmac, Mac};
use serde_json::{json, Map, Value};
use sha1::Sha1;
use tauri::{AppHandle, Emitter};
use tokio_tungstenite::tungstenite::Message;

use crate::{
    cookie_value, data_dir, http_client, load_session, open_login_window, read_json_file,
    save_session, store_path, write_json_file,
};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}




fn cfg_get(app: &AppHandle) -> Value {
    read_json_file(&store_path(app, "config.json"))
}

fn cfg_set(app: &AppHandle, key: &str, value: Value) {
    let path = store_path(app, "config.json");
    let mut cfg = read_json_file(&path);
    if let Some(o) = cfg.as_object_mut() {
        o.insert(key.to_string(), value);
    }
    write_json_file(&path, &cfg);
}

fn emit_bridge(app: &AppHandle, event: &str, data: Value) {
    let _ = app.emit("bridge-event", json!({ "event": event, "data": data }));
}

fn os_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "Mac OS X"
    } else {
        "Linux"
    }
}

// ===========================================================================
// Discord (user-token gateway)
// ===========================================================================

const DISCORD_APP_ID: &str = "1543679166967193620";
const DISCORD_API: &str = "https://discord.com/api/v9";
const DISCORD_GATEWAY: &str = "wss://gateway.discord.gg/?v=9&encoding=json";

struct GwState {
    status: String,
    problem: Option<String>,
    tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    last_presence: Option<Value>,
    last_frame: String,
    handle: Option<tokio::task::AbortHandle>,
    running: bool,
    js_owned: bool,
}

fn gw() -> &'static Mutex<GwState> {
    static GW: OnceLock<Mutex<GwState>> = OnceLock::new();
    GW.get_or_init(|| {
        Mutex::new(GwState {
            status: "off".to_string(),
            problem: None,
            tx: None,
            last_presence: None,
            last_frame: String::new(),
            handle: None,
            running: false,
            js_owned: false,
        })
    })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn discord_token(app: &AppHandle) -> Option<String> {
    // REST surface (@me, external assets): the `token` cookie wins — the
    // mirrored localStorage token is refused there with 401.
    let header = load_session(app, "discord-session.dat")?;
    cookie_value(&header, "token")
        .filter(|t| !t.is_empty())
        .or_else(|| cookie_value(&header, "__rustchord_token").map(|t| percent_decode(&t)))
        .filter(|t| !t.is_empty())
        .map(|t| {
            // Discord's web client stores the token JSON-quoted in
            // localStorage; an older mirror may still carry the quotes.
            let t = t.trim();
            if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
                t[1..t.len() - 1].to_string()
            } else {
                t.to_string()
            }
        })
}

fn discord_enabled_pref(app: &AppHandle) -> bool {
    cfg_get(app)
        .get("discord_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn discord_should_run(app: &AppHandle) -> bool {
    discord_enabled_pref(app) && discord_gateway_token(app).is_some()
}

fn discord_cached_user(app: &AppHandle) -> Value {
    let cfg = cfg_get(app);
    let name = cfg.get("discord_user_name").and_then(|v| v.as_str());
    match name {
        Some(name) => json!({
            "name": name,
            "username": cfg.get("discord_user_username").and_then(|v| v.as_str()).unwrap_or(""),
            "avatarUrl": cfg.get("discord_user_avatar").cloned().unwrap_or(Value::Null),
        }),
        None => Value::Null,
    }
}

pub fn discord_state(app: &AppHandle) -> Value {
    let token = discord_token(app).or_else(|| discord_gateway_token(app));
    let enabled = discord_enabled_pref(app);
    if enabled && token.is_some() {
        discord_ensure_gateway(app);
    }
    let (status, problem) = {
        let g = gw().lock().unwrap_or_else(|e| e.into_inner());
        (g.status.clone(), g.problem.clone())
    };
    let gateway = if !enabled || token.is_none() {
        "off".to_string()
    } else {
        status
    };
    json!({
        "available": true,
        "connected": token.is_some(),
        "enabled": enabled,
        "user": if token.is_some() { discord_cached_user(app) } else { Value::Null },
        "gateway": gateway,
        "problem": problem,
    })
}

fn discord_super_properties() -> String {
    use base64::Engine;
    static CACHE: OnceLock<String> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";
            let json = format!(
                "{{\"os\":\"Windows\",\"browser\":\"Chrome\",\"device\":\"\",\"system_locale\":\"en-US\",\"browser_user_agent\":\"{ua}\",\"browser_version\":\"126.0.0.0\",\"os_version\":\"\",\"referrer\":\"\",\"referring_domain\":\"\",\"release_channel\":\"stable\",\"client_build_number\":352675,\"client_event_source\":null}}"
            );
            base64::engine::general_purpose::STANDARD.encode(json.as_bytes())
        })
        .clone()
}

async fn discord_api(
    app: &AppHandle,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let client = http_client(app);
    let url = format!("{DISCORD_API}{path}");
    let mut req = match method {
        "POST" => client.post(&url),
        _ => client.get(&url),
    }
    .header("Authorization", token)
    .header("X-Super-Properties", discord_super_properties())
    .header("Origin", "https://discord.com")
    .header("Referer", "https://discord.com/")
    .header("X-Discord-Locale", "en-US")
    .header("Content-Type", "application/json");
    if let Some(b) = body {
        req = req.body(b.to_string());
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("discord api {path} -> {status}"));
    }
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

pub async fn discord_fetch_and_cache_user(app: &AppHandle, token: &str) {
    match discord_api(app, token, "GET", "/users/@me", None).await {
        Ok(me) => {
        let id = me.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let username = me
            .get("username")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let name = me
            .get("global_name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&username)
            .to_string();
        let avatar_url = me
            .get("avatar")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|a| format!("https://cdn.discordapp.com/avatars/{id}/{a}.png"));
        cfg_set(app, "discord_user_name", Value::String(name));
        cfg_set(app, "discord_user_username", Value::String(username));
        cfg_set(
            app,
            "discord_user_avatar",
            avatar_url.map(Value::String).unwrap_or(Value::Null),
        );
        }
        Err(e) => {
        }
    }
}

fn discord_gateway_token(app: &AppHandle) -> Option<String> {
    // Gateway surface: the mirrored localStorage token is the one the
    // gateway accepts (the `token` cookie gets close code 4004 there).
    let header = load_session(app, "discord-session.dat")?;
    cookie_value(&header, "__rustchord_token")
        .map(|t| percent_decode(&t))
        .filter(|t| !t.is_empty())
        .or_else(|| cookie_value(&header, "token"))
        .filter(|t| !t.is_empty())
        .map(|t| {
            let t = t.trim();
            if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
                t[1..t.len() - 1].to_string()
            } else {
                t.to_string()
            }
        })
}

pub async fn discord_after_signin(app: &AppHandle) {
    gw_set_status("connecting", None);
    {
        let rest = discord_token(app).unwrap_or_default();
        let gw = discord_gateway_token(app).unwrap_or_default();
        let fp = |t: &str| format!("len={} {}..{}", t.len(), t.chars().take(4).collect::<String>(), t.chars().rev().take(4).collect::<String>());
    }
    if let Some(token) = discord_token(app) {
        discord_fetch_and_cache_user(app, &token).await;
    }
    if discord_enabled_pref(app) {
        discord_ensure_gateway(app);
    }
}

pub fn discord_connect_start(app: AppHandle) {
    tokio::spawn(async move {
        let _ = crate::discord_signin_window(app).await;
    });
}

pub fn discord_disconnect(app: &AppHandle) {
    let _ = std::fs::remove_file(store_path(app, "discord-session.dat"));
    for key in ["discord_user_name", "discord_user_username", "discord_user_avatar"] {
        cfg_set(app, key, Value::Null);
    }
    {
        let mut g = gw().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(h) = g.handle.take() {
            h.abort();
        }
        g.running = false;
        g.tx = None;
        g.last_presence = None;
        g.last_frame.clear();
        g.status = "off".to_string();
        g.problem = None;
    }
    emit_bridge(app, "discord.state", discord_state(app));
}

pub fn discord_apply_enabled(app: &AppHandle) {
    if discord_enabled_pref(app) {
        gw_set_status("connecting", None);
    }
    if discord_enabled_pref(app) && discord_token(app).is_some() {
        discord_ensure_gateway(app);
    } else {
        let mut g = gw().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(h) = g.handle.take() {
            h.abort();
        }
        g.running = false;
        g.tx = None;
        g.status = "off".to_string();
    }
    emit_bridge(app, "discord.state", discord_state(app));
}

fn gw_set_status(status: &str, problem: Option<String>) {
    let mut g = gw().lock().unwrap_or_else(|e| e.into_inner());
    g.status = status.to_string();
    g.problem = problem;
}

pub fn discord_token_get(app: &AppHandle) -> Option<String> {
    discord_gateway_token(app)
}

pub fn discord_gateway_status(app: &AppHandle, status: String, problem: Option<String>) {
    // The in-page (JS) gateway owns the connection and reports its state
    // here; the Rust loop must not also connect with the same token.
    {
        let mut g = gw().lock().unwrap_or_else(|e| e.into_inner());
        g.js_owned = true;
        g.status = status;
        g.problem = problem;
    }
    emit_bridge(app, "discord.state", discord_state(app));
}

pub fn discord_ensure_gateway(app: &AppHandle) {
    {
        let mut g = gw().lock().unwrap_or_else(|e| e.into_inner());
        if g.running || g.js_owned || g.status == "error" {
            // After a 4004 the loop has stopped on purpose; only an explicit
            // reconnect (fresh capture / re-enable) clears the error state.
            return;
        }
        g.running = true;
        g.status = "connecting".to_string();
        g.problem = None;
    }
    let app2 = app.clone();
    let handle = tokio::spawn(async move {
        gateway_loop(&app2).await;
        let mut g = gw().lock().unwrap_or_else(|e| e.into_inner());
        g.running = false;
        g.tx = None;
        if g.status != "error" {
            g.status = "off".to_string();
        }
    });
    gw().lock().unwrap_or_else(|e| e.into_inner()).handle = Some(handle.abort_handle());
}

async fn gateway_loop(app: &AppHandle) {
    let mut backoff_ms: u64 = 1_000;
    loop {
        if !discord_should_run(app) {
            break;
        }
        let Some(token) = discord_gateway_token(app) else { break };
        gw_set_status("connecting", None);
        match gateway_session(app, &token).await {
            Ok((was_ready, close_dbg)) => {
                if was_ready {
                    backoff_ms = 1_000;
                }
                if close_dbg.as_deref().map(|d| d.contains("4004")).unwrap_or(false) {
                    // 4004: authentication failed. Retrying with the same
                    // token never helps: stop and let the user reconnect
                    // (presence falls back to Discord IPC meanwhile).
                    gw_set_status(
                        "error",
                        Some("Discord refused the token. Connect the account again.".to_string()),
                    );
                    emit_bridge(app, "discord.state", discord_state(app));
                    break;
                }
            }
            Err(e) => {
                gw_set_status("error", Some(e));
                emit_bridge(app, "discord.state", discord_state(app));
            }
        }
        if !discord_should_run(app) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
        backoff_ms = (backoff_ms * 2).min(60_000);
    }
}

/// One gateway connection. Returns Ok(was_ready).
async fn ws_send_json<W>(write: &mut W, v: Value)
where
    W: futures_util::Sink<Message> + Unpin,
    W::Error: std::fmt::Debug,
{
    let _ = write.send(Message::Text(v.to_string().into())).await;
}

async fn ws_send_text<W>(write: &mut W, text: String)
where
    W: futures_util::Sink<Message> + Unpin,
    W::Error: std::fmt::Debug,
{
    let _ = write.send(Message::Text(text.into())).await;
}

async fn gateway_session(app: &AppHandle, token: &str) -> Result<(bool, Option<String>), String> {
    use tokio_tungstenite::connect_async;

    let (ws, _) = connect_async(DISCORD_GATEWAY)
        .await
        .map_err(|e| format!("gateway connect: {e}"))?;
    let (mut write, mut read) = ws.split();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    {
        let mut g = gw().lock().unwrap_or_else(|e| e.into_inner());
        g.tx = Some(tx);
    }

    let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36 Edg/159.0.0.0";

    let mut seq: Option<i64> = None;
    let mut session_id: Option<String> = None;
    let mut ready = false;
    let mut hb_interval_ms: u64 = 0;
    let mut hb_deadline: Option<tokio::time::Instant> = None;
    let mut awaiting_ack = false;

    loop {
        let hb_fut = async move {
            match hb_deadline {
                Some(d) => tokio::time::sleep_until(d).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            msg = read.next() => {
                let Some(msg) = msg else { break Ok((ready, None)) };
                let text = match msg {
                    Ok(Message::Text(t)) => t.to_string(),
                    Ok(Message::Close(frame)) => {
                        let dbg = frame.as_ref().map(|f| format!("{:?}", f.code));
                        break Ok((ready, dbg));
                    }
                    Ok(_) => continue,
                    Err(e) => return Err(e.to_string()),
                };
                let Ok(payload) = serde_json::from_str::<Value>(&text) else { continue };
                if let Some(s) = payload.get("s").and_then(|v| v.as_i64()) {
                    seq = Some(s);
                }
                match payload.get("op").and_then(|v| v.as_i64()) {
                    Some(10) => {
                        hb_interval_ms = payload.pointer("/d/heartbeat_interval").and_then(|v| v.as_u64()).unwrap_or(41_250);
                        if let (Some(sid), Some(s)) = (session_id.clone(), seq) {
                            ws_send_json(&mut write, json!({"op":6,"d":{"token":token,"session_id":sid,"seq":s}})).await;
                        } else {
                            ws_send_json(&mut write, json!({
                                "op": 2,
                                "d": {
                                    "token": token,
                                    "capabilities": 16381,
                                    "properties": {"os": os_name(), "browser": "Chrome", "device": ""},
                                    "presence": {"status": "online", "since": 0, "activities": [], "afk": false},
                                    "compress": false,
                                    "client_state": {
                                        "guild_versions": {},
                                        "highest_last_message_id": "0",
                                        "read_state_version": 0,
                                        "user_guild_settings_version": -1,
                                        "user_settings_version": -1,
                                        "private_channels_version": "0",
                                        "api_code_version": 0
                                    }
                                }
                            })).await;
                        }
                        let first = (hb_interval_ms as f64 * 0.7) as u64;
                        hb_deadline = Some(tokio::time::Instant::now() + Duration::from_millis(first.max(1_000)));
                        awaiting_ack = false;
                    }
                    Some(0) => {
                        if payload.get("t").and_then(|v| v.as_str()) == Some("READY") {
                            session_id = payload.pointer("/d/session_id").and_then(|v| v.as_str()).map(|s| s.to_string());
                            // The READY payload carries the account; cache it
                            // for the settings card (REST @me may refuse the
                            // token from this client while the gateway accepts it).
                            if let Some(user) = payload.pointer("/d/user") {
                                let username = user.get("username").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                let name = user
                                    .get("global_name")
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or(&username)
                                    .to_string();
                                let avatar_url = user
                                    .get("avatar")
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.is_empty())
                                    .map(|a| {
                                        format!(
                                            "https://cdn.discordapp.com/avatars/{}/{}",
                                            user.get("id").and_then(|v| v.as_str()).unwrap_or(""),
                                            a
                                        )
                                    });
                                if !name.is_empty() {
                                    cfg_set(app, "discord_user_name", Value::String(name));
                                    cfg_set(app, "discord_user_username", Value::String(username));
                                    cfg_set(
                                        app,
                                        "discord_user_avatar",
                                        avatar_url.map(Value::String).unwrap_or(Value::Null),
                                    );

                                }
                            }
                            ready = true;
                            gw_set_status("ready", None);
                            emit_bridge(app, "discord.state", discord_state(app));
                            let last = gw().lock().unwrap_or_else(|e| e.into_inner()).last_presence.clone();
                            if let Some(p) = last {
                                ws_send_text(&mut write, json!({"op":3,"d":p}).to_string()).await;
                            }
                        }
                    }
                    Some(1) => {
                        ws_send_json(&mut write, json!({"op":1,"d":seq})).await;
                    }
                    Some(11) => {
                        awaiting_ack = false;
                    }
                    Some(7) => break Ok((ready, None)),
                    Some(9) => {
                        session_id = None;
                        seq = None;
                        ready = false;
                        ws_send_json(&mut write, json!({
                            "op": 2,
                            "d": {
                                "token": token,
                                "capabilities": 16381,
                                "properties": {"os": os_name(), "browser": "Chrome", "device": ""},
                                "presence": {"status": "online", "since": 0, "activities": [], "afk": false},
                                "compress": false,
                                "client_state": {
                                    "guild_versions": {},
                                    "highest_last_message_id": "0",
                                    "read_state_version": 0,
                                    "user_guild_settings_version": -1,
                                    "user_settings_version": -1,
                                    "private_channels_version": "0",
                                    "api_code_version": 0
                                }
                            }
                        })).await;
                    }
                    _ => {}
                }
            }
            out = rx.recv() => {
                let Some(frame) = out else { break Ok((ready, None)) };
                let is_presence = frame.contains("\"op\":3") || frame.contains("\"op\": 3");
                if write.send(Message::Text(frame.clone().into())).await.is_ok() && is_presence {
                    gw().lock().unwrap_or_else(|e| e.into_inner()).last_frame = frame;
                }
            }
            _ = hb_fut => {
                if hb_interval_ms == 0 { continue; }
                if awaiting_ack {
                    return Err("heartbeat unacknowledged".to_string());
                }
                awaiting_ack = true;
                ws_send_json(&mut write, json!({"op":1,"d":seq})).await;
                hb_deadline = Some(tokio::time::Instant::now() + Duration::from_millis(hb_interval_ms));
            }
        }
        let _ = ua;
    }
}

fn external_asset_cache() -> &'static Mutex<HashMap<String, Option<String>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

async fn discord_external_asset(app: &AppHandle, token: &str, image_url: &str) -> Option<String> {
    {
        let cache = external_asset_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = cache.get(image_url) {
            return v.clone();
        }
    }
    let asset = match discord_api(
        app,
        token,
        "POST",
        &format!("/applications/{DISCORD_APP_ID}/external-assets"),
        Some(json!({ "urls": [image_url] })),
    )
    .await
    {
        Ok(list) => list
            .as_array()
            .and_then(|a| a.first())
            .and_then(|o| o.get("external_asset_path"))
            .and_then(|v| v.as_str())
            .map(|p| format!("mp:{p}")),
        Err(_) => None,
    };
    let mut cache = external_asset_cache().lock().unwrap_or_else(|e| e.into_inner());
    cache.insert(image_url.to_string(), asset.clone());
    if cache.len() > 50 {
        if let Some(k) = cache.keys().next().cloned() {
            cache.remove(&k);
        }
    }
    asset
}

fn discord_button_label(text: Option<&str>, fallback: &str, title: &str) -> String {
    let label = text.map(|t| t.trim()).filter(|t| !t.is_empty()).unwrap_or(fallback);
    label.replace("{song_name}", title)
}

fn discord_ipc_pipe() -> &'static Mutex<Option<std::fs::File>> {
    static PIPE: OnceLock<Mutex<Option<std::fs::File>>> = OnceLock::new();
    PIPE.get_or_init(|| Mutex::new(None))
}

fn discord_ipc_write(f: &mut std::fs::File, opcode: i32, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let body = text.as_bytes();
    f.write_all(&opcode.to_le_bytes())?;
    f.write_all(&(body.len() as i32).to_le_bytes())?;
    f.write_all(body)?;
    f.flush()
}

/// Fallback presence via the Discord desktop app's local IPC pipe, used
/// while the user-token gateway is not ready (e.g. after a 4004 stop).
fn discord_ipc_publish(presence: &Value) {
    let activity = presence
        .get("activities")
        .and_then(|a| a.as_array())
        .and_then(|a| a.first())
        .cloned()
        .map(|mut a| {
            if let Some(o) = a.as_object_mut() {
                o.retain(|_, v| !v.is_null());
            }
            a
        });
    let mut guard = discord_ipc_pipe().lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        for i in 0..10 {
            let path = format!(r"\\.\pipe\discord-ipc-{i}");
            if let Ok(mut f) = std::fs::OpenOptions::new().read(true).write(true).open(&path) {
                let hello = json!({ "v": 1, "client_id": DISCORD_APP_ID }).to_string();
                if discord_ipc_write(&mut f, 0, &hello).is_ok() {
                    *guard = Some(f);
                    break;
                }
            }
        }
    }
    if let Some(f) = guard.as_mut() {
        let payload = json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id(), "activity": activity },
            "nonce": format!("{}-{}", now_ms(), std::process::id()),
        })
        .to_string();
        if discord_ipc_write(f, 1, &payload).is_err() {
            *guard = None;
        }
    }
}

pub async fn discord_publish(app: &AppHandle, track: Option<&Value>, data: &Value) {
    if !discord_enabled_pref(app) {
        return;
    }
    if gw().lock().unwrap_or_else(|e| e.into_inner()).js_owned {
        // The in-page JS gateway owns the connection and presence sends.
        return;
    }
    let Some(token) = discord_token(app) else { return };
    let options = data.get("options").cloned().unwrap_or_else(|| json!({}));
    let status = options
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("online")
        .to_string();
    let presence: Value = match track {
        None => json!({ "activities": [], "afk": true, "since": 0, "status": status }),
        Some(t) => {
            let now = now_ms();
            let rate = t.get("playbackRate").and_then(|v| v.as_f64()).filter(|r| *r > 0.0).unwrap_or(1.0);
            let pos_ms = t.get("positionMs").and_then(|v| v.as_i64()).unwrap_or(0);
            let dur_ms = t.get("durationMs").and_then(|v| v.as_i64()).unwrap_or(0);
            let title = t.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let artist = t.get("artist").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let video_id = t.get("videoId").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let watch_url = format!("https://music.youtube.com/watch?v={video_id}");
            let cfg = cfg_get(app);
            let fmt_tpl = |key: &str, fallback: String| -> String {
                match cfg.get(key).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                    Some(tpl) => tpl
                        .replace("{title}", &title)
                        .replace("{artist}", &artist)
                        .replace("{album}", t.get("album").and_then(|v| v.as_str()).unwrap_or("")),
                    None => fallback,
                }
            };
            let details = fmt_tpl(
                "discord_details_template",
                if (rate - 1.0).abs() > 0.001 {
                    format!("{title} [{rate:.2}x]")
                } else {
                    title.clone()
                },
            );
            let state = fmt_tpl("discord_state_template", artist.clone());
            let mut buttons: Vec<(String, String)> = Vec::new();
            if options.get("button1Visible").and_then(|v| v.as_bool()).unwrap_or(true) {
                buttons.push((
                    discord_button_label(
                        options.get("button1Text").and_then(|v| v.as_str()),
                        "Listen on YouTube Music",
                        &title,
                    ),
                    watch_url.clone(),
                ));
            }
            if options.get("button2Visible").and_then(|v| v.as_bool()).unwrap_or(true) {
                buttons.push((
                    discord_button_label(
                        options.get("button2Text").and_then(|v| v.as_str()),
                        "Visit RustChord",
                        &title,
                    ),
                    "https://github.com/baconroblox9999-alt/RustChord".to_string(),
                ));
            }
            let art = t
                .get("artworkUrl")
                .and_then(|v| v.as_str())
                .filter(|s| s.starts_with("http"));
            let large_image = match art {
                Some(url) => discord_external_asset(app, &token, url).await.or_else(|| Some(url.to_string())),
                None => None,
            };
            let activity_type = match options.get("activityType").and_then(|v| v.as_str()) {
                Some("playing") => 0,
                Some("watching") => 3,
                Some("competing") => 5,
                _ => 2,
            };
            let activity_name = options
                .get("activityName")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or("RustChord")
                .to_string();
            let mut act = json!({
                "name": activity_name,
                "details": details,
                "details_url": watch_url,
                "state": state,
                "state_url": Value::Null,
                "type": activity_type,
                "status_display_type": if options.get("useDetails").and_then(|v| v.as_bool()).unwrap_or(false) { 2 } else { 1 },
                "timestamps": {
                    "start": now - (pos_ms as f64 / rate) as i64,
                    "end": now + ((dur_ms - pos_ms).max(0) as f64 / rate) as i64,
                },
                "assets": {
                    "large_image": large_image,
                    "small_image": Value::Null,
                    "large_text": Value::Null,
                    "small_text": Value::Null,
                },
                "url": Value::Null,
            });
            if !buttons.is_empty() {
                act["buttons"] = json!(buttons.iter().map(|b| b.0.clone()).collect::<Vec<_>>());
                act["metadata"] = json!({ "button_urls": buttons.iter().map(|b| b.1.clone()).collect::<Vec<_>>() });
                act["application_id"] = json!(DISCORD_APP_ID);
            }
            json!({ "activities": [act], "afk": true, "since": now, "status": status })
        }
    };

    let frame = json!({ "op": 3, "d": presence.clone() }).to_string();
    {
        let mut g = gw().lock().unwrap_or_else(|e| e.into_inner());
        if g.last_frame == frame {
            return;
        }
        g.last_presence = Some(presence.clone());
        g.last_frame = frame.clone();
    }
    discord_ensure_gateway(app);
    let (tx, gw_ready) = {
        let g = gw().lock().unwrap_or_else(|e| e.into_inner());
        (g.tx.clone(), g.status == "ready")
    };
    if gw_ready {
        if let Some(tx) = tx {
            let _ = tx.send(frame);
        }
    }
    // No IPC fallback: the desktop app may be signed into a different
    // account than the web token, so presence must only go out on the
    // gateway identity the user connected here.
}

// ===========================================================================
// Spotify (sp_dc session + TOTP-minted token + Pathfinder)
// ===========================================================================

const SPOTIFY_WEB_PLAYER: &str = "https://open.spotify.com";
const SPOTIFY_CDN: &str = "https://open.spotifycdn.com/cdn/build/web-player/";
const SPOTIFY_PATHFINDER: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
const SPOTIFY_CLIENT_TOKEN: &str = "https://clienttoken.spotify.com/v1/clienttoken";
const SPOTIFY_LIKED_ID: &str = "liked";
const SPOTIFY_LIKED_COVER: &str = "https://misc.scdn.co/liked-songs/liked-songs-640.png";

fn spotify_hashes_known() -> HashMap<String, String> {
    HashMap::from([
        ("libraryV3".into(), "390c78e5b951029bad359785e69b07b536a509c581cbcd0aded5e5067f187455".into()),
        ("fetchPlaylist".into(), "21ea11a6ac75a5f3e01fd365d29c18e0a4a8b7dc09f89bbb5d73910190c6acaf".into()),
        ("fetchLibraryTracks".into(), "087278b20b743578a6262c2b0b4bcd20d879c503cc359a2285baf083ef944240".into()),
        ("canvas".into(), "575138ab27cd5c1b3e54da54d0a7cc8d85485402de26340c2145f0f6bb5e7a9f".into()),
        ("searchTracks".into(), "b02683192a98dde7966b5e6655a79eeb62713eab703eda9902c932818dd52751".into()),
        ("searchDesktop".into(), "dd4baf2c2759133c5422531bda654eadd8363589991778e0496abb8b9d9a40bc".into()),
        ("browseAll".into(), "dbd8b55e09a58afc52eab438bc228ba28fd72ac2f2148c6c26354980e4579001".into()),
        ("home".into(), "b15801631eddd11480e2ffff75f2e7e68678c3f2fa4e9893829ee6b7dff1ff0b".into()),
        ("getAlbum".into(), "0b6ce3511e1b02e4a40fa95440f992acbe85080eb308af9194322d708fc1914f".into()),
        ("queryArtistOverview".into(), "eafb1620d783ece118e72fbfede2b0064483e029d3c1aafafa1c2de0e25a89e7".into()),
        ("profileAttributes".into(), "08ffb4730af3746e04a8301396f20875dbbce10c75243803091a9274eacc8ac0".into()),
    ])
}

const SPOTIFY_KNOWN_SECRET_CODES: [u32; 20] = [107, 81, 49, 57, 67, 93, 87, 81, 69, 67, 40, 93, 48, 50, 46, 91, 94, 113, 41, 47];

#[derive(Clone)]
struct WebPlayerInfo {
    client_version: String,
    secret_version: u32,
    secret_codes: Vec<u32>,
    hashes: HashMap<String, String>,
    complete: bool,
    fetched_at_ms: i64,
}

fn web_player_cache() -> &'static Mutex<Option<WebPlayerInfo>> {
    static CACHE: OnceLock<Mutex<Option<WebPlayerInfo>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn unescape_js(body: &str) -> String {
    let mut out = String::new();
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('u') => {
                if chars.peek() == Some(&'{') {
                    chars.next();
                    let hex: String = chars.by_ref().take_while(|&ch| ch != '}').collect();
                    if let Some(cp) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        out.push(cp);
                    }
                } else {
                    let hex: String = chars.by_ref().take(4).collect();
                    if hex.len() == 4 {
                        if let Some(cp) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                            out.push(cp);
                        }
                    }
                }
            }
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                if hex.len() == 2 {
                    if let Some(cp) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        out.push(cp);
                    }
                }
            }
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Scans `{secret:'...',version:N}` declarations, newest first.
fn secrets_in(script: &str) -> Vec<(u32, Vec<u32>)> {
    let mut out = Vec::new();
    let mut rest = script;
    while let Some(pos) = rest.find("{secret:") {
        let after = &rest[pos + "{secret:".len()..];
        let mut chars = after.chars();
        let Some(quote) = chars.next() else { break };
        if quote != '\'' && quote != '"' {
            rest = after;
            continue;
        }
        let body_start = quote.len_utf8();
        // read the literal body honoring backslash escapes
        let bytes = after.as_bytes();
        let mut i = body_start;
        let mut body = String::new();
        let mut closed = false;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'\\' && i + 1 < bytes.len() {
                body.push('\\');
                body.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if b == quote as u8 {
                closed = true;
                break;
            }
            // push one utf8 char
            let ch_len = utf8_len(bytes[i]);
            if i + ch_len <= bytes.len() {
                body.push_str(&after[i..i + ch_len]);
            }
            i += ch_len;
        }
        if !closed {
            break;
        }
        let tail = &after[i + 1..];
        if let Some(vpos) = tail.find(",version:") {
            let num_str: String = tail[vpos + ",version:".len()..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(version) = num_str.parse::<u32>() {
                let codes: Vec<u32> = unescape_js(&body).chars().map(|c| c as u32).collect();
                out.push((version, codes));
            }
        }
        rest = &after[body_start..];
    }
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out
}

fn utf8_len(b: u8) -> usize {
    if b < 0x80 {
        1
    } else if b >> 5 == 0b110 {
        2
    } else if b >> 4 == 0b1110 {
        3
    } else {
        4
    }
}

fn query_hash_in(script: &str, operation: &str) -> Option<String> {
    for q in ['"', '\''] {
        let needle = format!("{q}{operation}{q}");
        let mut rest = script;
        while let Some(pos) = rest.find(&needle) {
            let after = &rest[pos + needle.len()..];
            let after = after.trim_start();
            let Some(after) = after.strip_prefix(',') else {
                rest = &rest[pos + needle.len()..];
                continue;
            };
            let after = after.trim_start();
            let Some(after) = after.strip_prefix(q).and_then(|a| a.strip_suffix("query").or_else(|| a.strip_prefix(&format!("query{q}")))) else {
                rest = &rest[pos + needle.len()..];
                continue;
            };
            let after = after.trim_start();
            let Some(after) = after.strip_prefix(',') else {
                rest = &rest[pos + needle.len()..];
                continue;
            };
            let after = after.trim_start();
            let Some(hexpart) = after.strip_prefix(q) else {
                rest = &rest[pos + needle.len()..];
                continue;
            };
            let hex: String = hexpart.chars().take(64).collect();
            if hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
                return Some(hex.to_lowercase());
            }
            rest = &rest[pos + needle.len()..];
        }
    }
    None
}

async fn spotify_text(app: &AppHandle, url: &str) -> Option<String> {
    let client = http_client(app);
    match client.get(url).send().await {
        Ok(resp) if resp.status().is_success() => resp.text().await.ok(),
        _ => None,
    }
}

fn spotify_cover_cache() -> &'static Mutex<HashMap<String, Option<String>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Library entries for radio, editorial and seed playlists carry no image;
/// Spotify's public oEmbed endpoint returns the cover the web player shows.
async fn spotify_oembed_cover(app: &AppHandle, playlist_id: &str) -> Option<String> {
    if playlist_id.is_empty() || playlist_id == SPOTIFY_LIKED_ID {
        return None;
    }
    if let Some(hit) = spotify_cover_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(playlist_id)
        .cloned()
    {
        return hit;
    }
    let url = format!("{SPOTIFY_WEB_PLAYER}/oembed?url=https%3A%2F%2Fopen.spotify.com%2Fplaylist%2F{playlist_id}");
    let cover = spotify_text(app, &url)
        .await
        .and_then(|body| serde_json::from_str::<Value>(&body).ok())
        .and_then(|v| v.get("thumbnail_url").and_then(|t| t.as_str()).map(|s| s.to_string()))
        .filter(|u| u.starts_with("https://"));
    if let Some(found) = &cover {
        spotify_cover_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(playlist_id.to_string(), Some(found.clone()));
    }
    cover
}

async fn read_web_player(app: &AppHandle) -> WebPlayerInfo {
    let html = spotify_text(app, &format!("{SPOTIFY_WEB_PLAYER}/")).await.unwrap_or_default();
    let mut client_version = String::new();
    if let Some(pos) = html.find("appServerConfig") {
        if let Some(gt) = html[pos..].find('>') {
            let start = pos + gt + 1;
            if let Some(end) = html[start..].find('<') {
                let b64 = &html[start..start + end];
                use base64::Engine;
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
                    if let Ok(cfg) = serde_json::from_slice::<Value>(&bytes) {
                        client_version = cfg
                            .get("clientVersion")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                    }
                }
            }
        }
    }
    // Bundle discovery: every "web-player." CDN mention and every script
    // src in the page HTML (absolute or root-relative), fetched and pooled;
    // the secret/hashes are then scanned out of the combined text. The old
    // single-regex extraction missed when the URL shape changed.
    let mut candidates: Vec<String> = Vec::new();
    {
        let mut rest = html.as_str();
        while let Some(pos) = rest.find("web-player.") {
            let tail = &rest[pos..];
            let end = tail
                .find(|c: char| c == '"' || c == '\'' || c == '<' || c == ' ' || c == '\\')
                .unwrap_or(tail.len());
            let cand = &tail[..end];
            if cand.ends_with(".js") {
                let url = format!("https://open.spotifycdn.com/cdn/build/web-player/{cand}");
                if !candidates.contains(&url) {
                    candidates.push(url);
                }
            }
            rest = &rest[pos + "web-player.".len()..];
        }
        for part in html.split("src=\"").skip(1) {
            if let Some(url) = part.split('"').next() {
                if url.contains(".js") {
                    let abs = if url.starts_with("http") {
                        url.to_string()
                    } else if let Some(rel) = url.strip_prefix('/') {
                        format!("{SPOTIFY_WEB_PLAYER}/{rel}")
                    } else {
                        continue;
                    };
                    if !candidates.contains(&abs) {
                        candidates.push(abs);
                    }
                }
            }
        }
    }
    let bundle_url = candidates.first().cloned();
    let mut bundle = String::new();
    for url in candidates.iter().take(8) {
        if let Some(text) = spotify_text(app, url).await {
            if !text.is_empty() {
                bundle.push_str(&text);
                bundle.push('\n');
                if bundle.len() > 9_000_000 {
                    break;
                }
            }
        }
    }
    // searchTracks lives in the search route chunk
    let mut search_chunk = String::new();
    if let Some(pos) = bundle.find(":\"xpui-routes-search\"") {
        let id_start = bundle[..pos].rfind(|c: char| !c.is_ascii_digit());
        if let Some(id_end) = id_start {
            let search_id = &bundle[id_end + 1..pos];
            if !search_id.is_empty() && search_id.chars().all(|c| c.is_ascii_digit()) {
                let marker = format!("{search_id}:\"");
                let mut rest = bundle.as_str();
                while let Some(mpos) = rest.find(&marker) {
                    let after = &rest[mpos + marker.len()..];
                    let part: String = after.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
                    if part.len() == 8 {
                        let url = format!("{SPOTIFY_CDN}xpui-routes-search.{part}.js");
                        if let Some(text) = spotify_text(app, &url).await {
                            if !text.is_empty() {
                                search_chunk = text;
                                break;
                            }
                        }
                    }
                    rest = &rest[mpos + marker.len()..];
                }
            }
        }
    }
    let secret = secrets_in(&bundle).into_iter().next();
    let known = spotify_hashes_known();
    let ops = [
        "libraryV3",
        "fetchPlaylist",
        "fetchLibraryTracks",
        "canvas",
        "searchTracks",
        "searchDesktop",
        "home",
        "getAlbum",
        "queryArtistOverview",
        "browseAll",
        "profileAttributes",
    ];
    let mut hashes = HashMap::new();
    let mut complete = secret.is_some() && !client_version.is_empty();
    for op in ops {
        match query_hash_in(&bundle, op).or_else(|| query_hash_in(&search_chunk, op)) {
            Some(h) => {
                hashes.insert(op.to_string(), h);
            }
            None => {
                complete = false;
                hashes.insert(op.to_string(), known.get(op).cloned().unwrap_or_default());
            }
        }
    }
    WebPlayerInfo {
        client_version: if client_version.is_empty() {
            "1.2.77.0".to_string()
        } else {
            client_version
        },
        secret_version: secret.as_ref().map(|s| s.0).unwrap_or(12),
        secret_codes: secret
            .map(|s| s.1)
            .unwrap_or_else(|| SPOTIFY_KNOWN_SECRET_CODES.to_vec()),
        hashes,
        complete,
        fetched_at_ms: now_ms(),
    }
}

async fn web_player(app: &AppHandle, force: bool) -> WebPlayerInfo {
    if !force {
        let cached = web_player_cache().lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(c) = cached {
            let ttl = if c.complete { 12 * 60 * 60 * 1000 } else { 30 * 60 * 1000 };
            if now_ms() - c.fetched_at_ms < ttl {
                return c;
            }
        }
    }
    let fresh = read_web_player(app).await;
    *web_player_cache().lock().unwrap_or_else(|e| e.into_inner()) = Some(fresh.clone());
    fresh
}

fn spotify_totp(codes: &[u32], epoch_ms: i64) -> String {
    let key: String = codes
        .iter()
        .enumerate()
        .map(|(i, c)| (*c ^ ((i % 33 + 9) as u32)).to_string())
        .collect::<Vec<_>>()
        .join("");
    let counter = (epoch_ms / 1000 / 30) as u64;
    let mut mac = Hmac::<Sha1>::new_from_slice(key.as_bytes()).expect("hmac key");
    mac.update(&counter.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let offset = (hash[19] & 0x0f) as usize;
    let binary = ((hash[offset] & 0x7f) as u32) << 24
        | (hash[offset + 1] as u32) << 16
        | (hash[offset + 2] as u32) << 8
        | (hash[offset + 3] as u32);
    format!("{:06}", binary % 1_000_000)
}

fn spotify_dc(app: &AppHandle) -> Option<String> {
    let header = load_session(app, "spotify-session.dat")?;
    cookie_value(&header, "sp_dc").filter(|v| !v.is_empty())
}

fn spotify_connected_pref(app: &AppHandle) -> bool {
    cfg_get(app)
        .get("spotify_connected")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

#[derive(Clone)]
struct SpotifyAccess {
    token: String,
    expires_at_ms: i64,
    client_id: Option<String>,
    sp_dc: String,
}

fn spotify_access_cache() -> &'static Mutex<Option<SpotifyAccess>> {
    static CACHE: OnceLock<Mutex<Option<SpotifyAccess>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn spotify_retry_after() -> &'static Mutex<i64> {
    static RETRY: OnceLock<Mutex<i64>> = OnceLock::new();
    RETRY.get_or_init(|| Mutex::new(0))
}

fn spotify_invalidate() {
    *spotify_access_cache().lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn sp_unauth(msg: &str) -> (String, String) {
    ("unauthenticated".to_string(), msg.to_string())
}

fn cached_spotify_access(dc: &str) -> Option<SpotifyAccess> {
    let cache = spotify_access_cache().lock().unwrap_or_else(|e| e.into_inner());
    let a = cache.as_ref()?;
    if a.sp_dc == dc && now_ms() < a.expires_at_ms - 30_000 {
        Some(a.clone())
    } else {
        None
    }
}

/// One token mint at a time: Home, Search and Browse-all all start together on
/// app launch and share the single minted token instead of racing each other.
fn spotify_mint_lock() -> &'static tokio::sync::Mutex<()> {
    static MINT: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    MINT.get_or_init(|| tokio::sync::Mutex::new(()))
}

async fn spotify_access_token(app: &AppHandle) -> Result<SpotifyAccess, (String, String)> {
    let dc = spotify_dc(app).ok_or_else(|| sp_unauth("Not signed in to Spotify in this window"))?;
    if !spotify_connected_pref(app) {
        return Err(sp_unauth("Spotify is disconnected"));
    }
    if let Some(a) = cached_spotify_access(&dc) {
        return Ok(a);
    }
    let _mint = spotify_mint_lock().lock().await;
    if let Some(a) = cached_spotify_access(&dc) {
        return Ok(a);
    }
    if now_ms() < *spotify_retry_after().lock().unwrap_or_else(|e| e.into_inner()) {
        return Err(sp_unauth("Spotify would not mint a token; trying again shortly"));
    }
    let client = http_client(app);
    for force in [false, true] {
        let player = web_player(app, force).await;
        let code = spotify_totp(&player.secret_codes, now_ms());
        let url = format!(
            "{SPOTIFY_WEB_PLAYER}/api/token?reason=init&productType=web-player&totp={code}&totpServer={code}&totpVer={}",
            player.secret_version
        );
        let resp = client
            .get(&url)
            .header("Cookie", format!("sp_dc={dc}"))
            .send()
            .await
            .map_err(|e| ("internal".to_string(), e.to_string()))?;
        let status = resp.status().as_u16();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if body.get("totpVerExpired").and_then(|v| v.as_str()).is_some() && !force {
            continue;
        }
        if status == 401 {
            return Err(sp_unauth("Your Spotify session has expired. Sign in again."));
        }
        if body.get("isAnonymous").and_then(|v| v.as_bool()) == Some(true) {
            return Err(sp_unauth("Not signed in to Spotify in this window"));
        }
        if let Some(token) = body.get("accessToken").and_then(|v| v.as_str()) {
            let access = SpotifyAccess {
                token: token.to_string(),
                expires_at_ms: body
                    .get("accessTokenExpirationTimestampMs")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(now_ms() + 3_600_000),
                client_id: body.get("clientId").and_then(|v| v.as_str()).map(|s| s.to_string()),
                sp_dc: dc.clone(),
            };
            *spotify_access_cache().lock().unwrap_or_else(|e| e.into_inner()) = Some(access.clone());
            return Ok(access);
        }
        if force {
            break;
        }
    }
    // A short cool-down only: a transient miss (or a TOTP version rollover)
    // should clear on the next Try Again instead of locking Spotify out for a minute.
    *spotify_retry_after().lock().unwrap_or_else(|e| e.into_inner()) = now_ms() + 5_000;
    Err(("internal".to_string(), "Spotify would not mint a token".to_string()))
}

fn spotify_client_token_cache() -> &'static Mutex<Option<(String, i64)>> {
    static CACHE: OnceLock<Mutex<Option<(String, i64)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn spotify_device_id(app: &AppHandle) -> String {
    let cfg = cfg_get(app);
    if let Some(id) = cfg.get("spotify_device_id").and_then(|v| v.as_str()) {
        if !id.is_empty() {
            return id.to_string();
        }
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let id = format!("{nanos:032x}", nanos = nanos ^ ((std::process::id() as u128) << 64));
    let id: String = id.chars().take(32).collect();
    cfg_set(app, "spotify_device_id", Value::String(id.clone()));
    id
}

async fn spotify_client_token(app: &AppHandle, bearer: &SpotifyAccess) -> Option<String> {
    {
        let cache = spotify_client_token_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((t, exp)) = cache.as_ref() {
            if now_ms() < *exp - 30_000 {
                return Some(t.clone());
            }
        }
    }
    let client_id = bearer.client_id.clone()?;
    let player = web_player(app, false).await;
    let device_id = spotify_device_id(app);
    let ua_os = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    let client = http_client(app);
    let resp = client
        .post(SPOTIFY_CLIENT_TOKEN)
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .body(
            json!({
                "client_data": {
                    "client_version": player.client_version,
                    "client_id": client_id,
                    "js_sdk_data": {
                        "device_brand": "unknown",
                        "device_model": "unknown",
                        "os": ua_os,
                        "os_version": "unknown",
                        "device_id": device_id,
                        "device_type": "computer",
                    },
                },
            })
            .to_string(),
        )
        .send()
        .await
        .ok()?;
    let body: Value = resp.json().await.ok()?;
    if body.get("response_type").and_then(|v| v.as_str()) != Some("RESPONSE_GRANTED_TOKEN_RESPONSE") {
        return None;
    }
    let token = body.pointer("/granted_token/token").and_then(|v| v.as_str())?.to_string();
    let expires = now_ms()
        + body
            .pointer("/granted_token/expires_after_seconds")
            .and_then(|v| v.as_i64())
            .unwrap_or(3600)
            * 1000;
    *spotify_client_token_cache().lock().unwrap_or_else(|e| e.into_inner()) =
        Some((token.clone(), expires));
    Some(token)
}

async fn spotify_gql(
    app: &AppHandle,
    operation: &str,
    variables: Value,
) -> Result<Value, (String, String)> {
    spotify_gql_inner(app, operation, variables, false).await
}

async fn spotify_gql_inner(
    app: &AppHandle,
    operation: &str,
    variables: Value,
    retried: bool,
) -> Result<Value, (String, String)> {
    let bearer = spotify_access_token(app).await?;
    let player = web_player(app, false).await;
    let hash = player
        .hashes
        .get(operation)
        .cloned()
        .unwrap_or_else(|| spotify_hashes_known().get(operation).cloned().unwrap_or_default());
    let client_tok = spotify_client_token(app, &bearer).await;
    let client = http_client(app);
    let mut req = client
        .post(SPOTIFY_PATHFINDER)
        .header("Authorization", format!("Bearer {}", bearer.token))
        .header("Accept", "application/json")
        .header("Content-Type", "application/json;charset=UTF-8")
        .header("App-Platform", "WebPlayer")
        .body(
            json!({
                "variables": variables,
                "operationName": operation,
                "extensions": {"persistedQuery": {"version": 1, "sha256Hash": hash}},
            })
            .to_string(),
        );
    if let Some(t) = client_tok {
        req = req.header("Client-Token", t);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| ("internal".to_string(), e.to_string()))?;
    let status = resp.status().as_u16();
    if status == 401 && !retried {
        spotify_invalidate();
        return Box::pin(spotify_gql_inner(app, operation, variables, true)).await;
    }
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    let errors: Vec<String> = body
        .get("errors")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|e| e.get("message").and_then(|m| m.as_str()).map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if errors.iter().any(|m| m.to_lowercase().contains("persistedquerynotfound")) && !retried {
        let _ = web_player(app, true).await;
        return Box::pin(spotify_gql_inner(app, operation, variables, true)).await;
    }
    if !(200..300).contains(&status) {
        return Err(("internal".to_string(), format!("Spotify {operation} failed ({status})")));
    }
    if body.is_null() {
        return Err(("internal".to_string(), format!("Spotify {operation} answered with something other than JSON")));
    }
    if !errors.is_empty() && body.get("data").is_none() {
        return Err(("internal".to_string(), errors.join("; ")));
    }
    Ok(body)
}

// ---- parsing (SpotifyLibrary.kt ports) -------------------------------------

fn jobj(v: Option<&Value>) -> Option<&Map<String, Value>> {
    v.and_then(|x| x.as_object())
}

fn jpath<'a>(root: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let mut cur = root;
    for k in keys {
        cur = cur.as_object()?.get(*k)?;
    }
    Some(cur)
}

fn jstr(v: Option<&Value>) -> Option<String> {
    v.and_then(|x| x.as_str()).map(|s| s.to_string())
}

fn jnum(v: Option<&Value>) -> Option<i64> {
    v.and_then(|x| x.as_i64())
}

fn img_largest(sources: Option<&Value>) -> Option<String> {
    let list = sources.and_then(|s| s.as_array())?;
    let mut best: Option<(i64, &str)> = None;
    for s in list {
        if let (Some(url), Some(w)) = (
            s.get("url").and_then(|u| u.as_str()),
            s.get("width").and_then(|w| w.as_i64()),
        ) {
            if best.map(|(bw, _)| w >= bw).unwrap_or(true) {
                best = Some((w, url));
            }
        }
    }
    best.map(|(_, u)| u.to_string())
}

fn img_sized(sources: Option<&Value>, min: i64) -> Option<String> {
    let list = sources.and_then(|s| s.as_array())?;
    let mut entries: Vec<(i64, &str)> = list
        .iter()
        .filter_map(|s| {
            Some((
                s.get("width").and_then(|w| w.as_i64()).unwrap_or(0),
                s.get("url").and_then(|u| u.as_str())?,
            ))
        })
        .collect();
    entries.sort_by_key(|e| e.0);
    let pick = entries.iter().find(|e| e.0 >= min).or_else(|| entries.last());
    pick.map(|e| e.1.to_string())
}

fn spotify_artists_of(data: &Value) -> String {
    jpath(data, &["artists", "items"])
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|a| jpath(a, &["profile", "name"]).and_then(|n| n.as_str()))
                .filter(|n| !n.trim().is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

fn spotify_track_of(data: &Value, uri: Option<&str>) -> Option<Value> {
    let title = jstr(jpath(data, &["name"]))?;
    if title.trim().is_empty() {
        return None;
    }
    let uri = uri?;
    let album = jpath(data, &["albumOfTrack"]);
    Some(json!({
        "id": uri.rsplit(':').next().unwrap_or(uri),
        "title": title.trim(),
        "artist": spotify_artists_of(data),
        "album": album.and_then(|a| jstr(jpath(a, &["name"]))),
        "durationMs": jnum(jpath(data, &["trackDuration", "totalMilliseconds"]))
            .or_else(|| jnum(jpath(data, &["duration", "totalMilliseconds"])))
            .unwrap_or(0),
        "imageUrl": album.and_then(|a| img_sized(jpath(a, &["coverArt", "sources"]), 300)),
    }))
}

fn sp_internal(msg: &str) -> (String, String) {
    ("internal".to_string(), msg.to_string())
}

fn parse_playlist_page(root: &Value) -> Result<Value, (String, String)> {
    let library = jpath(root, &["data", "me", "libraryV3"])
        .and_then(|v| v.as_object())
        .ok_or_else(|| sp_internal("Spotify library response was empty"))?;
    let raw = library
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut items = Vec::new();
    for entry in &raw {
        let wrapper = match jpath(entry, &["item"]) {
            Some(w) => w,
            None => continue,
        };
        let typename = jstr(jpath(wrapper, &["__typename"])).unwrap_or_default();
        if !typename.to_lowercase().contains("playlist") {
            continue;
        }
        let Some(data) = wrapper.get("data") else { continue };
        if jstr(jpath(data, &["__typename"])).as_deref() != Some("Playlist") {
            continue;
        }
        let (Some(uri), Some(name)) = (jstr(jpath(wrapper, &["_uri"])), jstr(jpath(data, &["name"]))) else {
            continue;
        };
        if name.trim().is_empty() {
            continue;
        }
        items.push(json!({
            "id": uri.rsplit(':').next().unwrap_or(&uri).to_string(),
            "name": name,
            "owner": jpath(data, &["ownerV2", "data", "name"]).and_then(|v| v.as_str()).map(|s| s.to_string()),
            "imageUrl": jpath(data, &["images", "items"])
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|first| img_largest(jpath(first, &["sources"]))),
        }));
    }
    Ok(json!({
        "items": items,
        "total": library.get("totalCount").and_then(|v| v.as_i64()).unwrap_or(raw.len() as i64),
        "raw": raw.len(),
    }))
}

fn parse_track_page(root: &Value) -> Result<Value, (String, String)> {
    let content = jpath(root, &["data", "playlistV2", "content"])
        .and_then(|v| v.as_object())
        .ok_or_else(|| sp_internal("Spotify playlist response was empty"))?;
    let raw = content
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut items = Vec::new();
    for entry in &raw {
        let data = jpath(entry, &["itemV2", "data"]);
        if let Some(data) = data {
            let uri = jstr(jpath(entry, &["itemV2", "data", "uri"]))
                .or_else(|| jstr(jpath(data, &["uri"])));
            if let Some(track) = spotify_track_of(data, uri.as_deref()) {
                items.push(track);
            }
        }
    }
    Ok(json!({
        "items": items,
        "total": content.get("totalCount").and_then(|v| v.as_i64()).unwrap_or(raw.len() as i64),
        "raw": raw.len(),
    }))
}

fn parse_liked_page(root: &Value) -> Result<Value, (String, String)> {
    let tracks = jpath(root, &["data", "me", "library", "tracks"])
        .and_then(|v| v.as_object())
        .ok_or_else(|| sp_internal("Spotify liked songs response was empty"))?;
    let raw = tracks
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut items = Vec::new();
    for entry in &raw {
        let wrapper = jpath(entry, &["track"]);
        let data = wrapper.and_then(|w| jpath(w, &["data"]));
        if let (Some(wrapper), Some(data)) = (wrapper, data) {
            let uri = jstr(jpath(wrapper, &["_uri"])).or_else(|| jstr(jpath(data, &["uri"])));
            if let Some(track) = spotify_track_of(data, uri.as_deref()) {
                items.push(track);
            }
        }
    }
    Ok(json!({
        "items": items,
        "total": tracks.get("totalCount").and_then(|v| v.as_i64()).unwrap_or(raw.len() as i64),
        "raw": raw.len(),
    }))
}

fn parse_search_tracks(root: &Value) -> Value {
    let items = jpath(root, &["data", "searchV2", "tracksV2", "items"])
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for entry in &items {
        if let Some(data) = jpath(entry, &["item", "data"]) {
            let uri = jstr(jpath(data, &["uri"]));
            if let Some(track) = spotify_track_of(data, uri.as_deref()) {
                out.push(track);
            }
        }
    }
    Value::Array(out)
}

fn parse_canvas(root: &Value) -> Option<String> {
    let url = jstr(jpath(root, &["data", "trackUnion", "canvas", "url"]))?;
    let lower = url.to_lowercase();
    if url.starts_with("https://") && (lower.contains(".mp4?") || lower.contains(".mp4#") || lower.ends_with(".mp4")) {
        Some(url)
    } else {
        None
    }
}

// ---- bridge surface ---------------------------------------------------------

pub async fn spotify_auth_state(app: &AppHandle, refresh: bool) -> Value {
    let signed_in_cookie = spotify_dc(app).is_some();
    let connected = spotify_connected_pref(app);
    let mut base = json!({
        "browserSignedIn": signed_in_cookie,
        "connected": connected,
        "signedIn": false,
        "user": Value::Null,
        "problem": Value::Null,
    });
    if !signed_in_cookie || !connected {
        return base;
    }
    if refresh {
        spotify_invalidate();
        cfg_set(app, "spotify_profile_name", Value::Null);
    }
    let cfg = cfg_get(app);
    if let Some(name) = cfg.get("spotify_profile_name").and_then(|v| v.as_str()) {
        if !name.is_empty() {
            base["signedIn"] = json!(true);
            base["user"] = json!({
                "name": name,
                "avatarUrl": cfg.get("spotify_profile_avatar").cloned().unwrap_or(Value::Null),
            });
            return base;
        }
    }
    match spotify_gql(app, "profileAttributes", json!({})).await {
        Ok(root) => {
            let profile = jpath(&root, &["data", "me", "profile"]);
            let name = profile
                .and_then(|p| jstr(jpath(p, &["name"])).or_else(|| jstr(jpath(p, &["username"]))))
                .unwrap_or_else(|| "Spotify".to_string());
            let avatar = profile.and_then(|p| img_sized(jpath(p, &["avatar", "sources"]), 64));
            cfg_set(app, "spotify_profile_name", Value::String(name.clone()));
            cfg_set(
                app,
                "spotify_profile_avatar",
                avatar.clone().map(Value::String).unwrap_or(Value::Null),
            );
            base["signedIn"] = json!(true);
            base["user"] = json!({ "name": name, "avatarUrl": avatar });
            base
        }
        Err((code, msg)) => {
            base["problem"] = json!(msg);
            base
        }
    }
}

pub async fn spotify_set_connected(app: &AppHandle, connected: bool) -> Value {
    cfg_set(app, "spotify_connected", Value::Bool(connected));
    spotify_invalidate();
    *spotify_retry_after().lock().unwrap_or_else(|e| e.into_inner()) = 0;
    cfg_set(app, "spotify_profile_name", Value::Null);
    spotify_auth_state(app, false).await
}

/// Full Spotify sign-out: forget the stored `sp_dc` session, the cached
/// profile and Spotify's cookies in the shared WebView2 profile, so the next
/// sign-in genuinely asks for an account instead of reusing the old one.
pub async fn spotify_sign_out(app: &AppHandle) -> Value {
    if let Some(win) = app.get_webview_window("spotify-login") {
        let _ = win.close();
    }
    crate::clear_session(app, "spotify-session.dat");
    crate::clear_webview_cookies(app, &["spotify", "spotifycdn", "scdn"]);
    let path = store_path(app, "config.json");
    let mut cfg = read_json_file(&path);
    if let Some(o) = cfg.as_object_mut() {
        o.insert("spotify_connected".into(), Value::Bool(true));
        o.remove("spotify_profile_name");
        o.remove("spotify_profile_avatar");
    }
    write_json_file(&path, &cfg);
    spotify_invalidate();
    *spotify_retry_after().lock().unwrap_or_else(|e| e.into_inner()) = 0;
    let state = spotify_auth_state(app, false).await;
    let _ = app.emit(
        "bridge-event",
        json!({ "event": "spotify.authState", "data": state }),
    );
    state
}

pub fn spotify_sign_in_start(app: AppHandle) {
    tokio::spawn(async move {
        let _ = spotify_signin_window(app).await;
    });
}

pub async fn spotify_signin_window(app: AppHandle) -> bool {
    if open_login_window(
        app.clone(),
        "spotify-login",
        "https://accounts.spotify.com/login?continue=https%3A%2F%2Fopen.spotify.com%2F",
        "Sign in to Spotify",
    )
    .is_err()
    {
        return false;
    }
    for _ in 0..80 {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let Some(win) = app.get_webview_window("spotify-login") else { break };
        let wv: &tauri::Webview = win.as_ref();
        if let Ok(cookies) = wv.cookies() {
            let header = crate::headers_to_cookie_header(&cookies);
            if cookie_value(&header, "sp_dc").is_some() {
                save_session(&app, "spotify-session.dat", &header);
                spotify_invalidate();
                let state = spotify_auth_state(&app, false).await;
                let _ = app.emit(
                    "bridge-event",
                    json!({ "event": "spotify.authState", "data": state }),
                );
                if let Some(win) = app.get_webview_window("spotify-login") {
                    let _ = win.close();
                }
                return true;
            }
        }
    }
    false
}

use tauri::Manager;

pub async fn spotify_playlists(app: &AppHandle, offset: i64) -> Result<Value, (String, String)> {
    let root = spotify_gql(
        app,
        "libraryV3",
        json!({
            "filters": ["Playlists"],
            "order": null,
            "textFilter": "",
            "features": ["LIKED_SONGS", "YOUR_EPISODES_V2", "PRERELEASES", "EVENTS"],
            "limit": 50,
            "offset": offset,
            "flatten": true,
            "expandedFolders": [],
            "folderUri": null,
            "includeFoldersWhenFlattening": false,
        }),
    )
    .await?;
    let mut page = parse_playlist_page(&root)?;
    if let Some(items) = page.get_mut("items").and_then(|v| v.as_array_mut()) {
        let missing: Vec<(usize, String)> = items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let has_image = item.get("imageUrl").map(|v| !v.is_null()).unwrap_or(false);
                if has_image {
                    return None;
                }
                item.get("id")
                    .and_then(|v| v.as_str())
                    .map(|id| (i, id.to_string()))
            })
            .collect();
        if !missing.is_empty() {
            let covers = futures_util::future::join_all(
                missing.iter().map(|(_, id)| spotify_oembed_cover(app, id)),
            )
            .await;
            for ((i, _), cover) in missing.into_iter().zip(covers) {
                if let Some(url) = cover {
                    if let Some(obj) = items[i].as_object_mut() {
                        obj.insert("imageUrl".into(), Value::String(url));
                    }
                }
            }
        }
    }
    if offset == 0 {
        if let Some(items) = page.get_mut("items").and_then(|v| v.as_array_mut()) {
            items.insert(
                0,
                json!({ "id": SPOTIFY_LIKED_ID, "name": "Liked Songs", "owner": null, "imageUrl": SPOTIFY_LIKED_COVER }),
            );
        }
    }
    Ok(page)
}

pub async fn spotify_tracks(
    app: &AppHandle,
    playlist_id: &str,
    offset: i64,
) -> Result<Value, (String, String)> {
    if playlist_id == SPOTIFY_LIKED_ID {
        let root = spotify_gql(app, "fetchLibraryTracks", json!({ "offset": offset, "limit": 100 })).await?;
        return parse_liked_page(&root);
    }
    let root = spotify_gql(
        app,
        "fetchPlaylist",
        json!({ "uri": format!("spotify:playlist:{playlist_id}"), "offset": offset, "limit": 100, "enableWatchFeedEntrypoint": false }),
    )
    .await?;
    parse_track_page(&root)
}

pub async fn spotify_playlist_info(app: &AppHandle, playlist_id: &str) -> Result<Value, (String, String)> {
    if playlist_id == SPOTIFY_LIKED_ID {
        let root = spotify_gql(app, "fetchLibraryTracks", json!({ "offset": 0, "limit": 1 })).await?;
        let page = parse_liked_page(&root)?;
        return Ok(json!({
            "name": "Liked Songs",
            "owner": null,
            "imageUrl": SPOTIFY_LIKED_COVER,
            "total": page.get("total").cloned().unwrap_or(json!(0)),
        }));
    }
    let root = spotify_gql(
        app,
        "fetchPlaylist",
        json!({ "uri": format!("spotify:playlist:{playlist_id}"), "offset": 0, "limit": 1, "enableWatchFeedEntrypoint": false }),
    )
    .await?;
    let playlist = jpath(&root, &["data", "playlistV2"]);
    let image = playlist.and_then(|p| {
        jpath(p, &["images", "items"])
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|first| img_largest(jpath(first, &["sources"])))
    });
    let image_url = match image {
        Some(url) => Some(url),
        None => spotify_oembed_cover(app, playlist_id).await,
    };
    Ok(json!({
        "name": playlist.and_then(|p| jstr(jpath(p, &["name"]))).unwrap_or_else(|| "Playlist".to_string()),
        "owner": playlist.and_then(|p| jpath(p, &["ownerV2", "data", "name"])).and_then(|v| v.as_str()).map(|s| s.to_string()),
        "imageUrl": image_url,
        "total": playlist.and_then(|p| jnum(jpath(p, &["content", "totalCount"]))).unwrap_or(0),
    }))
}

pub async fn spotify_search_tracks(app: &AppHandle, query: &str) -> Result<Value, (String, String)> {
    let root = spotify_gql(
        app,
        "searchTracks",
        json!({
            "searchTerm": query,
            "offset": 0,
            "limit": 10,
            "numberOfTopResults": 5,
            "includeAudiobooks": false,
            "includePreReleases": false,
            "includeAuthors": false,
        }),
    )
    .await?;
    Ok(parse_search_tracks(&root))
}

// ---- Home / search / album / artist / browse (Spotify web-player surface) ----

fn spotify_uri_id(uri: &str) -> String {
    uri.rsplit(':').next().unwrap_or(uri).to_string()
}

/// One album/playlist/artist/track card, whichever wrapper Spotify put around it.
fn spotify_wrapper_item(wrapper: &Value) -> Option<Value> {
    let typename = jstr(jpath(wrapper, &["__typename"]))?;
    let data = wrapper.get("data")?;
    let uri = jstr(jpath(data, &["uri"])).or_else(|| jstr(jpath(wrapper, &["uri"])));
    let uri = uri?;
    let lower = typename.to_lowercase();
    if lower.starts_with("playlist") {
        let name = jstr(jpath(data, &["name"]))?.trim().to_string();
        if name.is_empty() {
            return None;
        }
        let image = jpath(data, &["images", "items"])
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|first| img_sized(jpath(first, &["sources"]), 300));
        let owner = jstr(jpath(data, &["ownerV2", "data", "name"]));
        Some(json!({
            "kind": "playlist",
            "id": spotify_uri_id(&uri),
            "uri": uri,
            "name": name,
            "subtitle": owner,
            "imageUrl": image,
            "track": Value::Null,
        }))
    } else if lower.starts_with("album") {
        let name = jstr(jpath(data, &["name"]))?.trim().to_string();
        if name.is_empty() {
            return None;
        }
        Some(json!({
            "kind": "album",
            "id": spotify_uri_id(&uri),
            "uri": uri,
            "name": name,
            "subtitle": spotify_artists_of(data),
            "imageUrl": img_sized(jpath(data, &["coverArt", "sources"]), 300),
            "track": Value::Null,
        }))
    } else if lower.starts_with("artist") {
        let name = jstr(jpath(data, &["profile", "name"]))?.trim().to_string();
        if name.is_empty() {
            return None;
        }
        let image = img_sized(jpath(data, &["visuals", "avatarImage", "sources"]), 300)
            .or_else(|| img_sized(jpath(data, &["visualIdentity", "squareCoverImage", "sources"]), 300));
        Some(json!({
            "kind": "artist",
            "id": spotify_uri_id(&uri),
            "uri": uri,
            "name": name,
            "subtitle": "Artist",
            "imageUrl": image,
            "track": Value::Null,
        }))
    } else if lower.starts_with("track") {
        let track = spotify_track_of(data, Some(&uri))?;
        Some(json!({
            "kind": "track",
            "id": track.get("id").cloned().unwrap_or(Value::Null),
            "uri": uri,
            "name": track.get("title").cloned().unwrap_or(Value::Null),
            "subtitle": track.get("artist").cloned().unwrap_or(Value::Null),
            "imageUrl": track.get("imageUrl").cloned().unwrap_or(Value::Null),
            "track": track,
        }))
    } else {
        None
    }
}

fn spotify_wrapper_of(entry: &Value) -> Option<&Value> {
    if let Some(item) = entry.get("item") {
        if item.get("data").is_some() {
            return Some(item);
        }
    }
    if entry.get("data").is_some() {
        return Some(entry);
    }
    None
}

fn parse_spotify_home(root: &Value) -> Value {
    let home = jpath(root, &["data", "home"]);
    let greeting = home
        .and_then(|h| jstr(jpath(h, &["greeting", "transformedLabel"])))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let raw_sections = jpath(root, &["data", "home", "sectionContainer", "sections", "items"])
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut sections = Vec::new();
    for section in &raw_sections {
        let Some(title) = jpath(section, &["data", "title", "transformedLabel"])
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let subtitle = jpath(section, &["data", "subtitle", "transformedLabel"])
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let raw_items = section
            .get("sectionItems")
            .and_then(|si| si.get("items"))
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut items = Vec::new();
        let mut track_count = 0usize;
        let mut artist_count = 0usize;
        for entry in &raw_items {
            let Some(content) = entry.get("content") else { continue };
            let Some(item) = spotify_wrapper_item(content) else { continue };
            match item.get("kind").and_then(|k| k.as_str()) {
                Some("track") => track_count += 1,
                Some("artist") => artist_count += 1,
                _ => {}
            }
            items.push(item);
        }
        if items.is_empty() {
            continue;
        }
        let layout = if track_count == items.len() {
            "tracks"
        } else if artist_count * 2 >= items.len() {
            "circle"
        } else {
            "square"
        };
        let total = section
            .get("sectionItems")
            .and_then(|si| si.get("totalCount"))
            .and_then(|v| v.as_i64())
            .unwrap_or(items.len() as i64);
        sections.push(json!({
            "title": title,
            "subtitle": subtitle,
            "layout": layout,
            "total": total,
            "items": items,
        }));
    }
    json!({ "greeting": greeting, "sections": sections })
}

fn parse_spotify_search(root: &Value) -> Value {
    let s = jpath(root, &["data", "searchV2"]);
    let mut top = Value::Null;
    if let Some(entries) = s
        .and_then(|v| jpath(v, &["topResultsV2", "itemsV2"]))
        .and_then(|v| v.as_array())
    {
        for entry in entries {
            let wrapper = entry.get("item").unwrap_or(entry);
            if let Some(item) = spotify_wrapper_item(wrapper) {
                let kind = item.get("kind").and_then(|k| k.as_str()).unwrap_or("");
                if matches!(kind, "track" | "artist" | "album" | "playlist") {
                    top = item;
                    break;
                }
            }
        }
    }
    let collect = |keys: &[&str]| -> Vec<Value> {
        let Some(entries) = s.and_then(|v| jpath(v, keys)).and_then(|v| v.get("items")).and_then(|v| v.as_array()) else {
            return Vec::new();
        };
        entries
            .iter()
            .filter_map(|entry| spotify_wrapper_of(entry).and_then(spotify_wrapper_item))
            .collect()
    };
    let tracks: Vec<Value> = s
        .and_then(|v| jpath(v, &["tracksV2", "items"]))
        .and_then(|v| v.as_array())
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    let data = jpath(entry, &["item", "data"])?;
                    let uri = jstr(jpath(entry, &["item", "data", "uri"]))?;
                    spotify_track_of(data, Some(&uri))
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "top": top,
        "tracks": tracks,
        "artists": collect(&["artists"]),
        "albums": collect(&["albumsV2"]),
        "playlists": collect(&["playlists"]),
    })
}

pub async fn spotify_home(app: &AppHandle, time_zone: &str) -> Result<Value, (String, String)> {
    let tz = if time_zone.trim().is_empty() { "UTC" } else { time_zone.trim() };
    let root = spotify_gql(
        app,
        "home",
        json!({
            "includeHomeChapterVideoCards": false,
            "homeEndUserIntegration": "INTEGRATION_WEB_PLAYER",
            "timeZone": tz,
            "sp_t": "",
            "facet": "music-chip",
            "sectionItemsLimit": 10,
            "includeEpisodeContentRatingsV2": false,
        }),
    )
    .await?;
    Ok(parse_spotify_home(&root))
}

pub async fn spotify_search(app: &AppHandle, query: &str) -> Result<Value, (String, String)> {
    let root = spotify_gql(
        app,
        "searchDesktop",
        json!({
            "searchTerm": query,
            "offset": 0,
            "limit": 10,
            "numberOfTopResults": 5,
            "includeAudiobooks": false,
            "includePreReleases": false,
            "includeAuthors": false,
            "includeAlbumPreReleases": false,
            "includeArtistHasConcertsField": false,
            "includeLocalConcertsField": false,
            "includeEpisodeContentRatingsV2": false,
        }),
    )
    .await?;
    Ok(parse_spotify_search(&root))
}

fn album_release_item(data: &Value, artist: &str) -> Option<Value> {
    let name = jstr(jpath(data, &["name"]))?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let uri = jstr(jpath(data, &["uri"]))
        .or_else(|| jstr(jpath(data, &["id"])).map(|id| format!("spotify:album:{id}")))?;
    let year = jnum(jpath(data, &["date", "year"]));
    Some(json!({
        "kind": "album",
        "id": spotify_uri_id(&uri),
        "uri": uri,
        "name": name,
        "subtitle": if artist.is_empty() { Value::Null } else { json!(artist) },
        "imageUrl": img_sized(jpath(data, &["coverArt", "sources"]), 300),
        "track": Value::Null,
        "year": year,
    }))
}

pub async fn spotify_album(app: &AppHandle, album_id: &str) -> Result<Value, (String, String)> {
    let root = spotify_gql(
        app,
        "getAlbum",
        json!({ "uri": format!("spotify:album:{album_id}"), "locale": "", "offset": 0, "limit": 50 }),
    )
    .await?;
    let al = jpath(&root, &["data", "albumUnion"]).ok_or_else(|| sp_internal("Spotify album response was empty"))?;
    let name = jstr(jpath(al, &["name"])).unwrap_or_default();
    let cover = img_sized(jpath(al, &["coverArt", "sources"]), 640);
    let artist = spotify_artists_of(al);
    let year = jpath(al, &["date", "isoString"])
        .and_then(|v| v.as_str())
        .and_then(|s| s.get(0..4))
        .and_then(|s| s.parse::<i64>().ok())
        .or_else(|| jnum(jpath(al, &["date", "year"])));
    let album_type = jstr(jpath(al, &["type"])).or_else(|| jstr(jpath(al, &["albumType"])));
    let raw = jpath(al, &["tracksV2", "items"])
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut tracks = Vec::new();
    for entry in &raw {
        let Some(tr) = entry.get("track") else { continue };
        let Some(uri) = jstr(jpath(tr, &["uri"])) else { continue };
        let Some(title) = jstr(jpath(tr, &["name"])) else { continue };
        if title.trim().is_empty() {
            continue;
        }
        tracks.push(json!({
            "id": spotify_uri_id(&uri),
            "title": title.trim(),
            "artist": spotify_artists_of(tr),
            "album": name,
            "durationMs": jnum(jpath(tr, &["duration", "totalMilliseconds"])).unwrap_or(0),
            "imageUrl": cover,
        }));
    }
    let total = jnum(jpath(al, &["tracksV2", "totalCount"])).unwrap_or(raw.len() as i64);
    Ok(json!({
        "id": album_id,
        "name": name,
        "artist": artist,
        "albumType": album_type,
        "year": year,
        "imageUrl": cover,
        "total": total,
        "tracks": tracks,
    }))
}

pub async fn spotify_artist(app: &AppHandle, artist_id: &str) -> Result<Value, (String, String)> {
    let root = spotify_gql(
        app,
        "queryArtistOverview",
        json!({ "uri": format!("spotify:artist:{artist_id}"), "locale": "", "includePrerelease": true }),
    )
    .await?;
    let ar = jpath(&root, &["data", "artistUnion"]).ok_or_else(|| sp_internal("Spotify artist response was empty"))?;
    let name = jstr(jpath(ar, &["profile", "name"])).unwrap_or_default();
    let image = img_sized(jpath(ar, &["visuals", "avatarImage", "sources"]), 640);
    let top_raw = jpath(ar, &["discography", "topTracks", "items"])
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut top_tracks = Vec::new();
    for entry in &top_raw {
        let Some(tr) = entry.get("track") else { continue };
        let Some(uri) = jstr(jpath(tr, &["uri"])) else { continue };
        if let Some(track) = spotify_track_of(tr, Some(&uri)) {
            top_tracks.push(track);
        }
    }
    let mut releases: Vec<Value> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut push_release = |data: &Value, fallback_artist: &str, releases: &mut Vec<Value>| {
        let artist = {
            let a = spotify_artists_of(data);
            if a.is_empty() { fallback_artist.to_string() } else { a }
        };
        if let Some(item) = album_release_item(data, &artist) {
            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                if seen.insert(id.to_string()) {
                    releases.push(item);
                }
            }
        }
    };
    if let Some(pop) = jpath(ar, &["discography", "popularReleasesAlbums", "items"]).and_then(|v| v.as_array()) {
        for data in pop {
            push_release(data, &name, &mut releases);
        }
    }
    for key in ["albums", "singles"] {
        if let Some(groups) = jpath(ar, &["discography", key, "items"]).and_then(|v| v.as_array()) {
            for group in groups {
                if let Some(list) = jpath(group, &["releases", "items"]).and_then(|v| v.as_array()) {
                    for data in list {
                        push_release(data, &name, &mut releases);
                    }
                }
            }
        }
    }
    releases.truncate(30);
    Ok(json!({
        "id": artist_id,
        "name": name,
        "imageUrl": image,
        "topTracks": top_tracks,
        "releases": releases,
    }))
}

pub async fn spotify_browse_all(app: &AppHandle) -> Result<Value, (String, String)> {
    let root = spotify_gql(
        app,
        "browseAll",
        json!({
            "pagePagination": { "offset": 0, "limit": 10 },
            "sectionPagination": { "offset": 0, "limit": 99 },
            "browseEndUserIntegration": "INTEGRATION_WEB_PLAYER",
        }),
    )
    .await?;
    let sections = jpath(&root, &["data", "browseStart", "sections", "items"])
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for section in &sections {
        let raw_items = section
            .get("sectionItems")
            .and_then(|si| si.get("items"))
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        for entry in &raw_items {
            let Some(content) = entry.get("content") else { continue };
            let typename = jstr(jpath(content, &["__typename"])).unwrap_or_default().to_lowercase();
            if !typename.contains("browse") {
                continue;
            }
            let Some(card) = jpath(content, &["data", "data", "cardRepresentation"]) else { continue };
            let Some(title) = jstr(jpath(card, &["title", "transformedLabel"])) else { continue };
            let title = title.trim().to_string();
            if title.is_empty() || !seen.insert(title.to_lowercase()) {
                continue;
            }
            let uri = jstr(jpath(entry, &["uri"])).unwrap_or_default();
            let color = jstr(jpath(card, &["backgroundColor", "hex"]));
            let image = img_sized(jpath(card, &["artwork", "sources"]), 300);
            out.push(json!({
                "id": spotify_uri_id(&uri),
                "name": title,
                "imageUrl": image,
                "color": color,
            }));
        }
    }
    Ok(Value::Array(out))
}

pub async fn spotify_canvas(app: &AppHandle, track_id: &str) -> Result<Value, (String, String)> {
    let root = spotify_gql(app, "canvas", json!({ "trackUri": format!("spotify:track:{track_id}") })).await?;
    Ok(json!({ "url": parse_canvas(&root) }))
}

// keep data_dir referenced for future per-user files
#[allow(dead_code)]
fn _unused(_: &AppHandle) {
    let _ = data_dir;
}
