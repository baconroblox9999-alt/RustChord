//! C ABI for WinUI 3 (P/Invoke). One generic JSON dispatcher keeps the surface
//! tiny and old-PC friendly: no per-function marshalling, no COM.
//! Request:  {"cmd":"...","args":{...}}
//! Response: {"ok":true,"result":...} | {"ok":false,"error":"..."}
//! The returned string is owned by the library; free with bc_free_string.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};

fn dispatch(req: &str) -> String {
    let v: serde_json::Value = match serde_json::from_str(req) {
        Ok(v) => v,
        Err(e) => return err(&format!("bad json: {e}")),
    };
    let cmd = v.get("cmd").and_then(|c| c.as_str()).unwrap_or("");
    let args = v.get("args").cloned().unwrap_or(serde_json::Value::Null);
    let get = |k: &str| args.get(k);
    let s = |k: &str| get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let f = |k: &str| get(k).and_then(|x| x.as_f64()).unwrap_or(0.0);
    let result: Result<serde_json::Value, String> = (|| {
        Ok(match cmd {
            "version" => serde_json::json!({"app":"BitChord","core":"1.10.3","ui":"WinUI3"}),
            "normalize" => serde_json::json!({"key": crate::model::normalize_match_key(&s("text"))}),
            "parse_lrc" => {
                let lines = crate::lyrics::parse_lrc(&s("text"), f("offset"));
                serde_json::to_value(lines).map_err(|e| e.to_string())?
            }
            "parse_ttml" => {
                let lines = crate::lyrics::parse_ttml(&s("text"));
                serde_json::to_value(lines).map_err(|e| e.to_string())?
            }
            "parse_search" => {
                let root: serde_json::Value = serde_json::from_str(&s("json")).map_err(|e| e.to_string())?;
                let tracks = crate::innertube::parse_tracks(&root);
                serde_json::to_value(tracks).map_err(|e| e.to_string())?
            }
            "parse_playlists" => {
                let root: serde_json::Value = serde_json::from_str(&s("json")).map_err(|e| e.to_string())?;
                let cards = crate::innertube::parse_playlists(&root);
                serde_json::to_value(cards).map_err(|e| e.to_string())?
            }
            "parse_suggestions" => {
                let root: serde_json::Value = serde_json::from_str(&s("json")).map_err(|e| e.to_string())?;
                let lim = get("limit").and_then(|x| x.as_u64()).unwrap_or(15) as usize;
                serde_json::json!({"items": crate::innertube::parse_suggestions(&root, lim)})
            }
            "lyrics_sources" => serde_json::json!({"items": crate::lyrics::LyricsSource::allowed_order().iter().map(|x| x.name()).collect::<Vec<_>>() }),
            "plan_transition" => {
                let p = crate::services::plan_transition(f("cur_dur"), f("next_dur"), f("bpm_a"), f("bpm_b"), f("rms_a"), f("rms_b"), f("crossfade"));
                serde_json::to_value(p).map_err(|e| e.to_string())?
            }
            "peaking_biquad" => {
                let bq = crate::services::peaking_biquad(f("freq"), if f("q") == 0.0 { 0.7 } else { f("q") }, f("gain_db"), if f("sample_rate") == 0.0 { 48000.0 } else { f("sample_rate") });
                serde_json::to_value(bq).map_err(|e| e.to_string())?
            }
            "limiter_gain" => serde_json::json!({"gain": crate::services::limiter_gain(f("peak"), f("ceiling"))}),
            "match_score" => {
                let cand: crate::model::Track = serde_json::from_value(get("candidate").cloned().unwrap_or(serde_json::Value::Null)).map_err(|e| e.to_string())?;
                serde_json::json!({"score": crate::services::match_score(&s("title"), &s("artist"), f("duration"), &cand)})
            }
            "addon_url_allowed" => {
                match crate::services::addon_url_allowed(&s("url"), &s("credential_origin")) {
                    Ok(u) => serde_json::json!({"allowed": true, "url": u}),
                    Err(e) => serde_json::json!({"allowed": false, "error": e}),
                }
            }
            "sha256" => serde_json::json!({"hex": crate::services::sha256_hex(s("text").as_bytes())}),
            "md5" => serde_json::json!({"hex": crate::services::md5_hex(&s("text"))}),
            "sleep_gain" => serde_json::json!({"gain": crate::settings::sleep_timer_gain(f("remaining"), f("fade"))}),
            "default_settings" => serde_json::to_value(crate::settings::Settings::default()).map_err(|e| e.to_string())?,
            "party_invite_code" => serde_json::json!({"code": crate::services::PartyState::parse_invite(&s("url"))}),
            // ---- stateful queue (whole-state JSON round-trip; queue is small on desktop) ----
            "queue_new" => {
                let tracks: Vec<crate::model::Track> = serde_json::from_str(&s("tracks_json")).map_err(|e| e.to_string())?;
                let q = crate::queue::Queue::new(tracks, crate::queue::QueueTier::Explicit);
                serde_json::json!({"state": serde_json::to_value(&q).map_err(|e| e.to_string())?, "current": q.current_track()})
            }
            "queue_advance" => {
                let mut q: crate::queue::Queue = serde_json::from_value(get("state").cloned().unwrap_or(serde_json::Value::Null)).map_err(|e| e.to_string())?;
                let step = get("step").and_then(|x| x.as_i64()).unwrap_or(1) as i32;
                let _ = q.advance(step);
                serde_json::json!({"state": serde_json::to_value(&q).map_err(|e| e.to_string())?, "current": q.current_track()})
            }
            "queue_set_shuffle" => {
                let mut q: crate::queue::Queue = serde_json::from_value(get("state").cloned().unwrap_or(serde_json::Value::Null)).map_err(|e| e.to_string())?;
                q.set_shuffle(get("on").and_then(|x| x.as_bool()).unwrap_or(false), get("reseed").and_then(|x| x.as_u64()).unwrap_or(1));
                serde_json::json!({"state": serde_json::to_value(&q).map_err(|e| e.to_string())?, "current": q.current_track()})
            }
            "queue_play_next" => {
                let mut q: crate::queue::Queue = serde_json::from_value(get("state").cloned().unwrap_or(serde_json::Value::Null)).map_err(|e| e.to_string())?;
                let items: Vec<crate::model::Track> = serde_json::from_str(&s("tracks_json")).map_err(|e| e.to_string())?;
                q.play_next(items);
                serde_json::json!({"state": serde_json::to_value(&q).map_err(|e| e.to_string())?, "current": q.current_track()})
            }
            // ---- stats / Replay ----
            "stats_record" => {
                let mut st: crate::services::Stats = serde_json::from_value(get("state").cloned().unwrap_or(serde_json::json!({"events":[]}))).map_err(|e| e.to_string())?;
                let ev: crate::services::PlayEvent = serde_json::from_value(get("event").cloned().unwrap_or(serde_json::Value::Null)).map_err(|e| e.to_string())?;
                st.record(ev, f("duration"));
                serde_json::json!({"state": serde_json::to_value(&st).map_err(|e| e.to_string())?})
            }
            "stats_query" => {
                let st: crate::services::Stats = serde_json::from_value(get("state").cloned().unwrap_or(serde_json::json!({"events":[]}))).map_err(|e| e.to_string())?;
                let (from, to) = (get("from").and_then(|x| x.as_i64()).unwrap_or(0), get("to").and_then(|x| x.as_i64()).unwrap_or(i64::MAX));
                serde_json::json!({
                    "top_tracks": st.top_tracks(from, to, 30),
                    "top_artists": st.top_artists(from, to, 30),
                    "top_albums": st.top_albums(from, to, 30),
                    "minutes": st.total_minutes(from, to),
                    "daily": st.daily_minutes(from, to),
                })
            }
            // ---- downloads + cache ----
            "dl_enqueue" => {
                let mut dq: crate::downloads::DownloadQueue = serde_json::from_value(get("state").cloned().unwrap_or(serde_json::json!({"items":[]}))).map_err(|e| e.to_string())?;
                let item: crate::downloads::DownloadItem = serde_json::from_value(get("item").cloned().unwrap_or(serde_json::Value::Null)).map_err(|e| e.to_string())?;
                let added = dq.enqueue(item);
                serde_json::json!({"state": serde_json::to_value(&dq).map_err(|e| e.to_string())?, "added": added})
            }
            "dl_verify" => {
                let mut dq: crate::downloads::DownloadQueue = serde_json::from_value(get("state").cloned().unwrap_or(serde_json::json!({"items":[]}))).map_err(|e| e.to_string())?;
                let st = dq.verify_or_restart(&s("id"), get("actual").and_then(|x| x.as_u64()).unwrap_or(0), get("expected").and_then(|x| x.as_u64()).unwrap_or(0));
                serde_json::json!({"state": serde_json::to_value(&dq).map_err(|e| e.to_string())?, "state_name": format!("{:?}", st)})
            }
            "cache_insert" => {
                let mut c: crate::downloads::ByteBudgetCache = serde_json::from_value(get("state").cloned().unwrap_or(serde_json::Value::Null)).map_err(|e| e.to_string())?;
                c.insert(&s("id"), get("size").and_then(|x| x.as_u64()).unwrap_or(0));
                serde_json::json!({"state": serde_json::to_value(&c).map_err(|e| e.to_string())?})
            }
            _ => return Err(format!("unknown cmd: {cmd}")),
        })
    })();
    match result {
        Ok(r) => format!("{{\"ok\":true,\"result\":{}}}", r),
        Err(e) => err(&e),
    }
}

fn err(e: &str) -> String { format!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(e).unwrap_or_else(|_| "\"error\"".into())) }

/// # Safety: `req` must be a valid NUL-terminated UTF-8 C string (or null).
#[no_mangle]
pub extern "C" fn bc_dispatch(req: *const c_char) -> *mut c_char {
    let text = if req.is_null() { "{}".to_string() } else { unsafe { CStr::from_ptr(req) }.to_string_lossy().into_owned() };
    let out = dispatch(&text);
    CString::new(out).map(|c| c.into_raw()).unwrap_or_else(|_| CString::new("{}").unwrap().into_raw())
}

/// # Safety: `p` must come from bc_dispatch (or be null).
#[no_mangle]
pub extern "C" fn bc_free_string(p: *mut c_char) {
    if !p.is_null() { unsafe { drop(CString::from_raw(p)); } }
}

/// Cheap liveness/version probe without allocation churn.
#[no_mangle]
pub extern "C" fn bc_core_version() -> c_int { 1_10_03 }

#[cfg(test)]
mod tests {
    use super::dispatch;
    #[test]
    fn dispatch_roundtrips() {
        let r = dispatch(r#"{"cmd":"normalize","args":{"text":"Sơn Tùng"}}"#);
        assert!(r.contains("son tung"), "{r}");
        let r = dispatch(r#"{"cmd":"nope"}"#);
        assert!(r.contains("\"ok\":false"));
        let r = dispatch(r#"{"cmd":"parse_lrc","args":{"text":"[00:01.00]hi"}}"#);
        assert!(r.contains("hi"), "{r}");
    }
}
