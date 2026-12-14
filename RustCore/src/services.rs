use crate::model::{normalize_match_key, Track};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ---------- Listening stats / Replay (1.8 wording, 1.10 Replay Year, 1.10.1 remote counts) ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayEvent {
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub secs_listened: f64,
    pub timestamp: i64, // unix secs
    #[serde(default)]
    pub counted: bool, // >= 50% or >= 240s rule
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Stats {
    pub events: Vec<PlayEvent>,
}

impl Stats {
    pub fn record(&mut self, mut e: PlayEvent, duration_secs: f64) {
        e.counted = duration_secs > 0.0 && (e.secs_listened >= duration_secs * 0.5 || e.secs_listened >= 240.0);
        self.events.push(e);
    }
    fn counted_in(&self, from: i64, to: i64) -> Vec<&PlayEvent> {
        self.events.iter().filter(|e| e.counted && e.timestamp >= from && e.timestamp < to).collect()
    }
    pub fn top_tracks(&self, from: i64, to: i64, n: usize) -> Vec<(String, String, usize)> {
        let mut m: HashMap<(String, String), usize> = HashMap::new();
        for e in self.counted_in(from, to) { *m.entry((e.title.clone(), e.artist.clone())).or_insert(0) += 1; }
        let mut v: Vec<_> = m.into_iter().map(|((t, a), c)| (t, a, c)).collect();
        v.sort_by(|a, b| b.2.cmp(&a.2));
        v.truncate(n); v
    }
    pub fn top_artists(&self, from: i64, to: i64, n: usize) -> Vec<(String, usize)> {
        let mut m: HashMap<String, usize> = HashMap::new();
        for e in self.counted_in(from, to) { *m.entry(e.artist.clone()).or_insert(0) += 1; }
        let mut v: Vec<_> = m.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1)); v.truncate(n); v
    }
    pub fn top_albums(&self, from: i64, to: i64, n: usize) -> Vec<(String, String, usize)> {
        let mut m: HashMap<(String, String), usize> = HashMap::new();
        for e in self.counted_in(from, to) { *m.entry((e.album.clone(), e.artist.clone())).or_insert(0) += 1; }
        let mut v: Vec<_> = m.into_iter().map(|((t, a), c)| (t, a, c)).collect();
        v.sort_by(|a, b| b.2.cmp(&a.2)); v.truncate(n); v
    }
    /// Weekly "This week" mode (1.8.1) and Replay Year totals.
    pub fn total_minutes(&self, from: i64, to: i64) -> f64 {
        self.counted_in(from, to).iter().map(|e| e.secs_listened).sum::<f64>() / 60.0
    }
    pub fn daily_minutes(&self, from: i64, to: i64) -> Vec<(i64, f64)> {
        let mut m: HashMap<i64, f64> = HashMap::new();
        for e in self.counted_in(from, to) {
            *m.entry(e.timestamp - e.timestamp.rem_euclid(86400)).or_insert(0.0) += e.secs_listened / 60.0;
        }
        let mut v: Vec<_> = m.into_iter().collect(); v.sort_by_key(|e| e.0); v
    }
}

// ---------- Scrobbling (1.10.1: offline queue) ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScrobblePending { pub artist: String, pub track: String, pub timestamp: i64, pub service: String }

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Scrobbler {
    pub lastfm_enabled: bool,
    pub listenbrainz_enabled: bool,
    pub pending: Vec<ScrobblePending>,
}
impl Scrobbler {
    pub fn submit(&mut self, artist: &str, track: &str, ts: i64) {
        if self.lastfm_enabled { self.pending.push(ScrobblePending { artist: artist.into(), track: track.into(), timestamp: ts, service: "lastfm".into() }); }
        if self.listenbrainz_enabled { self.pending.push(ScrobblePending { artist: artist.into(), track: track.into(), timestamp: ts, service: "listenbrainz".into() }); }
    }
    /// On reconnect: returns queued items and clears them only if `delivered`.
    pub fn flush(&mut self, delivered: bool) -> Vec<ScrobblePending> {
        if delivered { std::mem::take(&mut self.pending) } else { self.pending.clone() }
    }
}
pub fn md5_hex(s: &str) -> String {
    use md5::Digest;
    format!("{:x}", md5::Md5::digest(s.as_bytes()))
}
/// Last.fm auth signature: md5(method+api_key+token) style, kept simple & testable.
pub fn lastfm_sign(params_sorted: &str, secret: &str) -> String { md5_hex(&format!("{}{}", params_sorted, secret)) }

// ---------- Track matching: Spotify import (1.8) + addon matching ----------

fn strip_feat(s: &str) -> String {
    let low = s.to_lowercase();
    for marker in [" feat.", " ft.", " featuring ", " (feat", " [feat"] {
        if let Some(pos) = low.find(marker) { return s[..pos].trim().to_string(); }
    }
    s.to_string()
}
fn strip_brackets(s: &str) -> String {
    // Drop bracketed suffixes (CJK translations etc.) for the *key* only.
    let mut out = String::new();
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '(' | '[' | '（' | '【' => { depth += 1; out.push(' '); }
            ')' | ']' | '）' | '】' => { depth -= 1; }
            _ if depth <= 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// Score 0..1 how well `candidate` matches a Spotify/addon reference track.
pub fn match_score(title: &str, artist: &str, duration_secs: f64, cand: &Track) -> f64 {
    let rt = normalize_match_key(&strip_brackets(&strip_feat(title)));
    let ct = normalize_match_key(&strip_brackets(&strip_feat(&cand.title)));
    let ra = normalize_match_key(&strip_feat(artist));
    let ca = normalize_match_key(&strip_feat(&cand.artist));
    let title_score = if rt == ct { 0.55 } else if token_overlap(&rt, &ct) > 0.7 { 0.45 } else { token_overlap(&rt, &ct) * 0.55 };
    let artist_score = if ra.is_empty() { 0.15 } else if ca.contains(&ra) || ra.contains(&ca) { 0.30 } else { token_overlap(&ra, &ca) * 0.30 };
    let dur_score = if duration_secs > 0.0 && cand.duration_secs > 0.0 {
        let d = (duration_secs - cand.duration_secs).abs();
        if d <= 2.0 { 0.15 } else if d <= 5.0 { 0.10 } else if d <= 15.0 { 0.04 } else { 0.0 }
    } else { 0.0 };
    (title_score + artist_score + dur_score).min(1.0)
}
fn token_overlap(a: &str, b: &str) -> f64 {
    let sa: std::collections::HashSet<&str> = a.split_whitespace().collect();
    let sb: std::collections::HashSet<&str> = b.split_whitespace().collect();
    if sa.is_empty() || sb.is_empty() { return 0.0; }
    sa.intersection(&sb).count() as f64 / sa.union(&sb).count() as f64
}
pub fn pick_best<'a>(title: &str, artist: &str, dur: f64, cands: &'a [Track]) -> Option<&'a Track> {
    cands.iter().max_by(|x, y| match_score(title, artist, dur, x).partial_cmp(&match_score(title, artist, dur, y)).unwrap_or(std::cmp::Ordering::Equal))
}

// ---------- Automix / crossfade / loudness / loop-mix (1.8-1.10) ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransitionPlan {
    pub fade_out_at: f64,   // secs into current track
    pub fade_in_at: f64,    // secs into next track (usually 0)
    pub crossfade_secs: f64,
    pub gain_db: f64,       // loudness match compensation
    pub loop_mix: bool,
    pub tempo_from: f64,
    pub tempo_to: f64,
}

pub fn loudness_gain_db(current_rms_db: f64, next_rms_db: f64) -> f64 {
    (current_rms_db - next_rms_db).clamp(-12.0, 12.0)
}

/// Plan a transition without audio decoding: uses durations + analysis hints.
/// Outro starts ~12s before track end (or at 65% for short tracks), clamped so
/// the fade never exceeds 12s on old hardware (CPU-light default, 1.10 fixes).
pub fn plan_transition(cur_dur: f64, next_dur: f64, bpm_a: f64, bpm_b: f64, rms_a: f64, rms_b: f64, user_crossfade: f64) -> TransitionPlan {
    let xf = user_crossfade.clamp(0.0, 12.0);
    let outro_len = (cur_dur * 0.10).clamp(4.0, 12.0).min(xf.max(4.0));
    let fade_out_at = (cur_dur - outro_len).max(0.0);
    let loop_mix = bpm_a > 0.0 && bpm_b > 0.0 && (bpm_a - bpm_b).abs() / bpm_a < 0.08 && cur_dur > 60.0 && next_dur > 60.0;
    TransitionPlan {
        fade_out_at,
        fade_in_at: 0.0,
        crossfade_secs: xf,
        gain_db: loudness_gain_db(rms_a, rms_b),
        loop_mix,
        tempo_from: bpm_a,
        tempo_to: bpm_b,
    }
}

/// Repeat-all must not crossfade a song into itself (1.10.1).
pub fn crossfade_allowed(same_track: bool, repeat_one: bool) -> bool { !same_track && !repeat_one }

// ---------- Equalizer biquad (peaking) + peak limiter maths ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Biquad { pub b0: f64, pub b1: f64, pub b2: f64, pub a1: f64, pub a2: f64 }

pub fn peaking_biquad(freq: f64, q: f64, gain_db: f64, sample_rate: f64) -> Biquad {
    let a = 10f64.powf(gain_db / 40.0);
    let w0 = 2.0 * std::f64::consts::PI * freq / sample_rate;
    let alpha = w0.sin() / (2.0 * q);
    let cos = w0.cos();
    let b0 = 1.0 + alpha * a; let b1 = -2.0 * cos; let b2 = 1.0 - alpha * a;
    let a0 = 1.0 + alpha / a; let a1 = -2.0 * cos; let a2 = 1.0 - alpha / a;
    Biquad { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 }
}

/// Soft limiter: gain reduction needed so peak stays under ceiling (0..1).
pub fn limiter_gain(peak: f64, ceiling: f64) -> f64 {
    if peak <= ceiling || peak <= 0.0 { 1.0 } else { ceiling / peak }
}

// ---------- Listen Together party (1.8 shared queue, 1.10.1 token) ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartyState {
    pub code: String,
    pub is_host: bool,
    pub member_token: String, // required to (re)join (1.10.1)
    pub shared_upcoming: Vec<Track>,
    pub personal_queue: Vec<Track>, // kept aside, never merged into shared
}
impl PartyState {
    pub fn parse_invite(url: &str) -> Option<String> {
        // bitchord://party/ABC123, https://host/party/ABC123?t=...,
        // or the web share link https://host/invite/ABC123
        for marker in ["/invite/", "party/"] {
            if let Some(pos) = url.find(marker) {
                let rest = &url[pos + marker.len()..];
                let code: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '-').collect();
                if code.len() >= 4 { return Some(code); }
            }
        }
        None
    }
    pub fn can_join(&self) -> bool { !self.member_token.trim().is_empty() }
    pub fn add_shared(&mut self, t: Track) { self.shared_upcoming.push(t); }
}

// ---------- Addon/module security (1.10.1) ----------

/// Modules/addons may not reach the home network, and credentials must never be
/// forwarded to a different origin. Returns Err(reason) when blocked.
pub fn addon_url_allowed(url: &str, credential_origin: &str) -> Result<String, String> {
    let lower = url.to_lowercase();
    for bad in ["localhost", "127.0.0.1", "0.0.0.0", "[::1]", "192.168.", "10.", "172.16.", "172.17.", "172.18.", "172.19.", "172.2", "172.30.", "172.31.", "169.254."] {
        if lower.contains(bad) { return Err(format!("blocked private/loopback destination: {}", bad)); }
    }
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return Err("only http(s) addon URLs allowed".into());
    }
    if !credential_origin.is_empty() {
        let origin_of = |u: &str| -> String {
            let u = u.trim_end_matches('/');
            match u.find("://") { Some(i) => u[..].split('/').take(3).collect::<Vec<_>>().join("/"), None => u.to_string() }
        };
        if origin_of(url) != origin_of(credential_origin) {
            return Err("credentials are never forwarded cross-origin".into());
        }
    }
    Ok(url.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddonManifest {
    pub id: String,
    pub name: String,
    pub base_url: String,
    #[serde(default)]
    pub qualities: Vec<String>,
    #[serde(default)]
    pub allows_downloads: bool,
    #[serde(default)]
    pub allows_lossless: bool,
}

pub fn addon_can(fmt: &AddonManifest, want_download: bool, want_lossless: bool) -> bool {
    (!want_download || fmt.allows_downloads) && (!want_lossless || fmt.allows_lossless)
}

// ---------- Update verification (1.10.1 SHA-256 check) ----------

pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(data))
}
pub fn verify_update(bytes: &[u8], expected_sha256: &str, expected_size: u64) -> bool {
    bytes.len() as u64 == expected_size && sha256_hex(bytes).eq_ignore_ascii_case(expected_sha256)
}

// ---------- Backup manifest (1.10 Google Drive / WebDAV shapes; file export here) ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifest {
    pub app_version: String,
    pub created_unix: i64,
    pub playlists: Vec<crate::model::Playlist>,
    pub liked_ids: Vec<String>,
    pub settings_json: String,
    /// Credentials are NEVER included (1.10.1 privacy hardening).
    pub contains_credentials: bool,
}
impl BackupManifest {
    pub fn build(playlists: Vec<crate::model::Playlist>, liked_ids: Vec<String>, settings_json: String, now: i64) -> Self {
        Self { app_version: "1.10.2".into(), created_unix: now, playlists, liked_ids, settings_json, contains_credentials: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stats_replay_windows() {
        let mut s = Stats::default();
        for i in 0..3 {
            s.record(PlayEvent { track_id: format!("t{i}"), title: format!("Song{i}"), artist: "A".into(),
                album: "Alb".into(), secs_listened: 200.0, timestamp: 1_700_000_000 + i * 100, counted: false }, 210.0);
        }
        s.record(PlayEvent { track_id: "x".into(), title: "Skip".into(), artist: "B".into(), album: "X".into(),
            secs_listened: 5.0, timestamp: 1_700_000_500, counted: false }, 200.0);
        let top = s.top_tracks(0, i64::MAX, 10);
        assert_eq!(top.len(), 3);
        assert!(s.total_minutes(0, i64::MAX) > 9.0);
    }
    #[test]
    fn scrobble_offline_queue_survives_failed_flush() {
        let mut sc = Scrobbler { lastfm_enabled: true, listenbrainz_enabled: false, pending: vec![] };
        sc.submit("A", "T", 123);
        assert_eq!(sc.flush(false).len(), 1);
        assert_eq!(sc.pending.len(), 1, "not lost when offline");
        assert_eq!(sc.flush(true).len(), 1);
        assert!(sc.pending.is_empty());
        assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
    }
    #[test]
    fn spotify_matching_accent_and_feat() {
        let cand = Track::new("1", "Anh Đã Quen Với Cô Đơn", "Soobin");
        let mut c = cand.clone(); c.duration_secs = 214.0;
        let score = match_score("Anh Da Quen Voi Co Don (feat. X)", "Soobin Hoàng Sơn", 213.0, &c);
        assert!(score > 0.6, "score {score}");
        let bad = Track::new("2", "Totally Different", "Someone");
        assert!(match_score("Anh Da Quen", "Soobin", 214.0, &bad) < 0.3);
    }
    #[test]
    fn automix_and_eq() {
        let p = plan_transition(200.0, 180.0, 120.0, 122.0, -14.0, -11.0, 8.0);
        assert!(p.fade_out_at < 200.0 && p.crossfade_secs == 8.0);
        assert_eq!(p.gain_db, -3.0);
        assert!(p.loop_mix);
        assert!(!crossfade_allowed(true, false));
        let bq = peaking_biquad(1000.0, 0.7, 6.0, 48000.0);
        assert!(bq.b0.is_finite() && bq.a1.is_finite());
        assert_eq!(limiter_gain(2.0, 0.89), 0.445);
    }
    #[test]
    fn party_invite_and_token() {
        assert_eq!(PartyState::parse_invite("bitchord://party/AB12CD").as_deref(), Some("AB12CD"));
        assert!(PartyState::parse_invite("x://noparty").is_none());
        let mut p = PartyState { code: "AB12".into(), is_host: false, member_token: String::new(), shared_upcoming: vec![], personal_queue: vec![] };
        assert!(!p.can_join());
        p.member_token = "tok".into(); assert!(p.can_join());
    }
    #[test]
    fn addon_security_blocks_home_network_and_credential_leak() {
        assert!(addon_url_allowed("https://api.example.com/x", "").is_ok());
        assert!(addon_url_allowed("http://192.168.1.5/admin", "").is_err());
        assert!(addon_url_allowed("http://localhost:8080/", "").is_err());
        assert!(addon_url_allowed("https://evil.com/", "https://dav.example.com").is_err());
        assert!(addon_url_allowed("https://dav.example.com/file", "https://dav.example.com").is_ok());
    }
    #[test]
    fn update_sha_verification() {
        let data = b"hello bitchord";
        let h = sha256_hex(data);
        assert!(verify_update(data, &h, data.len() as u64));
        assert!(!verify_update(data, &h, 999));
        assert!(!verify_update(b"tampered", &h, 8));
    }
}
