use crate::model::{SourceKind, Track};
use serde_json::Value;

/// Parse YouTube Music (WEB_REMIX) search/browse JSON into tracks.
/// Walks the tree looking for renderer items — robust across shelf layouts,
/// the same approach as upstream InnertubeParser. Tested against the real
/// 1.10.1 response fixtures bundled in tests/fixtures.
pub fn parse_tracks(root: &Value) -> Vec<Track> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    walk(root, &mut out, &mut seen);
    out
}

fn walk(v: &Value, out: &mut Vec<Track>, seen: &mut std::collections::HashSet<String>) {
    match v {
        Value::Object(map) => {
            if let Some(item) = map.get("musicResponsiveListItemRenderer") {
                if let Some(t) = track_from_responsive(item) {
                    if seen.insert(t.id.clone()) { out.push(t); }
                }
            }
            if let Some(item) = map.get("musicTwoRowItemRenderer") {
                if let Some(t) = track_from_tworow(item) {
                    if seen.insert(t.id.clone()) { out.push(t); }
                }
            }
            for child in map.values() { walk(child, out, seen); }
        }
        Value::Array(a) => { for c in a { walk(c, out, seen); } }
        _ => {}
    }
}

fn runs_text(v: &Value) -> String {
    // {"runs":[...]} or {"simpleText": "..."} or plain string
    if let Some(s) = v.as_str() { return s.to_string(); }
    if let Some(s) = v.get("simpleText").and_then(|x| x.as_str()) { return s.to_string(); }
    if let Some(runs) = v.get("runs").and_then(|x| x.as_array()) {
        return runs.iter().filter_map(|r| r.get("text").and_then(|t| t.as_str())).collect();
    }
    String::new()
}

fn video_id(v: &Value) -> Option<String> {
    // returns first watchEndpoint videoId found under v
    match v {
        Value::Object(map) => {
            if let Some(we) = map.get("navigationEndpoint").and_then(|n| n.get("watchEndpoint")) {
                if let Some(id) = we.get("videoId").and_then(|x| x.as_str()) { return Some(id.to_string()); }
            }
            if let Some(we) = map.get("watchEndpoint") {
                if let Some(id) = we.get("videoId").and_then(|x| x.as_str()) { return Some(id.to_string()); }
            }
            for c in map.values() { if let Some(id) = video_id(c) { return Some(id); } }
            None
        }
        Value::Array(a) => a.iter().find_map(video_id),
        _ => None,
    }
}

fn all_text_runs(v: &Value) -> Vec<String> {
    // Collect separator-delimited runs from flexibleColumns when present.
    let mut out = Vec::new();
    fn rec(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                if let Some(runs) = m.get("runs").and_then(|x| x.as_array()) {
                    out.push(runs.iter().filter_map(|r| r.get("text").and_then(|t| t.as_str())).collect::<String>());
                }
                for c in m.values() { rec(c, out); }
            }
            Value::Array(a) => for c in a { rec(c, out); },
            _ => {}
        }
    }
    rec(v, &mut out);
    out.retain(|s| !s.trim().is_empty());
    out
}

fn parse_duration_text(s: &str) -> f64 {
    let mut total = 0.0;
    for part in s.trim().split(':') {
        if let Ok(n) = part.trim().parse::<f64>() { total = total * 60.0 + n; }
    }
    total
}

fn thumb_url(v: &Value) -> String {
    // thumbnail.thumbnails[] — pick the largest-ish (last small ones are w60/w120;
    // request w540 via suffix swap when googleusercontent present)
    fn find(v: &Value) -> Option<String> {
        match v {
            Value::Object(m) => {
                if let Some(thumbs) = m.get("thumbnails").and_then(|x| x.as_array()) {
                    if let Some(last) = thumbs.last() {
                        if let Some(u) = last.get("url").and_then(|x| x.as_str()) { return Some(u.to_string()); }
                    }
                }
                for c in m.values() { if let Some(u) = find(c) { return Some(u); } }
                None
            }
            Value::Array(a) => a.iter().find_map(find),
            _ => None,
        }
    }
    let u = find(v).unwrap_or_default();
    // googleusercontent pattern ...=w60-h60-l90-rj -> request bigger for desktop
    if u.contains("=w") {
        if let Some(pos) = u.find("=w") {
            return format!("{}=w540-h540-l90-rj", &u[..pos]);
        }
    }
    u
}

fn track_from_responsive(item: &Value) -> Option<Track> {
    let id = video_id(item)?;
    let cols = item.get("flexColumns")?.as_array()?;
    if cols.is_empty() { return None; }
    let col_texts: Vec<String> = cols.iter().map(|c| all_text_runs(c).join(" ")).collect();
    let title = col_texts.first().cloned().unwrap_or_default();
    if title.is_empty() { return None; }
    // Second column typically "Song • Artist • Album • duration" (runs joined above)
    let second = col_texts.get(1).cloned().unwrap_or_default();
    let parts: Vec<&str> = second.split('•').map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    let artist = parts.get(1).copied().unwrap_or("").to_string();
    let mut duration = 0.0;
    for p in &parts {
        if p.contains(':') && p.chars().all(|c| c.is_ascii_digit() || c == ':') {
            duration = parse_duration_text(p);
        }
    }
    // fixedColumns often carries duration
    if duration == 0.0 {
        if let Some(fc) = item.get("fixedColumns").and_then(|x| x.as_array()) {
            if let Some(first) = fc.first() {
                let t = all_text_runs(first).join("");
                if t.contains(':') { duration = parse_duration_text(&t); }
            }
        }
    }
    Some(Track {
        id, title, artist,
        album: parts.get(2).copied().unwrap_or("").to_string(),
        duration_secs: duration,
        artwork_url: thumb_url(item),
        source: SourceKind::YouTube,
        ..Default::default()
    })
}

fn track_from_tworow(item: &Value) -> Option<Track> {
    let id = video_id(item)?;
    let title = item.get("title").map(runs_text).unwrap_or_default();
    if title.is_empty() { return None; }
    let subtitle = item.get("subtitle").map(runs_text).unwrap_or_default();
    let parts: Vec<&str> = subtitle.split('•').map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    Some(Track {
        id, title,
        artist: parts.first().copied().unwrap_or("").to_string(),
        album: parts.get(1).copied().unwrap_or("").to_string(),
        duration_secs: parts.iter().find(|p| p.contains(':')).map(|p| parse_duration_text(p)).unwrap_or(0.0),
        artwork_url: thumb_url(item),
        source: SourceKind::YouTube,
        ..Default::default()
    })
}

/// Typeahead suggestions (1.8: 15 results) from get_search_suggestions JSON.
pub fn parse_suggestions(root: &Value, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    fn rec(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                if let Some(runs) = m.get("suggestion") .and_then(|s| s.get("runs")) {
                    let t = runs_text(runs);
                    if !t.is_empty() { out.push(t); }
                }
                for c in m.values() { rec(c, out); }
            }
            Value::Array(a) => for c in a { rec(c, out); },
            _ => {}
        }
    }
    rec(root, &mut out);
    out.sort(); out.dedup();
    out.truncate(limit);
    out
}

/// A playlist/album reference from browse responses (Home shelves,
/// library landing, search). `id` is the browseId (VL… playlist, MPRE… album).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlaylistRef {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub artwork_url: String,
    pub kind: String, // playlist | album
}

fn browse_id(v: &Value) -> Option<String> {
    match v {
        Value::Object(map) => {
            if let Some(be) = map.get("navigationEndpoint").and_then(|n| n.get("browseEndpoint")) {
                if let Some(id) = be.get("browseId").and_then(|x| x.as_str()) { return Some(id.to_string()); }
            }
            if let Some(be) = map.get("browseEndpoint") {
                if let Some(id) = be.get("browseId").and_then(|x| x.as_str()) { return Some(id.to_string()); }
            }
            for c in map.values() { if let Some(id) = browse_id(c) { return Some(id); } }
            None
        }
        Value::Array(a) => a.iter().find_map(browse_id),
        _ => None,
    }
}

/// Parse playlist/album cards from any browse/search/home JSON.
/// Home structure changes between InnerTube versions; this walks renderers
/// generically (same robustness rule as parse_tracks) instead of assuming
/// one shelf layout.
pub fn parse_playlists(root: &Value) -> Vec<PlaylistRef> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    fn walk(v: &Value, out: &mut Vec<PlaylistRef>, seen: &mut std::collections::HashSet<String>) {
        match v {
            Value::Object(map) => {
                for key in ["musicResponsiveListItemRenderer", "musicTwoRowItemRenderer"] {
                    if let Some(item) = map.get(key) {
                        if let Some(id) = browse_id(item) {
                            let kind = if id.starts_with("MPRE") { "album" } else if id.starts_with("VL") { "playlist" } else { continue; };
                            if seen.insert(id.clone()) {
                                let texts = all_text_runs(item);
                                let title = texts.first().cloned().unwrap_or_default();
                                let subtitle = texts.get(1).cloned().unwrap_or_default();
                                if !title.is_empty() {
                                    out.push(PlaylistRef { id, title, subtitle, artwork_url: thumb_url(item), kind: kind.to_string() });
                                }
                            }
                        }
                    }
                }
                for c in map.values() { walk(c, out, seen); }
            }
            Value::Array(a) => for c in a { walk(c, out, seen); },
            _ => {}
        }
    }
    walk(root, &mut out, &mut seen);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_real_fixture_search_songs() {
        let raw = include_str!("../tests/fixtures/search-songs.json");
        let v: Value = serde_json::from_str(raw).expect("fixture must be valid JSON");
        let tracks = parse_tracks(&v);
        assert!(tracks.len() >= 10, "expected many tracks, got {}", tracks.len());
        assert!(tracks.iter().all(|t| !t.id.is_empty() && !t.title.is_empty()));
        assert!(tracks.iter().any(|t| t.duration_secs > 0.0), "durations parsed");
    }
    #[test]
    fn parses_home_fixture_cards_despite_layout() {
        // Home layout changes often between InnerTube versions. The captured
        // 1.10.1 home fixture is shelf-based: 0 direct videoIds, many
        // browseIds (albums/playlists). The walker must find those cards;
        // live responses additionally carry playable tracks (verified
        // separately against music.youtube.com).
        let raw = include_str!("../tests/fixtures/browse-home.json");
        let v: Value = serde_json::from_str(raw).expect("valid fixture");
        let cards = parse_playlists(&v);
        assert!(cards.len() >= 5, "home cards got {}", cards.len());
        assert!(cards.iter().all(|c| !c.title.is_empty() && !c.id.is_empty()));
        assert!(cards.iter().any(|c| !c.artwork_url.is_empty()), "card artwork parsed");
    }
    #[test]
    fn parses_playlist_fixture_cards_or_tracks() {
        let raw = include_str!("../tests/fixtures/browse-playlist.json");
        let v: Value = serde_json::from_str(raw).expect("valid fixture");
        let tracks = parse_tracks(&v);
        assert!(tracks.len() >= 5, "playlist tracks got {}", tracks.len());
    }
    #[test]
    fn parses_real_fixture_search_all() {
        let raw = include_str!("../tests/fixtures/search-all.json");
        let v: Value = serde_json::from_str(raw).expect("valid fixture");
        let tracks = parse_tracks(&v);
        assert!(tracks.len() >= 10, "got {}", tracks.len());
    }
}
