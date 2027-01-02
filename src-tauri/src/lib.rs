// RustChord (Tauri edition) backend.
//
// The frontend is the BitChord PC web app (TeamBitChord/BitChord-PC, GPL-3.0)
// running in WebView2; everything the Electron main process used to do —
// the bitchordDesktop bridge surface, the bitchord-bridge relay
// (yt/addon/lyrics HTTP proxying, auth state, Discord presence), settings /
// config / playback persistence and download file handling — is implemented
// here in Rust and exposed as Tauri commands. The init script injected into
// the webview (src/init.js) provides window.bitchordDesktop on top of them.
//
// Original app: BitChord by kushagrasinghx (https://github.com/kushagrasinghx/BitChord).
// This rebuild: J4ked3v.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{json, Map, Value};
use sha1::{Digest, Sha1};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

const INIT_JS: &str = include_str!("init.js");
mod connect;
mod exclusive;
mod rich;
mod scrobble;

const PARTY_SERVER_DEFAULT: &str = "https://bitchord-listen-together.onrender.com";

// ---------------------------------------------------------------------------
// small helpers

pub(crate) fn data_dir(app: &AppHandle) -> PathBuf {
    let d = app.path().app_data_dir().unwrap_or_else(|_| PathBuf::from("."));
    let _ = fs::create_dir_all(&d);
    d
}

pub(crate) fn read_json_file(path: &Path) -> Value {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| Value::Object(Map::new()))
}

pub(crate) fn write_json_file(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, serde_json::to_string_pretty(value).unwrap_or_default());
}

fn merge_into(target: &mut Map<String, Value>, patch: &Map<String, Value>) {
    for (k, v) in patch {
        target.insert(k.clone(), v.clone());
    }
}

fn music_root(app: &AppHandle) -> PathBuf {
    app.path()
        .audio_dir()
        .unwrap_or_else(|_| data_dir(app))
        .join("BitChord")
}

fn clean_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '_' } else { c })
        .collect::<String>()
        .trim()
        .trim_end_matches('.')
        .to_string()
}

// ---------------------------------------------------------------------------
// DPAPI session storage (same scheme as the WinUI build: session.dat)

#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
    };

    const UI_FORBIDDEN: u32 = 0x01;

    unsafe fn blob_from(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: bytes.len() as u32,
            pbData: bytes.as_ptr() as *mut u8,
        }
    }

    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        unsafe {
            let mut input = blob_from(data);
            let mut out: CRYPT_INTEGER_BLOB = std::mem::zeroed();
            if CryptProtectData(
                &mut input,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                UI_FORBIDDEN,
                &mut out,
            ) == 0
            {
                return None;
            }
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            Some(v)
        }
    }

    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        unsafe {
            let mut input = blob_from(data);
            let mut out: CRYPT_INTEGER_BLOB = std::mem::zeroed();
            if CryptUnprotectData(
                &mut input,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                UI_FORBIDDEN,
                &mut out,
            ) == 0
            {
                return None;
            }
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            Some(v)
        }
    }
}

pub(crate) fn save_session(app: &AppHandle, file: &str, cookie_header: &str) {
    #[cfg(windows)]
    if let Some(enc) = dpapi::protect(cookie_header.as_bytes()) {
        let _ = fs::write(data_dir(app).join(file), enc);
    }
}

pub(crate) fn load_session(app: &AppHandle, file: &str) -> Option<String> {
    #[cfg(windows)]
    {
        let enc = fs::read(data_dir(app).join(file)).ok()?;
        let plain = dpapi::unprotect(&enc)?;
        return String::from_utf8(plain).ok();
    }
    #[allow(unreachable_code)]
    None
}

pub(crate) fn clear_session(app: &AppHandle, file: &str) {
    let _ = fs::remove_file(data_dir(app).join(file));
}

/// Forget a signed-out service in the embedded browser as well: its login
/// window shares the main WebView2 profile, so its cookies have to go too or
/// the next sign-in would silently pick the old account back up. `sites`
/// are domain labels ("google" covers google.com, google.com.vn and
/// accounts.google.com alike).
///
/// Uses WebView2's own cookie manager rather than Tauri's `delete_cookie`:
/// the `cookie` crate strips the leading dot from `Domain`, so Tauri rebuilds
/// `.google.com` cookies as host-only `google.com` ones and `DeleteCookie`
/// silently fails to match them. The COM cookie list still carries the real
/// domain, so deleting those exact objects removes both regular and
/// partitioned cookies.
#[cfg(windows)]
pub(crate) fn clear_webview_cookies(app: &AppHandle, sites: &[&str]) {
    use std::sync::mpsc;
    use std::time::Duration;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_2, ICoreWebView2Cookie, ICoreWebView2CookieList, ICoreWebView2GetCookiesCompletedHandler,
    };
    use webview2_com::GetCookiesCompletedHandler;
    use windows_core::{Interface, PCWSTR, PWSTR};

    let Some(win) = app.get_webview_window("main") else { return };
    let wv: &tauri::Webview = win.as_ref();
    let sites: Vec<String> = sites.iter().map(|s| s.to_ascii_lowercase()).collect();
    let (tx, rx) = mpsc::channel::<usize>();

    let dispatched = wv.with_webview(move |platform| {
        let done = tx.clone();
        unsafe {
            let started = (|| -> windows_core::Result<()> {
                let core = platform.controller().CoreWebView2()?;
                let core2: ICoreWebView2_2 = core.cast()?;
                let manager = core2.CookieManager()?;
                let manager_for_cb = manager.clone();
                let sites_for_cb = sites.clone();
                let done_for_cb = done.clone();
                let handler: ICoreWebView2GetCookiesCompletedHandler =
                    GetCookiesCompletedHandler::create(Box::new(
                        move |error_code: windows_core::Result<()>,
                              cookies: Option<ICoreWebView2CookieList>|
                              -> windows_core::Result<()> {
                            let mut removed = 0usize;
                            if error_code.is_ok() {
                                if let Some(list) = cookies {
                                    let mut count = 0u32;
                                    if list.Count(&mut count).is_ok() {
                                        for i in 0..count {
                                            if let Ok(cookie) = list.GetValueAtIndex(i) {
                                                if cookie_matches_sites(&cookie, &sites_for_cb)
                                                    && manager_for_cb.DeleteCookie(&cookie).is_ok()
                                                {
                                                    removed += 1;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            let _ = done_for_cb.send(removed);
                            Ok(())
                        },
                    ));
                manager.GetCookies(PCWSTR::null(), &handler)?;
                Ok(())
            })();
            if started.is_err() {
                let _ = done.send(0);
            }
        }
    });
    if dispatched.is_ok() {
        let _ = rx.recv_timeout(Duration::from_secs(10));
    }

    unsafe fn cookie_matches_sites(cookie: &ICoreWebView2Cookie, sites: &[String]) -> bool {
        let mut raw = PWSTR::null();
        if cookie.Domain(&mut raw).is_err() || raw.is_null() {
            return false;
        }
        let mut len = 0usize;
        while *raw.0.add(len) != 0 {
            len += 1;
        }
        let domain = String::from_utf16_lossy(std::slice::from_raw_parts(raw.0, len)).to_ascii_lowercase();
        domain
            .trim_start_matches('.')
            .split('.')
            .any(|part| sites.iter().any(|site| part.eq_ignore_ascii_case(site)))
    }
}

#[cfg(not(windows))]
pub(crate) fn clear_webview_cookies(_app: &AppHandle, _sites: &[&str]) {}

pub(crate) fn cookie_value(header: &str, name: &str) -> Option<String> {
    for part in header.split(';') {
        let mut kv = part.trim().splitn(2, '=');
        if let (Some(k), Some(v)) = (kv.next(), kv.next()) {
            if k.trim().eq_ignore_ascii_case(name) {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

fn sapisidhash(sapisid: &str, origin: &str) -> String {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let raw = format!("{ts} {sapisid} {origin}");
    let mut h = Sha1::new();
    h.update(raw.as_bytes());
    format!("{ts}_{:x}", h.finalize())
}

// ---------------------------------------------------------------------------
// stores: desktop settings / config / playback (JSON files in app data)

pub(crate) fn store_path(app: &AppHandle, name: &str) -> PathBuf {
    data_dir(app).join(name)
}

#[tauri::command]
fn desktop_settings_get(app: AppHandle) -> Value {
    let mut v = read_json_file(&store_path(&app, "desktop-settings.json"));
    if v.as_object().map(|o| o.is_empty()).unwrap_or(true) {
        v = json!({ "closeToTray": false, "bitPerfectAudio": false, "bitPerfectDeviceId": null, "bitPerfectAutoExternalOnly": true });
    }
    v
}

#[tauri::command]
fn desktop_settings_set(app: AppHandle, change: Value) -> Value {
    let path = store_path(&app, "desktop-settings.json");
    let mut cur = read_json_file(&path);
    if let (Some(obj), Some(patch)) = (cur.as_object_mut(), change.as_object()) {
        merge_into(obj, patch);
    }
    write_json_file(&path, &cur);
    cur
}

#[tauri::command]
fn config_get(app: AppHandle) -> Value {
    read_json_file(&store_path(&app, "config.json"))
}

#[tauri::command]
fn config_set(app: AppHandle, patch: Value) -> Value {
    let path = store_path(&app, "config.json");
    let mut cur = read_json_file(&path);
    if let (Some(obj), Some(p)) = (cur.as_object_mut(), patch.as_object()) {
        merge_into(obj, p);
    }
    write_json_file(&path, &cur);
    cur
}

#[tauri::command]
fn paths_root(app: AppHandle) -> String {
    data_dir(&app).to_string_lossy().into_owned()
}

#[tauri::command]
fn playback_get(app: AppHandle) -> Option<Value> {
    let p = store_path(&app, "playback.json");
    if !p.exists() {
        return None;
    }
    let v = read_json_file(&p);
    if v.as_object().map(|o| o.is_empty()).unwrap_or(true) { None } else { Some(v) }
}

#[tauri::command]
fn playback_set(app: AppHandle, state: Value) -> Option<Value> {
    let p = store_path(&app, "playback.json");
    write_json_file(&p, &state);
    Some(state)
}

#[tauri::command]
fn playback_save_now(app: AppHandle, state: Value) {
    write_json_file(&store_path(&app, "playback.json"), &state);
}

// ---------------------------------------------------------------------------
// downloads (Music/BitChord/{songs,lyrics,thumbnails}, like Electron main)

fn songs_dir(app: &AppHandle) -> PathBuf {
    let d = music_root(app).join("songs");
    let _ = fs::create_dir_all(&d);
    d
}
fn lyrics_dir(app: &AppHandle) -> PathBuf {
    let d = music_root(app).join("lyrics");
    let _ = fs::create_dir_all(&d);
    d
}
fn thumbs_dir(app: &AppHandle) -> PathBuf {
    let d = music_root(app).join("thumbnails");
    let _ = fs::create_dir_all(&d);
    d
}

#[tauri::command]
fn downloads_save(app: AppHandle, name: String, extension: String, bytes: Vec<u8>) -> Option<String> {
    let clean = clean_name(&name);
    if clean.is_empty() {
        return None;
    }
    let path = songs_dir(&app).join(format!("{clean}.{extension}"));
    fs::write(&path, bytes).ok()?;
    Some(path.to_string_lossy().into_owned())
}

#[tauri::command]
fn downloads_save_lyrics(app: AppHandle, name: String, extension: String, content: String) -> Option<String> {
    let clean = clean_name(&name);
    if clean.is_empty() {
        return None;
    }
    let path = lyrics_dir(&app).join(format!("{clean}.{extension}"));
    fs::write(&path, content).ok()?;
    Some(path.to_string_lossy().into_owned())
}

#[tauri::command]
fn downloads_read_lyrics(app: AppHandle, path: String) -> Option<Value> {
    let stem = Path::new(&path).file_stem()?.to_string_lossy().into_owned();
    let dir = lyrics_dir(&app);
    for ext in ["ttml", "lrc"] {
        let candidate = dir.join(format!("{stem}.{ext}"));
        if let Ok(content) = fs::read_to_string(&candidate) {
            if !content.trim().is_empty() {
                return Some(json!({ "ext": ext, "content": content }));
            }
        }
        // also accept a direct lyrics file path
        if path.ends_with(ext) && Path::new(&path).exists() {
            if let Ok(content) = fs::read_to_string(&path) {
                if !content.trim().is_empty() {
                    return Some(json!({ "ext": ext, "content": content }));
                }
            }
        }
    }
    None
}

#[tauri::command]
fn downloads_save_animated_art(app: AppHandle, name: String, extension: String, bytes: Vec<u8>) -> Option<String> {
    let clean = clean_name(&name);
    if clean.is_empty() {
        return None;
    }
    let path = thumbs_dir(&app).join(format!("{clean}.{extension}"));
    fs::write(&path, bytes).ok()?;
    Some(path.to_string_lossy().into_owned())
}

#[tauri::command]
fn downloads_find_animated_art(app: AppHandle, query: Value) -> Option<Value> {
    let dir = thumbs_dir(&app);
    let wanted: Vec<String> = [
        query.get("songPath").and_then(|v| v.as_str()).map(|p| {
            Path::new(p)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        }),
        query.get("title").and_then(|v| v.as_str()).map(clean_name),
        query.get("album").and_then(|v| v.as_str()).map(clean_name),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .collect();
    for entry in fs::read_dir(&dir).ok()? {
        let entry = entry.ok()?;
        let fname = entry.file_name().to_string_lossy().into_owned();
        let stem = Path::new(&fname).file_stem()?.to_string_lossy().into_owned();
        let ext = Path::new(&fname).extension()?.to_string_lossy().into_owned();
        if wanted.iter().any(|w| w.eq_ignore_ascii_case(&stem)) {
            let path = entry.path().to_string_lossy().into_owned();
            return Some(json!({ "fileName": fname, "ext": ext, "url": path }));
        }
    }
    None
}

#[tauri::command]
fn downloads_exists(path: String) -> bool {
    Path::new(&path).exists()
}

#[tauri::command]
fn downloads_list(app: AppHandle) -> Vec<Value> {
    let dir = songs_dir(&app);
    let ldir = lyrics_dir(&app);
    let tdir = thumbs_dir(&app);
    let mut out = Vec::new();
    let entries: Vec<_> = fs::read_dir(&dir)
        .map(|rd| rd.flatten().collect())
        .unwrap_or_default();
    for entry in entries {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let fname = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let ext = path.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let meta = entry.metadata().ok();
        let lyrics_ext = ["ttml", "lrc"]
            .iter()
            .find(|e| ldir.join(format!("{stem}.{e}")).exists())
            .map(|s| s.to_string());
        let animated: Option<String> = fs::read_dir(&tdir).ok().and_then(|rd| {
            rd.flatten().find_map(|te| {
                let p = te.path();
                if p.file_stem().map(|s| s.to_string_lossy() == stem).unwrap_or(false) {
                    p.extension().map(|e| e.to_string_lossy().into_owned())
                } else {
                    None
                }
            })
        });
        out.push(json!({
            "path": path.to_string_lossy(),
            "fileName": fname,
            "stem": stem,
            "ext": ext,
            "sizeBytes": meta.as_ref().map(|m| m.len()).unwrap_or(0),
            "mtimeMs": meta.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0),
            "lyricsExt": lyrics_ext,
            "animatedArtExt": animated,
            "title": null, "artist": null, "album": null,
            "durationSec": null, "hasCover": false, "coverUrl": null,
        }));
    }
    out.sort_by(|a, b| {
        b["mtimeMs"].as_u64().unwrap_or(0).cmp(&a["mtimeMs"].as_u64().unwrap_or(0))
    });
    out
}

#[tauri::command]
fn downloads_remove(app: AppHandle, path: String) -> bool {
    let p = Path::new(&path);
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut ok = false;
    if p.exists() {
        ok = fs::remove_file(p).is_ok();
    }
    for ext in ["ttml", "lrc"] {
        let _ = fs::remove_file(lyrics_dir(&app).join(format!("{stem}.{ext}")));
    }
    ok
}

#[tauri::command]
fn downloads_reveal(app: AppHandle, path: Option<String>) -> bool {
    let target = match &path {
        Some(p) if Path::new(p).exists() => p.clone(),
        _ => songs_dir(&app).to_string_lossy().into_owned(),
    };
    let arg = if Path::new(&target).is_file() {
        format!("/select,\"{target}\"")
    } else {
        target.clone()
    };
    std::process::Command::new("explorer.exe")
        .arg(arg)
        .spawn()
        .is_ok()
}

// ---------------------------------------------------------------------------
// window / external

#[tauri::command]
fn win_minimize(window: tauri::Window) {
    let _ = window.minimize();
}

#[tauri::command]
fn win_maximize(window: tauri::Window) {
    if window.is_maximized().unwrap_or(false) {
        let _ = window.unmaximize();
    } else {
        let _ = window.maximize();
    }
}

#[tauri::command]
fn win_close(window: tauri::Window) {
    let _ = window.close();
}

#[tauri::command]
async fn win_state(window: tauri::Window) -> Value {
    let maximized = window.is_maximized().unwrap_or(false);
    let fullscreen = window.is_fullscreen().unwrap_or(false);
    json!({ "maximized": maximized, "fullscreen": fullscreen })
}

#[tauri::command]
async fn win_fullscreen(window: tauri::Window, on: bool) -> bool {
    let _ = window.set_fullscreen(on);
    on
}

#[tauri::command]
fn open_external(url: String) {
    let _ = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", &url])
        .spawn();
}

// ---------------------------------------------------------------------------
// HTTP helpers (bridge yt.fetch / addon.fetch / lyrics.fetch)

pub(crate) fn http_client(app: &AppHandle) -> reqwest::Client {
    http_client_timeout(app, true)
}

fn http_client_streaming(app: &AppHandle) -> reqwest::Client {
    // No total timeout: SABR/UMP media streams stay open for the segment's
    // lifetime and are aborted by the player, not by a clock.
    http_client_timeout(app, false)
}

fn http_client_timeout(app: &AppHandle, with_timeout: bool) -> reqwest::Client {
    let mut builder = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36");
    if with_timeout {
        builder = builder.timeout(std::time::Duration::from_secs(30));
    }
    let cfg = read_json_file(&store_path(app, "config.json"));
    if let Some(proxy) = cfg.get("addon_proxy_url").and_then(|v| v.as_str()) {
        if let Ok(p) = reqwest::Proxy::all(proxy) {
            builder = builder.proxy(p);
        }
    }
    builder.build().unwrap_or_default()
}

fn build_request(
    app: &AppHandle,
    params: &Value,
    inject_yt_cookie: bool,
    streaming: bool,
) -> Result<reqwest::RequestBuilder, String> {
    let url = params.get("url").and_then(|v| v.as_str()).unwrap_or("");
    if url.is_empty() {
        return Err("missing url".into());
    }
    let method = params
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("GET")
        .to_uppercase();
    let client = if streaming { http_client_streaming(app) } else { http_client(app) };
    let mut builder = match method.as_str() {
        "POST" => client.post(url),
        "HEAD" => client.head(url),
        _ => client.get(url),
    };
    // Origin for SAPISIDHASH comes from the URL host.
    let origin = url
        .split('/')
        .take(3)
        .collect::<Vec<_>>()
        .join("/");
    if let Some(headers) = params.get("headers").and_then(|v| v.as_object()) {
        for (k, v) in headers {
            if let Some(vs) = v.as_str() {
                if k.eq_ignore_ascii_case("host") || k.eq_ignore_ascii_case("content-length") {
                    continue;
                }
                builder = builder.header(k.as_str(), vs);
            }
        }
    }
    // Dress proxy requests as YouTube's own clients (extension rules.ts):
    // googlevideo and youtubei only serve a youtube.com Origin/Referer,
    // which a page fetch can't set. BotGuard's /api/jnn/ refuses a rewritten
    // Origin, and VISIONOS media URLs must carry neither header.
    let has_header = |name: &str| {
        params
            .get("headers")
            .and_then(|v| v.as_object())
            .map(|o| o.keys().any(|k| k.eq_ignore_ascii_case(name)))
            .unwrap_or(false)
    };
    let host = url.split('/').nth(2).unwrap_or("");
    let is_jnn = url.contains("/api/jnn/");
    let is_visionos = url.contains("c=VISIONOS");
    if !is_jnn && !is_visionos {
        let origin: Option<&str> = if host == "music.youtube.com" {
            Some("https://music.youtube.com")
        } else if host.ends_with("youtube.com") {
            Some("https://www.youtube.com")
        } else if host.ends_with("googlevideo.com") {
            Some("https://www.youtube.com")
        } else {
            None
        };
        if let Some(origin) = origin {
            if !has_header("origin") {
                builder = builder.header("Origin", origin);
            }
            if !has_header("x-origin") {
                builder = builder.header("X-Origin", origin);
            }
            if !has_header("referer") {
                builder = builder.header("Referer", format!("{origin}/"));
            }
        }
    }
    let is_browse = url.contains("/youtubei/v1/browse");
    // Electron parity: page-issued browse calls already carry the right
    // WEB_REMIX context from youtubei.js; forward the body untouched.
    // Rewriting clientVersion or stripping fields changed the feed.
    let body_replaced = false;
    // Electron parity: signed requests carry a SAPISIDHASH computed for
    // the request origin (extension/lib/ytAuth.ts signedFetch). Without
    // it YouTube answers browse as an anonymous (playlist-only) feed
    // even when the session cookies ride along. The earlier
    // duplicate-Authorization 400s came from stripping X-Goog-AuthUser,
    // not from the hash itself.
    let inject_yt_cookie = inject_yt_cookie;
    if inject_yt_cookie {
        if let Some(cookie) = load_session(app, "session.dat") {
            builder = builder.header("Cookie", &cookie);
            let (auth_user, page_id) = yt_identity(app);
            if !has_header("x-goog-authuser") {
                builder = builder.header("X-Goog-AuthUser", &auth_user);
            }
            if let Some(pid) = &page_id {
                if !has_header("x-goog-pageid") {
                    builder = builder.header("X-Goog-PageId", pid);
                }
            }
            for name in ["SAPISID", "__Secure-3PAPISID", "__Secure-1PAPISID"] {
                if let Some(secret) = cookie_value(&cookie, name) {
                    if !has_header("authorization") {
                        builder = builder.header(
                            "Authorization",
                            format!("SAPISIDHASH {}", sapisidhash(&secret, &origin)),
                        );
                    }
                    break;
                }
            }
        }
    }
    if !body_replaced {
        if let Some(body) = params.get("body") {
            if let Some(text) = body.as_str() {
                if params.get("bodyEncoding").and_then(|v| v.as_str()) == Some("base64") {
                    use base64::Engine;
                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(text) {
                        builder = builder.body(bytes);
                    }
                } else if !text.is_empty() {
                    builder = builder.body(text.to_string());
                }
            }
        }
    }
    Ok(builder)
}

fn headers_to_map(resp: &reqwest::Response) -> Map<String, Value> {
    let mut header_map = Map::new();
    for (k, v) in resp.headers().iter() {
        let key = k.as_str().to_lowercase();
        let val = v.to_str().unwrap_or("").to_string();
        match header_map.get_mut(&key) {
            Some(Value::String(existing)) => {
                let joined = format!("{existing}, {val}");
                header_map.insert(key, Value::String(joined));
            }
            Some(_) => {}
            None => {
                header_map.insert(key, Value::String(val));
            }
        }
    }
    header_map
}

async fn do_http(
    app: &AppHandle,
    params: &Value,
    inject_yt_cookie: bool,
) -> Result<Value, String> {
    let builder = build_request(app, params, inject_yt_cookie, false)?;
    let resp = builder.send().await.map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let final_url = resp.url().to_string();
    let header_map = headers_to_map(&resp);
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    let (body_out, encoding) = match String::from_utf8(bytes.to_vec()) {
        Ok(text) => (Value::String(text), "text"),
        Err(_) => {
            use base64::Engine;
            (
                Value::String(base64::engine::general_purpose::STANDARD.encode(&bytes)),
                "base64",
            )
        }
    };
    Ok(json!({
        "status": status,
        "headers": Value::Object(header_map),
        "body": body_out,
        "bodyEncoding": encoding,
        "url": final_url,
    }))
}


// Streaming variant of yt.fetch for media (SABR/UMP segments): the player
// reads the body incrementally, so chunks are forwarded as Tauri events
// (`bridge-stream-chunk`) instead of buffering the whole response — a
// buffered read would hang/timeout on streams the server keeps open.
fn stream_abort_map() -> &'static Mutex<std::collections::HashMap<String, tokio::task::AbortHandle>> {
    static MAP: std::sync::OnceLock<
        Mutex<std::collections::HashMap<String, tokio::task::AbortHandle>>,
    > = std::sync::OnceLock::new();
    MAP.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

#[tauri::command]
async fn bridge_stream_start(
    app: AppHandle,
    stream_id: String,
    params: Value,
) -> Result<Value, String> {
    let inject = params
        .get("auth")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let builder = build_request(&app, &params, inject, true)?;
    let mut resp = match builder.send().await {
        Ok(r) => r,
        Err(e) => {
            let m = e.to_string();
            return Err(m);
        }
    };
    let status = resp.status().as_u16();
    let final_url = resp.url().to_string();
    let header_map = headers_to_map(&resp);
    let app2 = app.clone();
    let sid = stream_id.clone();
    let handle = tokio::spawn(async move {
        let mut resp = resp;
        let mut seq: u64 = 0;
        loop {
            match resp.chunk().await {
                Ok(Some(bytes)) => {
                    use base64::Engine;
                    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
                    let _ = app2.emit(
                        "bridge-stream-chunk",
                        json!({ "streamId": sid, "seq": seq, "data": data }),
                    );
                    seq += 1;
                }
                Ok(None) => {
                    let _ = app2.emit(
                        "bridge-stream-chunk",
                        json!({ "streamId": sid, "seq": seq, "done": true }),
                    );
                    break;
                }
                Err(e) => {
                    let m = e.to_string();
                    let _ = app2.emit(
                        "bridge-stream-chunk",
                        json!({ "streamId": sid, "seq": seq, "error": m }),
                    );
                    break;
                }
            }
        }
    });
    stream_abort_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(stream_id, handle.abort_handle());
    Ok(json!({
        "status": status,
        "headers": Value::Object(header_map),
        "url": final_url,
    }))
}

#[tauri::command]
fn bridge_stream_abort(stream_id: String) {
    if let Some(h) = stream_abort_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&stream_id)
    {
        h.abort();
    }
}

fn yt_identity(app: &AppHandle) -> (String, Option<String>) {
    let cfg = read_json_file(&store_path(app, "config.json"));
    let active_id = cfg
        .get("yt_active_channel_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if let Some(accounts) = cfg.get("yt_accounts").and_then(|v| v.as_array()) {
        for acc in accounts {
            if let Some(channels) = acc.get("channels").and_then(|v| v.as_array()) {
                for ch in channels {
                    if ch.get("id").and_then(|v| v.as_str()) == Some(active_id.as_str()) {
                        let au = ch
                            .get("authUser")
                            .and_then(|v| v.as_str())
                            .unwrap_or("0")
                            .to_string();
                        let pid = ch
                            .get("pageId")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(|s| s.to_string());
                        return (au, pid);
                    }
                }
            }
            // fall back to this account's authUser when no channel matches yet
            if active_id.is_empty() {
                if let Some(au) = acc.get("authUser").and_then(|v| v.as_str()) {
                    return (au.to_string(), None);
                }
            }
        }
    }
    ("0".to_string(), None)
}

fn yt_auth_state(app: &AppHandle) -> Value {
    let cookie = load_session(app, "session.dat");
    let signed = cookie.as_deref().map(|c| !c.is_empty()).unwrap_or(false);
    let cfg = read_json_file(&store_path(app, "config.json"));
    let connected = cfg
        .get("yt_connected")
        .and_then(|v| v.as_bool())
        .unwrap_or(signed);

    // Stored real accounts/channels (from account_menu + accounts_list).
    let stored: Vec<Value> = cfg
        .get("yt_accounts")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let active_id = cfg
        .get("yt_active_channel_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let mut accounts_json: Vec<Value> = Vec::new();
    let mut active_channel: Option<Value> = None;
    for acc in &stored {
        let channels: Vec<Value> = acc
            .get("channels")
            .and_then(|v| v.as_array())
            .map(|chs| {
                chs.iter()
                    .map(|c| {
                        json!({
                            "id": c.get("id").and_then(|v| v.as_str()).unwrap_or(""),
                            "name": c.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                            "handle": c.get("handle").cloned().unwrap_or(Value::Null),
                            "avatarUrl": c.get("avatarUrl").cloned().unwrap_or(Value::Null),
                            "brand": c.get("brand").and_then(|v| v.as_bool()).unwrap_or(false),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if active_channel.is_none() {
            for c in &channels {
                let is_active = c.get("id").and_then(|v| v.as_str()) == Some(active_id.as_str());
                let selected = acc
                    .get("channels")
                    .and_then(|v| v.as_array())
                    .and_then(|chs| {
                        chs.iter()
                            .find(|sc| sc.get("id").and_then(|v| v.as_str()) == c.get("id").and_then(|v| v.as_str()))
                    })
                    .and_then(|sc| sc.get("selectedOnWeb").and_then(|v| v.as_bool()))
                    .unwrap_or(false);
                if is_active || selected {
                    active_channel = Some(c.clone());
                    break;
                }
            }
            if active_channel.is_none() {
                if let Some(first) = channels.first() {
                    // only default to first channel when nothing selected yet
                    if active_id.is_empty() {
                        active_channel = Some(first.clone());
                    }
                }
            }
        }
        accounts_json.push(json!({
            "authUser": acc.get("authUser").and_then(|v| v.as_str()).unwrap_or("0"),
            "name": acc.get("name").and_then(|v| v.as_str()).unwrap_or("YouTube Music"),
            "email": acc.get("email").and_then(|v| v.as_str()).unwrap_or(""),
            "avatarUrl": acc.get("avatarUrl").cloned().unwrap_or(Value::Null),
            "channels": channels,
        }));
    }

    if accounts_json.is_empty() {
        // Fallback fabrication (no stored account reading succeeded yet).
        let name = cfg
            .get("google_account_name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("YouTube Music")
            .to_string();
        let email = cfg
            .get("google_account_email")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let avatar = cfg
            .get("google_avatar_url")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| Value::String(s.to_string()))
            .unwrap_or(Value::Null);
        let channel = json!({
            "id": "me", "name": name.clone(), "handle": "", "avatarUrl": avatar.clone(), "brand": false,
        });
        accounts_json = vec![json!({
            "authUser": "0", "name": name, "email": email, "avatarUrl": avatar, "channels": [channel.clone()],
        })];
        active_channel = Some(channel);
    }

    json!({
        "browserSignedIn": signed,
        "connected": connected,
        "signedIn": signed && connected,
        "accounts": if signed { accounts_json } else { vec![] },
        "active": if signed && connected { active_channel.unwrap_or(Value::Null) } else { Value::Null },
        "problem": Value::Null,
    })
}


async fn spotify_auth_state(app: &AppHandle, refresh: bool) -> Value {
    rich::spotify_auth_state(app, refresh).await
}

fn discord_state(app: &AppHandle) -> Value {
    rich::discord_state(app)
}

async fn discord_publish(app: &AppHandle, track: Option<&Value>, data: &Value) {
    rich::discord_publish(app, track, data).await
}


// ---------------------------------------------------------------------------
// bridge_call: the bitchord-bridge relay surface

fn ok_response(id: &str, result: Value) -> Value {
    json!({
        "channel": "bitchord-bridge", "protocol": 1, "direction": "to-page",
        "id": id, "ok": true, "result": result,
    })
}

fn err_response(id: &str, code: &str, message: &str) -> Value {
    json!({
        "channel": "bitchord-bridge", "protocol": 1, "direction": "to-page",
        "id": id, "ok": false, "error": { "code": code, "message": message },
    })
}

#[tauri::command]
async fn bridge_call(app: AppHandle, request: Value) -> Value {
    let id = request.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let method = request.get("method").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    let result: Result<Value, (String, String)> = async {
        match method.as_str() {
            "ping" => Ok(json!({
                "version": "1.12.1", "protocol": 1, "browser": "chromium",
                "capabilities": ["yt", "yt.auth", "yt.stats", "addon", "lyrics", "spotify", "discord"],
            })),
            "yt.fetch" => {
                let auth = params.get("auth").and_then(|v| v.as_bool()).unwrap_or(false);
                do_http(&app, &params, auth).await.map_err(|e| ("network".into(), e))
            }
            "yt.authState" => Ok(yt_auth_state(&app)),
            "yt.selectChannel" => {
                if let Some(cid) = params.get("channelId").and_then(|v| v.as_str()) {
                    let path = store_path(&app, "config.json");
                    let mut cfg = read_json_file(&path);
                    if let Some(o) = cfg.as_object_mut() {
                        o.insert("yt_active_channel_id".into(), Value::String(cid.to_string()));
                    }
                    write_json_file(&path, &cfg);
                }
                Ok(yt_auth_state(&app))
            }
            "yt.setConnected" => {
                let on = params.get("connected").and_then(|v| v.as_bool()).unwrap_or(false);
                let path = store_path(&app, "config.json");
                let mut cfg = read_json_file(&path);
                if let Some(o) = cfg.as_object_mut() {
                    o.insert("yt_connected".into(), Value::Bool(on));
                }
                write_json_file(&path, &cfg);
                Ok(yt_auth_state(&app))
            }
            "yt.signOut" => {
                // Full sign-out: drop the cached session, the stored profile
                // and Google's cookies in the shared WebView2 profile, so the
                // next Google sign-in asks for an account again.
                if let Some(win) = app.get_webview_window("yt-login") {
                    let _ = win.close();
                }
                clear_session(&app, "session.dat");
                let path = store_path(&app, "config.json");
                let mut cfg = read_json_file(&path);
                if let Some(o) = cfg.as_object_mut() {
                    o.insert("yt_connected".into(), Value::Bool(true));
                    o.remove("yt_accounts");
                    o.remove("yt_active_channel_id");
                    o.remove("google_account_name");
                    o.remove("google_account_email");
                    o.remove("google_avatar_url");
                }
                write_json_file(&path, &cfg);
                clear_webview_cookies(
                    &app,
                    &["google", "youtube", "googleusercontent", "gstatic", "ggpht"],
                );
                let state = yt_auth_state(&app);
                let _ = app.emit("bridge-event", json!({ "event": "yt.authState", "data": state }));
                Ok(state)
            }
            "addon.fetch" => {
                let mut r = do_http(&app, &params, false)
                    .await
                    .map_err(|e| ("network".into(), e))?;
                if let Some(o) = r.as_object_mut() {
                    o.insert("authed".into(), Value::Bool(false));
                }
                Ok(r)
            }
            "addon.checkAuth" => Ok(json!({
                "verified": false, "expiresAt": Value::Null,
                "problem": "Tauri build: addon auth service not configured",
            })),
            "addon.loadSources" => {
                let p = store_path(&app, "addons.json");
                let v = read_json_file(&p);
                if v.as_array().map(|a| a.is_empty()).unwrap_or(true) && !p.exists() {
                    Ok(json!({ "sources": Value::Null }))
                } else {
                    Ok(json!({ "sources": v }))
                }
            }
            "addon.saveSources" => {
                let sources = params.get("sources").cloned().unwrap_or(json!([]));
                write_json_file(&store_path(&app, "addons.json"), &sources);
                Ok(json!({}))
            }
            "lyrics.fetch" => do_http(&app, &params, false)
                .await
                .map_err(|e| ("network".into(), e)),
            "lyrics.permissions" => {
                let cfg = read_json_file(&store_path(&app, "config.json"));
                let granted: Vec<Value> = cfg
                    .get("lyrics_granted_origins")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let req: Vec<String> = params
                    .get("origins")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                    .unwrap_or_default();
                let filtered: Vec<Value> = granted
                    .iter()
                    .filter(|g| req.iter().any(|r| g.as_str() == Some(r.as_str())))
                    .cloned()
                    .collect();
                Ok(json!({ "granted": filtered }))
            }
            "lyrics.requestPermissions" => {
                let path = store_path(&app, "config.json");
                let mut cfg = read_json_file(&path);
                let mut granted: Vec<String> = cfg
                    .get("lyrics_granted_origins")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                    .unwrap_or_default();
                if let Some(arr) = params.get("origins").and_then(|v| v.as_array()) {
                    for o in arr.iter().filter_map(|x| x.as_str()) {
                        if !granted.iter().any(|g| g == o) {
                            granted.push(o.to_string());
                        }
                    }
                }
                if let Some(obj) = cfg.as_object_mut() {
                    obj.insert(
                        "lyrics_granted_origins".into(),
                        Value::Array(granted.iter().map(|s| Value::String(s.clone())).collect()),
                    );
                }
                write_json_file(&path, &cfg);
                Ok(json!({}))
            }
            "spotify.authState" => Ok(spotify_auth_state(&app, params.get("refresh").and_then(|v| v.as_bool()).unwrap_or(false)).await),
            "spotify.setConnected" => {
                let on = params.get("connected").and_then(|v| v.as_bool()).unwrap_or(false);
                Ok(rich::spotify_set_connected(&app, on).await)
            }
            "spotify.signOut" => Ok(rich::spotify_sign_out(&app).await),
            "spotify.signIn" => {
                rich::spotify_sign_in_start(app.clone());
                Ok(json!({}))
            }
            "spotify.playlists" => {
                rich::spotify_playlists(&app, params.get("offset").and_then(|v| v.as_i64()).unwrap_or(0)).await
            }
            "spotify.tracks" => {
                rich::spotify_tracks(
                    &app,
                    params.get("playlistId").and_then(|v| v.as_str()).unwrap_or(""),
                    params.get("offset").and_then(|v| v.as_i64()).unwrap_or(0),
                )
                .await
            }
            "spotify.playlist" => {
                rich::spotify_playlist_info(&app, params.get("playlistId").and_then(|v| v.as_str()).unwrap_or("")).await
            }
            "spotify.searchTracks" => {
                rich::spotify_search_tracks(&app, params.get("query").and_then(|v| v.as_str()).unwrap_or("")).await
            }
            "spotify.home" => {
                rich::spotify_home(&app, params.get("timeZone").and_then(|v| v.as_str()).unwrap_or("")).await
            }
            "spotify.search" => {
                rich::spotify_search(&app, params.get("query").and_then(|v| v.as_str()).unwrap_or("")).await
            }
            "spotify.album" => {
                rich::spotify_album(&app, params.get("albumId").and_then(|v| v.as_str()).unwrap_or("")).await
            }
            "spotify.artist" => {
                rich::spotify_artist(&app, params.get("artistId").and_then(|v| v.as_str()).unwrap_or("")).await
            }
            "spotify.browseAll" => rich::spotify_browse_all(&app).await,
            "spotify.canvas" => {
                rich::spotify_canvas(&app, params.get("trackId").and_then(|v| v.as_str()).unwrap_or("")).await
            }
            "discord.state" => Ok(discord_state(&app)),
            "discord.connect" => {
                rich::discord_connect_start(app.clone());
                Ok(json!({}))
            }
            "discord.disconnect" => {
                rich::discord_disconnect(&app);
                Ok(discord_state(&app))
            }
            "discord.setEnabled" => {
                let path = store_path(&app, "config.json");
                let mut cfg = read_json_file(&path);
                if let Some(o) = cfg.as_object_mut() {
                    o.insert(
                        "discord_enabled".into(),
                        Value::Bool(params.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false)),
                    );
                }
                write_json_file(&path, &cfg);
                rich::discord_apply_enabled(&app);
                Ok(discord_state(&app))
            }
            "discord.presence" => {
                let track = params.get("track").filter(|v| !v.is_null());
                discord_publish(&app, track, &params).await;
                Ok(json!({}))
            }
            _ => Err(("unsupported".into(), format!("method not supported in Tauri build: {method}"))),
        }
    }
    .await;
    match result {
        Ok(v) => ok_response(&id, v),
        Err((code, message)) => err_response(&id, &code, &message),
    }
}

// ---------------------------------------------------------------------------
// sign-in windows (YouTube / Discord): harvest cookies into DPAPI session

pub(crate) fn headers_to_cookie_header(cookies: &[tauri::webview::Cookie]) -> String {
    cookies
        .iter()
        .map(|c| format!("{}={}", c.name(), c.value()))
        .collect::<Vec<_>>()
        .join("; ")
}

pub(crate) fn open_login_window(app: AppHandle, label: &str, url: &str, title: &str) -> Result<(), String> {
    if app.get_webview_window(label).is_some() {
        let _ = app.get_webview_window(label).unwrap().set_focus();
        return Ok(());
    }
    let parsed: tauri::Url = match url.parse() {
        Ok(u) => u,
        Err(e) => return Err(e.to_string()),
    };
    let mut builder = WebviewWindowBuilder::new(&app, label, WebviewUrl::External(parsed))
        .title(title)
        .inner_size(520.0, 760.0);
    if label == "discord-login" {
        // Discord's web client keeps the account token in localStorage, not
        // a cookie. Mirror it into a cookie on discord.com so the Rust poll
        // (which reads the webview cookie store) can harvest it.
        builder = builder.initialization_script(
            "(()=>{const send=()=>{try{let t=localStorage.getItem('token');if(t){if(t.startsWith('\"')){try{t=JSON.parse(t);}catch(e){t=t.slice(1,-1);}}document.cookie='__rustchord_token='+encodeURIComponent(t)+'; path=/; max-age=600';}}catch(e){}};send();setInterval(send,2000);})();",
        );
    }
    builder.build().map_err(|e| e.to_string())?;
    Ok(())
}

async fn fetch_yt_account_info(app: &AppHandle) {
    fn renderers<'a>(root: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
        match root {
            Value::Array(a) => {
                for item in a {
                    renderers(item, key, out);
                }
            }
            Value::Object(m) => {
                for (k, v) in m {
                    if k == key && v.is_object() {
                        out.push(v);
                    } else {
                        renderers(v, key, out);
                    }
                }
            }
            _ => {}
        }
    }
    fn find_string<'a>(root: &'a Value, key: &str) -> Option<String> {
        match root {
            Value::Array(a) => {
                for item in a {
                    if let Some(f) = find_string(item, key) {
                        return Some(f);
                    }
                }
                None
            }
            Value::Object(m) => {
                for (k, v) in m {
                    if k == key {
                        if let Some(s) = v.as_str() {
                            if !s.is_empty() {
                                return Some(s.to_string());
                            }
                        }
                    }
                    if let Some(f) = find_string(v, key) {
                        return Some(f);
                    }
                }
                None
            }
            _ => None,
        }
    }
    fn text_of(v: Option<&Value>) -> String {
        let Some(v) = v else { return String::new() };
        if let Some(runs) = v.get("runs").and_then(|r| r.as_array()) {
            return runs
                .iter()
                .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
                .collect();
        }
        v.get("simpleText")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string()
    }
    fn photo_of(item: &Value) -> Option<String> {
        item.get("accountPhoto")
            .and_then(|p| p.get("thumbnails"))
            .and_then(|t| t.as_array())
            .and_then(|a| a.last())
            .and_then(|t| t.get("url"))
            .and_then(|u| u.as_str())
            .map(|s| s.to_string())
    }

    async fn music_api(app: &AppHandle, endpoint: &str, auth_user: &str) -> Option<Value> {
        let mut headers = serde_json::Map::new();
        headers.insert("Content-Type".into(), Value::String("application/json".into()));
        headers.insert("X-Goog-AuthUser".into(), Value::String(auth_user.to_string()));
        headers.insert("X-Youtube-Client-Name".into(), Value::String("67".into()));
        headers.insert(
            "X-Youtube-Client-Version".into(),
            Value::String("1.20251006.03.00".into()),
        );
        let params = json!({
            "url": format!("https://music.youtube.com/youtubei/v1/{endpoint}?prettyPrint=false"),
            "method": "POST",
            "headers": Value::Object(headers),
            "body": "{\"context\":{\"client\":{\"clientName\":\"WEB_REMIX\",\"clientVersion\":\"1.20251006.03.00\",\"hl\":\"en\",\"gl\":\"US\"}}}",
        });
        let resp = do_http(app, &params, true).await.ok()?;
        let body_text = resp.get("body").and_then(|b| b.as_str())?;
        serde_json::from_str(body_text).ok()
    }

    let mut accounts: Vec<Value> = Vec::new();
    for auth_user in ["0", "1", "2", "3", "4"] {
        let Some(menu) = music_api(app, "account/account_menu", auth_user).await else {
            continue;
        };
        let mut headers_found: Vec<&Value> = Vec::new();
        renderers(&menu, "activeAccountHeaderRenderer", &mut headers_found);
        let Some(header) = headers_found.first() else {
            continue;
        };
        let name = {
            let n = text_of(header.get("accountName"));
            if n.is_empty() { "YouTube Music".to_string() } else { n }
        };
        let email = text_of(header.get("email"));
        let handle = text_of(header.get("channelHandle"));
        let avatar_url = photo_of(header);

        // channels (best effort)
        let mut channels: Vec<Value> = Vec::new();
        if let Some(list_root) = music_api(app, "account/accounts_list", auth_user).await {
            let mut items: Vec<&Value> = Vec::new();
            renderers(&list_root, "accountItem", &mut items);
            for item in items {
                let ch_name = text_of(item.get("accountName"));
                if ch_name.is_empty() {
                    continue;
                }
                let page_id = find_string(item, "pageId");
                let ch_handle = {
                    let h = text_of(item.get("channelHandle"));
                    if h.is_empty() {
                        text_of(item.get("accountByline"))
                    } else {
                        h
                    }
                };
                let id = format!("{auth_user}:{}", page_id.as_deref().unwrap_or("own"));
                if channels.iter().any(|c| c.get("id").and_then(|v| v.as_str()) == Some(id.as_str())) {
                    continue;
                }
                channels.push(json!({
                    "id": id,
                    "name": ch_name,
                    "handle": if ch_handle.is_empty() { Value::Null } else { Value::String(ch_handle) },
                    "avatarUrl": photo_of(item),
                    "brand": page_id.is_some(),
                    "authUser": auth_user,
                    "pageId": page_id,
                    "selectedOnWeb": item.get("isSelected").and_then(|v| v.as_bool()).unwrap_or(false),
                }));
            }
        }
        if channels.is_empty() {
            channels.push(json!({
                "id": format!("{auth_user}:own"),
                "name": name.clone(),
                "handle": if handle.is_empty() { Value::Null } else { Value::String(handle.clone()) },
                "avatarUrl": avatar_url.clone(),
                "brand": false,
                "authUser": auth_user,
                "pageId": Value::Null,
                "selectedOnWeb": true,
            }));
        }
        accounts.push(json!({
            "authUser": auth_user,
            "name": name,
            "email": email,
            "avatarUrl": avatar_url,
            "channels": channels,
        }));
    }

    if accounts.is_empty() {
        return;
    }
    let path = store_path(app, "config.json");
    let mut cfg = read_json_file(&path);
    // keep an existing selection when it still exists
    let prev_active = cfg
        .get("yt_active_channel_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let exists = accounts.iter().any(|a| {
        a.get("channels")
            .and_then(|c| c.as_array())
            .map(|chs| chs.iter().any(|c| c.get("id").and_then(|v| v.as_str()) == Some(prev_active.as_str())))
            .unwrap_or(false)
    });
    let active_id = if exists {
        prev_active
    } else {
        accounts
            .iter()
            .filter_map(|a| a.get("channels").and_then(|c| c.as_array()))
            .flatten()
            .find(|c| c.get("selectedOnWeb").and_then(|v| v.as_bool()).unwrap_or(false))
            .or_else(|| {
                accounts
                    .first()
                    .and_then(|a| a.get("channels").and_then(|c| c.as_array()))
                    .and_then(|chs| chs.first())
            })
            .and_then(|c| c.get("id").and_then(|v| v.as_str()))
            .unwrap_or("0:own")
            .to_string()
    };
    if let Some(o) = cfg.as_object_mut() {
        o.insert("yt_accounts".into(), Value::Array(accounts));
        o.insert("yt_active_channel_id".into(), Value::String(active_id));
    }
    write_json_file(&path, &cfg);
}

#[tauri::command]
async fn yt_signin_window(app: AppHandle) -> bool {
    if open_login_window(app.clone(), "yt-login", "https://accounts.google.com/ServiceLogin?service=youtube&continue=https://music.youtube.com/", "Sign in to YouTube Music").is_err() {
        return false;
    }
    for _ in 0..80 {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        let Some(win) = app.get_webview_window("yt-login") else { break };
        let wv: &tauri::Webview = win.as_ref();
        // All cookies in the webview: SAPISID lives on google.com, which a
        // per-URL query for music.youtube.com would miss.
        if let Ok(cookies) = wv.cookies() {
            // Merge the cookie sets for each Google/YouTube domain (the
            // extension reads SAPISID at MUSIC_ORIGIN via cookies.get):
            // Tauri's cookies_for_url(music.youtube.com) misses the
            // .google.com SAPISID, which is the one SAPISIDHASH needs.
            let mut merged: Vec<tauri::webview::Cookie> = Vec::new();
            let mut seen_names = std::collections::HashSet::new();
            for domain_url in [
                "https://music.youtube.com",
                "https://www.youtube.com",
                "https://www.google.com",
                "https://google.com",
            ] {
                if let Ok(parsed) = domain_url.parse::<tauri::Url>() {
                    if let Ok(list) = wv.cookies_for_url(parsed) {
                        for c in list {
                            if seen_names.insert(c.name().to_string()) {
                                merged.push(c);
                            }
                        }
                    }
                }
            }
            let music_header = headers_to_cookie_header(&merged);
            let header = if cookie_value(&music_header, "SAPISID").is_some()
                || cookie_value(&music_header, "__Secure-1PSID").is_some()
                || cookie_value(&music_header, "__Secure-3PSID").is_some()
            {
                music_header
            } else {
                // Fallback: Google/YouTube domains from the whole store,
                // deduped by name.
                let mut seen = std::collections::HashSet::new();
                let filtered: Vec<tauri::webview::Cookie> = cookies
                    .into_iter()
                    .filter(|c| {
                        let d = c.domain().unwrap_or("");
                        (d.contains("google.com")
                            || d.contains("youtube.com")
                            || d.contains("googleusercontent.com")
                            || d.contains("gstatic.com"))
                            && seen.insert(c.name().to_string())
                    })
                    .collect();
                headers_to_cookie_header(&filtered)
            };
            if cookie_value(&header, "SAPISID").is_some()
                || cookie_value(&header, "__Secure-1PSID").is_some()
                || cookie_value(&header, "__Secure-3PSID").is_some()
            {
                save_session(&app, "session.dat", &header);
                fetch_yt_account_info(&app).await;
                let _ = app.emit(
                    "bridge-event",
                    json!({ "event": "yt.authState", "data": yt_auth_state(&app) }),
                );
                if let Some(win) = app.get_webview_window("yt-login") {
                    let _ = win.close();
                }
                return true;
            }
        }
    }
    false
}


#[tauri::command]
async fn discord_signin_window(app: AppHandle) -> bool {
    if open_login_window(app.clone(), "discord-login", "https://discord.com/login", "Sign in to Discord").is_err() {
        return false;
    }
    // Poll for up to 30 minutes (manual login + 2FA can take a while);
    // the loop exits as soon as the login window is closed.
    for _iter in 0..600 {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        let Some(win) = app.get_webview_window("discord-login") else { break };
        let wv: &tauri::Webview = win.as_ref();
        match wv.cookies() {
            Ok(cookies) => {
            let header = headers_to_cookie_header(&cookies);
            if cookie_value(&header, "token").is_some()
                || cookie_value(&header, "__rustchord_token").is_some()
            {
                save_session(&app, "discord-session.dat", &header);
                rich::discord_after_signin(&app).await;
                let _ = app.emit(
                    "bridge-event",
                    json!({ "event": "discord.state", "data": discord_state(&app) }),
                );
                if let Some(win) = app.get_webview_window("discord-login") {
                    let _ = win.close();
                }
                return true;
            }
            }
            Err(e) => {
            }
        }
    }
    false
}

#[tauri::command]
async fn spotify_signin_window(app: AppHandle) -> bool {
    rich::spotify_signin_window(app).await
}

#[tauri::command]
fn scrobble_snapshot(app: AppHandle) -> Value {
    scrobble::snapshot(&app)
}

#[tauri::command]
fn scrobble_set(app: AppHandle, change: Value) -> Value {
    let snap = scrobble::apply_settings(&app, &change);
    let app2 = app.clone();
    tokio::spawn(async move {
        scrobble::flush(&app2).await;
    });
    snap
}

#[tauri::command]
async fn scrobble_connect_lastfm(app: AppHandle) -> Value {
    let app2 = app.clone();
    tokio::spawn(async move {
        scrobble::connect_lastfm(app2).await;
    });
    scrobble::snapshot(&app)
}

#[tauri::command]
fn scrobble_cancel_lastfm(app: AppHandle) -> Value {
    scrobble::cancel_lastfm(&app)
}

#[tauri::command]
async fn scrobble_connect_listenbrainz(app: AppHandle, token: String) -> Value {
    scrobble::connect_listenbrainz(&app, &token).await
}

#[tauri::command]
async fn scrobble_connect_resonance(app: AppHandle, details: Value) -> Value {
    scrobble::connect_resonance(&app, &details).await
}

#[tauri::command]
fn scrobble_disconnect(app: AppHandle, service: String) -> Value {
    scrobble::disconnect(&app, &service)
}

#[tauri::command]
async fn scrobble_now_playing(app: AppHandle, track: Value, position_sec: f64) {
    scrobble::now_playing(&app, &track, &json!(position_sec)).await;
}

#[tauri::command]
async fn scrobble_listen(app: AppHandle, play: Value) {
    scrobble::listen(&app, &play).await;
}

#[tauri::command]
fn discord_token_get(app: AppHandle) -> Option<String> {
    rich::discord_token_get(&app)
}

#[tauri::command]
fn discord_gateway_status(app: AppHandle, status: String, problem: Option<String>) {
    rich::discord_gateway_status(&app, status, problem);
}

#[tauri::command]
fn exclusive_supported() -> bool {
    exclusive::exclusive_supported()
}

#[tauri::command]
fn exclusive_capabilities() -> Value {
    exclusive::exclusive_capabilities()
}

#[tauri::command]
async fn exclusive_list_devices(app: AppHandle) -> Value {
    exclusive::exclusive_list_devices(app).await
}

#[tauri::command]
fn exclusive_state() -> Value {
    exclusive::exclusive_state()
}

#[tauri::command]
async fn exclusive_start(app: AppHandle, options: Value) -> Value {
    exclusive::exclusive_start(app, options).await
}

#[tauri::command]
fn exclusive_pause() {
    exclusive::exclusive_pause();
}

#[tauri::command]
fn exclusive_resume() {
    exclusive::exclusive_resume();
}

#[tauri::command]
fn exclusive_seek(sec: f64) {
    exclusive::exclusive_seek(sec);
}

#[tauri::command]
fn exclusive_stop() {
    exclusive::exclusive_stop();
}

#[tauri::command]
async fn connect_browse(wait_ms: u64) -> Value {
    connect::connect_browse(wait_ms).await
}

#[tauri::command]
fn connect_gateways() -> Value {
    connect::connect_gateways()
}

#[tauri::command]
fn connect_interfaces() -> Value {
    connect::connect_interfaces()
}

#[tauri::command]
fn connect_hostname() -> String {
    connect::connect_hostname()
}

#[tauri::command]
fn connect_store_get(app: AppHandle) -> Option<String> {
    connect::connect_store_get(&app)
}

#[tauri::command]
fn connect_store_set(app: AppHandle, data: String) {
    connect::connect_store_set(&app, data);
}

// ---------------------------------------------------------------------------
// System tray (native menu; actions go to the page as `tray-action` events,
// like desktop/src/tray.ts does for its popup)

fn tray_refs() -> &'static Mutex<(
    Option<tauri::menu::MenuItem<tauri::Wry>>,
    Option<tauri::menu::MenuItem<tauri::Wry>>,
    Option<tauri::tray::TrayIcon<tauri::Wry>>,
)> {
    static REFS: std::sync::OnceLock<
        Mutex<(
            Option<tauri::menu::MenuItem<tauri::Wry>>,
            Option<tauri::menu::MenuItem<tauri::Wry>>,
            Option<tauri::tray::TrayIcon<tauri::Wry>>,
        )>,
    > = std::sync::OnceLock::new();
    REFS.get_or_init(|| Mutex::new((None, None, None)))
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let now_item = MenuItem::with_id(app, "nowplaying", "RustChord", false, None::<&str>)?;
    let play_item = MenuItem::with_id(app, "togglePlay", "Play/Pause", true, None::<&str>)?;
    let prev_item = MenuItem::with_id(app, "previous", "Previous", true, None::<&str>)?;
    let next_item = MenuItem::with_id(app, "next", "Next", true, None::<&str>)?;
    let shuffle_item = MenuItem::with_id(app, "toggleShuffle", "Shuffle", true, None::<&str>)?;
    let repeat_item = MenuItem::with_id(app, "cycleRepeat", "Repeat", true, None::<&str>)?;
    let mute_item = MenuItem::with_id(app, "toggleMute", "Mute/Unmute", true, None::<&str>)?;
    let like_item = MenuItem::with_id(app, "toggleLike", "Like", true, None::<&str>)?;
    let show_item = MenuItem::with_id(app, "show", "Open RustChord", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit RustChord", true, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &now_item, &sep1, &play_item, &prev_item, &next_item, &shuffle_item, &repeat_item,
            &mute_item, &like_item, &sep2, &show_item, &quit_item,
        ],
    )?;

    let mut builder = TrayIconBuilder::with_id("main")
        .menu(&menu)
        .tooltip("RustChord")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_main(app),
            "quit" => app.exit(0),
            id => {
                let _ = app.emit("tray-action", id.to_string());
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    let tray = builder.build(app)?;
    let mut refs = tray_refs().lock().unwrap_or_else(|e| e.into_inner());
    refs.0 = Some(now_item);
    refs.1 = Some(play_item);
    refs.2 = Some(tray);
    Ok(())
}

#[tauri::command]
fn tray_update(state: Value) {
    let title = state
        .get("title")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let artist = state
        .get("artist")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let label = match (title, artist) {
        (Some(t), Some(a)) => format!("{t} — {a}"),
        (Some(t), None) => t.to_string(),
        _ => "RustChord".to_string(),
    };
    let playing = state
        .get("playing")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let refs = tray_refs().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(item) = &refs.0 {
        let _ = item.set_text(label.clone());
    }
    if let Some(item) = &refs.1 {
        let _ = item.set_text(if playing { "Pause" } else { "Play" });
    }
    if let Some(tray) = &refs.2 {
        let _ = tray.set_tooltip(Some(label));
    }
    drop(refs);
    #[cfg(windows)]
    thumbar::update(&state);
}

// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Windows thumbnail toolbar (taskbar hover controls), like desktop/src/thumbar.ts.
// ITaskbarList3 has no generated binding in windows-sys, so its vtable is
// called directly: slots 15/16 are ThumbBarAddButtons/ThumbBarUpdateButtons
// (IUnknown 3 + ITaskbarList 6 + ITaskbarList2 progress/tab 6 = 15).

#[cfg(windows)]
mod thumbar {
    use std::sync::{Mutex, OnceLock};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER};
    use windows_sys::Win32::UI::Shell::{
        DefSubclassProc, SetWindowSubclass, TaskbarList, THUMBBUTTON, THB_FLAGS, THB_ICON,
        THB_TOOLTIP, THBF_DISABLED,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, ICONINFO, WM_COMMAND};
    use windows_sys::core::GUID;

    pub struct ThumbarState {
        pub ptr: usize,
        pub hwnd: usize,
        pub added: bool,
        pub icons: Vec<usize>,
    }

    pub fn state() -> &'static Mutex<ThumbarState> {
        static STATE: OnceLock<Mutex<ThumbarState>> = OnceLock::new();
        STATE.get_or_init(|| {
            Mutex::new(ThumbarState {
                ptr: 0,
                hwnd: 0,
                added: false,
                icons: Vec::new(),
            })
        })
    }

    pub fn app_slot() -> &'static OnceLock<tauri::AppHandle> {
        static APP: OnceLock<tauri::AppHandle> = OnceLock::new();
        &APP
    }

    unsafe extern "system" fn thumbar_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _uid: usize,
        _ref: usize,
    ) -> LRESULT {
        if msg == WM_COMMAND {
            let id = (wparam & 0xffff) as u32;
            let action = match id {
                1 => Some("toggleShuffle"),
                2 => Some("previous"),
                3 => Some("togglePlay"),
                4 => Some("next"),
                5 => Some("cycleRepeat"),
                _ => None,
            };
            if let (Some(action), Some(app)) = (action, app_slot().get()) {
                use tauri::Emitter;
                let _ = app.emit("thumbar-action", action);
            }
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    fn vtable_fn<T: Sized>(obj: *mut std::ffi::c_void, idx: usize) -> T {
        unsafe {
            let vt = *(obj as *mut *mut *mut std::ffi::c_void);
            std::ptr::read(vt.add(idx) as *const T)
        }
    }

    type ThumbBarFn =
        unsafe extern "system" fn(*mut std::ffi::c_void, HWND, u32, *const THUMBBUTTON) -> i32;

    pub fn install(hwnd: HWND, app: tauri::AppHandle) {
        let _ = app_slot().set(app);
        unsafe {
            let _ = CoInitializeEx(std::ptr::null(), 2); // COINIT_APARTMENTTHREADED
            // IID_ITaskbarList3 {EA1AFB91-9E28-4B86-90E9-9E9F8A7549BB}
            let iid = GUID {
                data1: 0xEA1AFB91,
                data2: 0x9E28,
                data3: 0x4B86,
                data4: [0x90, 0xE9, 0x9E, 0x9F, 0x8A, 0x75, 0x49, 0xBB],
            };
            let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
            let hr = CoCreateInstance(
                &TaskbarList,
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &iid,
                &mut ptr,
            );
            if hr < 0 || ptr.is_null() {
                return;
            }
            let hr_init: unsafe extern "system" fn(*mut std::ffi::c_void) -> i32 =
                vtable_fn(ptr, 3);
            let _ = hr_init(ptr);
            {
                let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
                st.ptr = ptr as usize;
                st.hwnd = hwnd as usize;
            }
            SetWindowSubclass(hwnd, Some(thumbar_proc), 1, 0);
        }
    }

    // ---- glyphs (SDF, 32px, after desktop/src/thumbar.ts) ----

    fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
        let (pax, pay) = (px - ax, py - ay);
        let (bax, bay) = (bx - ax, by - ay);
        let denom = bax * bax + bay * bay;
        let h = if denom > 0.0 {
            ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0)
        } else {
            0.0
        };
        ((pax - bax * h).powi(2) + (pay - bay * h).powi(2)).sqrt()
    }

    fn sd_box(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
        let qx = (px - cx).abs() - (hw - r);
        let qy = (py - cy).abs() - (hh - r);
        let ax = qx.max(0.0);
        let ay = qy.max(0.0);
        (ax * ax + ay * ay).sqrt() + qx.max(qy).min(0.0) - r
    }

    fn sd_triangle(px: f32, py: f32, a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> f32 {
        let d = sd_segment(px, py, a.0, a.1, b.0, b.1)
            .min(sd_segment(px, py, b.0, b.1, c.0, c.1))
            .min(sd_segment(px, py, c.0, c.1, a.0, a.1));
        let sign = |p1: (f32, f32), p2: (f32, f32)| (p2.0 - p1.0) * (py - p1.1) - (p2.1 - p1.1) * (px - p1.0);
        let s1 = sign(a, b);
        let s2 = sign(b, c);
        let s3 = sign(c, a);
        let inside = (s1 >= 0.0 && s2 >= 0.0 && s3 >= 0.0) || (s1 <= 0.0 && s2 <= 0.0 && s3 <= 0.0);
        if inside { -d } else { d }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Glyph {
        ShuffleOn,
        ShuffleOff,
        Previous,
        Play,
        Pause,
        Next,
        RepeatOff,
        RepeatAll,
        RepeatOne,
    }

    fn glyph_sdf(g: Glyph, px: f32, py: f32) -> f32 {
        match g {
            Glyph::Play => sd_triangle(px, py, (11.0, 7.0), (11.0, 25.0), (25.0, 16.0)),
            Glyph::Pause => sd_box(px, py, 11.0, 16.0, 2.8, 9.0, 1.6)
                .min(sd_box(px, py, 21.0, 16.0, 2.8, 9.0, 1.6)),
            Glyph::Previous => sd_triangle(px, py, (24.0, 7.0), (24.0, 25.0), (10.0, 16.0))
                .min(sd_box(px, py, 7.0, 16.0, 1.8, 9.0, 0.9)),
            Glyph::Next => sd_triangle(px, py, (8.0, 7.0), (8.0, 25.0), (22.0, 16.0))
                .min(sd_box(px, py, 25.0, 16.0, 1.8, 9.0, 0.9)),
            Glyph::ShuffleOff | Glyph::ShuffleOn => {
                let s = sd_segment(px, py, 7.0, 9.0, 24.0, 23.0) - 1.7;
                let s2 = sd_segment(px, py, 7.0, 23.0, 24.0, 9.0) - 1.7;
                let head1 = sd_triangle(px, py, (20.0, 18.0), (27.0, 26.0), (27.0, 16.0));
                let head2 = sd_triangle(px, py, (20.0, 14.0), (27.0, 6.0), (27.0, 16.0));
                s.min(s2).min(head1).min(head2)
            }
            Glyph::RepeatOff | Glyph::RepeatAll | Glyph::RepeatOne => {
                let ring = ((px - 16.0).hypot(py - 16.0) - 9.0).abs() - 1.8;
                // gap at the bottom so the arc reads as a cycle
                let gap = sd_box(px, py, 16.0, 27.0, 4.5, 5.0, 1.0);
                let head = sd_triangle(px, py, (20.0, 4.0), (27.0, 9.0), (21.0, 14.0));
                let mut d = ring.max(-gap).min(head);
                if g == Glyph::RepeatOne {
                    d = d.min(sd_box(px, py, 16.0, 18.0, 1.6, 5.0, 0.8));
                }
                d
            }
        }
    }

    fn glyph_alpha(g: Glyph, x: u32, y: u32) -> f32 {
        let px = x as f32 + 0.5;
        let py = y as f32 + 0.5;
        let dimmed = matches!(g, Glyph::ShuffleOff | Glyph::RepeatOff);
        let a = (0.5 - glyph_sdf(g, px, py)).clamp(0.0, 1.0);
        if dimmed { a * 0.45 } else { a }
    }

    fn make_hicon(g: Glyph) -> usize {
        unsafe {
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = 32;
            bmi.bmiHeader.biHeight = -32;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = 0; // BI_RGB
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let dib = CreateDIBSection(
                std::ptr::null_mut(),
                &bmi,
                0, // DIB_RGB_COLORS
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if dib.is_null() || bits.is_null() {
                return 0;
            }
            let out = bits as *mut u8;
            let mut mask_bits = [0u8; 32 * 4];
            for y in 0..32u32 {
                for x in 0..32u32 {
                    let a = glyph_alpha(g, x, y);
                    // soft dark disc behind the glyph so it reads on light taskbars
                    let dc = ((x as f32 + 0.5 - 16.0).powi(2) + (y as f32 + 0.5 - 16.0).powi(2)).sqrt();
                    let bg = ((15.5 - dc).clamp(0.0, 1.0) * 0.35) as u32;
                    let idx = ((y * 32 + x) * 4) as usize;
                    let ga = (a * 255.0) as u32;
                    // premultiplied white glyph over translucent black disc
                    let inv = 255 - ga;
                    let bgc = bg * inv / 255;
                    *out.add(idx) = (bgc) as u8; // B
                    *out.add(idx + 1) = (bgc) as u8; // G
                    *out.add(idx + 2) = ((bgc + ga).min(255)) as u8; // R (white core)
                    *out.add(idx + 3) = (bg + ga.saturating_sub(bg)) as u8;
                    if a > 0.5 {
                        mask_bits[(y * 4 + x / 8) as usize] |= 0x80 >> (x % 8);
                    }
                }
            }
            let mask = CreateBitmap(32, 32, 1, 1, mask_bits.as_ptr() as *const std::ffi::c_void);
            let info = ICONINFO {
                fIcon: 1,
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: dib,
            };
            let icon = CreateIconIndirect(&info);
            let _ = DeleteObject(dib as _);
            let _ = DeleteObject(mask as _);
            icon as usize
        }
    }

    fn wide_tip(s: &str) -> [u16; 260] {
        let mut a = [0u16; 260];
        for (i, ch) in s.encode_utf16().take(259).enumerate() {
            a[i] = ch;
        }
        a
    }

    pub fn update(state: &serde_json::Value) {
        let (ptr, hwnd, added) = {
            let st = state_lock().lock().unwrap_or_else(|e| e.into_inner());
            (st.ptr, st.hwnd, st.added)
        };
        if ptr == 0 || hwnd == 0 {
            return;
        }
        let has_track = state.get("hasTrack").and_then(|v| v.as_bool()).unwrap_or(false);
        let playing = state.get("playing").and_then(|v| v.as_bool()).unwrap_or(false);
        let has_next = state.get("hasNext").and_then(|v| v.as_bool()).unwrap_or(false);
        let shuffle = state.get("shuffle").and_then(|v| v.as_bool()).unwrap_or(false);
        let repeat = state.get("repeat").and_then(|v| v.as_str()).unwrap_or("off");
        let glyphs = [
            if shuffle { Glyph::ShuffleOn } else { Glyph::ShuffleOff },
            Glyph::Previous,
            if playing { Glyph::Pause } else { Glyph::Play },
            Glyph::Next,
            match repeat {
                "all" => Glyph::RepeatAll,
                "one" => Glyph::RepeatOne,
                _ => Glyph::RepeatOff,
            },
        ];
        let tips = [
            if shuffle { "Shuffle On" } else { "Shuffle" },
            "Previous",
            if playing { "Pause" } else { "Play" },
            "Next",
            match repeat {
                "all" => "Repeat All",
                "one" => "Repeat One",
                _ => "Repeat",
            },
        ];
        let mut icons: Vec<usize> = Vec::new();
        let mut buttons: Vec<THUMBBUTTON> = Vec::new();
        for (i, g) in glyphs.iter().enumerate() {
            let icon = make_hicon(*g);
            icons.push(icon);
            let disabled = !has_track || (i == 3 && !has_next);
            buttons.push(THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: (i + 1) as u32,
                iBitmap: 0,
                hIcon: icon as _,
                szTip: wide_tip(tips[i]),
                dwFlags: if disabled { THBF_DISABLED } else { 0 },
            });
        }
        let hr = unsafe {
            let obj = ptr as *mut std::ffi::c_void;
            if added {
                let f: ThumbBarFn = vtable_fn(obj, 16);
                f(obj, hwnd as HWND, buttons.len() as u32, buttons.as_ptr())
            } else {
                let f: ThumbBarFn = vtable_fn(obj, 15);
                f(obj, hwnd as HWND, buttons.len() as u32, buttons.as_ptr())
            }
        };
        let mut st = state_lock().lock().unwrap_or_else(|e| e.into_inner());
        for old in st.icons.drain(..) {
            if old != 0 {
                unsafe {
                    let _ = DestroyIcon(old as _);
                }
            }
        }
        st.icons = icons;
        if hr >= 0 && !added {
            st.added = true;
        }
    }

    fn state_lock() -> &'static Mutex<ThumbarState> {
        state()
    }
}

pub fn run() {
    tauri::Builder::default()
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    let settings = read_json_file(&store_path(window.app_handle(), "desktop-settings.json"));
                    if settings
                        .get("closeToTray")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                    {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
            }
        })
        .setup(|app| {
            let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("RustChord")
                .inner_size(1400.0, 900.0)
                .min_inner_size(900.0, 600.0)
                .initialization_script(INIT_JS)
                .build()?;
            let _ = window;
            scrobble::start_flush_timer(app.handle().clone());
            build_tray(app.handle())?;
            #[cfg(windows)]
            if let Ok(hwnd) = window.hwnd() {
                thumbar::install(unsafe { std::mem::transmute(hwnd) }, app.handle().clone());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            desktop_settings_get,
            desktop_settings_set,
            config_get,
            config_set,
            paths_root,
            downloads_save,
            downloads_save_lyrics,
            downloads_read_lyrics,
            downloads_save_animated_art,
            downloads_find_animated_art,
            downloads_exists,
            downloads_list,
            downloads_remove,
            downloads_reveal,
            playback_get,
            playback_set,
            playback_save_now,
            win_minimize,
            win_maximize,
            win_close,
            win_state,
            win_fullscreen,
            open_external,
            bridge_call,
            bridge_stream_start,
            bridge_stream_abort,
            yt_signin_window,
            discord_signin_window,
            scrobble_snapshot,
            scrobble_set,
            scrobble_connect_lastfm,
            scrobble_cancel_lastfm,
            scrobble_connect_listenbrainz,
            scrobble_connect_resonance,
            scrobble_disconnect,
            scrobble_now_playing,
            scrobble_listen,
            discord_token_get,
            discord_gateway_status,
            spotify_signin_window,
            tray_update,
            exclusive_supported,
            exclusive_capabilities,
            exclusive_list_devices,
            exclusive_state,
            exclusive_start,
            exclusive_pause,
            exclusive_resume,
            exclusive_seek,
            exclusive_stop,
            connect_browse,
            connect_gateways,
            connect_interfaces,
            connect_hostname,
            connect_store_get,
            connect_store_set,
        ])
        .run(tauri::generate_context!())
        .expect("error while running RustChord");
}
