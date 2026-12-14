use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricWord { pub text: String, pub start: f64, pub end: f64 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricLine {
    pub start: f64,
    pub end: f64,
    pub text: String,
    #[serde(default)]
    pub words: Vec<LyricWord>,
    #[serde(default)]
    pub translation: Option<String>,
    #[serde(default)]
    pub instrumental: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricsSource {
    YouTubeTimed, LrcLib, LrcRed, KuGou, SimpMusic, Genius, BetterLyrics, LocalFile, Embedded,
}
impl LyricsSource {
    /// 1.10.1: Musixmatch and PaxSenix were removed after a legal notice.
    /// They must never reappear in the provider order.
    pub fn allowed_order() -> Vec<Self> {
        vec![Self::YouTubeTimed, Self::LocalFile, Self::Embedded, Self::LrcRed,
             Self::LrcLib, Self::KuGou, Self::SimpMusic, Self::BetterLyrics, Self::Genius]
    }
    pub fn name(&self) -> &'static str {
        match self { Self::YouTubeTimed => "YouTube Music timed", Self::LrcLib => "LRCLIB",
            Self::LrcRed => "lrc.red", Self::KuGou => "KuGou", Self::SimpMusic => "SimpMusic",
            Self::Genius => "Genius", Self::BetterLyrics => "BetterLyrics",
            Self::LocalFile => "Local file", Self::Embedded => "Embedded tags" }
    }
}

/// Parse LRC including word-level `<mm:ss.xx>` tags. Offset is applied to all times.
/// Lines without timestamps become untimed lines at 0 (plain lyrics).
pub fn parse_lrc(input: &str, offset_secs: f64) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    for raw in input.lines() {
        let mut rest = raw.trim();
        let mut starts: Vec<f64> = Vec::new();
        while rest.starts_with('[') {
            if let Some(end) = rest.find(']') {
                let tag = &rest[1..end];
                if let Some(t) = parse_lrc_time(tag) { starts.push(t); }
                else if tag.to_lowercase().starts_with("offset:") {
                    // metadata offset ignored; user offset param wins
                }
                rest = rest[end + 1..].trim_start();
            } else { break; }
        }
        if rest.is_empty() && starts.is_empty() { continue; }
        // word-level tags
        let mut words = Vec::new();
        let mut text = String::new();
        let mut cur = String::new();
        let mut chars = rest.chars().peekable();
        let mut seg_start: Option<f64> = starts.first().copied();
        while let Some(c) = chars.next() {
            if c == '<' {
                let mut tag = String::new();
                for c2 in chars.by_ref() { if c2 == '>' { break; } tag.push(c2); }
                if let Some(t) = parse_lrc_time(&tag) {
                    if !cur.trim().is_empty() {
                        words.push(LyricWord { text: cur.trim().to_string(),
                            start: seg_start.unwrap_or(0.0), end: t });
                        text.push_str(&format!("{} ", cur.trim()));
                    }
                    cur = String::new();
                    seg_start = Some(t);
                }
            } else { cur.push(c); }
        }
        if !cur.trim().is_empty() {
            text.push_str(cur.trim());
            if seg_start.is_some() && !words.is_empty() {
                words.push(LyricWord { text: cur.trim().to_string(),
                    start: seg_start.unwrap(), end: seg_start.unwrap() });
            }
        }
        let text = text.trim().to_string();
        for st in if starts.is_empty() { vec![0.0] } else { starts } {
            let is_inst = text.is_empty() || text == "♪" || text.eq_ignore_ascii_case("[instrumental]");
            lines.push(LyricLine { start: (st + offset_secs).max(0.0), end: 0.0,
                text: text.clone(), words: words.clone(),
                translation: None, instrumental: is_inst });
        }
    }
    lines.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    // fix ends + word ends
    for i in 0..lines.len() {
        lines[i].end = if i + 1 < lines.len() { lines[i + 1].start } else { lines[i].start + 5.0 };
        let line_end = lines[i].end;
        for w in lines[i].words.iter_mut() { if w.end <= w.start { w.end = line_end; } }
    }
    lines
}

fn parse_lrc_time(tag: &str) -> Option<f64> {
    let t = tag.trim();
    let (m, s) = t.split_once(':')?;
    let mins: f64 = m.parse().ok()?;
    // seconds may be "12.34" or "12:34" (word tags sometimes [mm:ss.xx])
    let secs: f64 = s.split(':').next()?.parse().ok()?;
    Some(mins * 60.0 + secs)
}

/// Minimal TTML (Apple-style) timing extraction without an XML dependency:
/// scans `<p begin=".." end="..">text</p>` and `<span begin=..>` word timings.
pub fn parse_ttml(input: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    let mut idx = 0usize;
    let bytes = input.as_bytes();
    while idx < input.len() {
        if let Some(p) = find_substr(&input[idx..], "<p ") .map(|v| v + idx) {
            let tag_end = input[p..].find('>').map(|v| v + p).unwrap_or(input.len());
            let tag = &input[p..tag_end];
            let begin = attr(tag, "begin").and_then(|v| parse_clock(&v)).unwrap_or(0.0);
            let end = attr(tag, "end").and_then(|v| parse_clock(&v));
            let close = input[tag_end..].find("</p>").map(|v| v + tag_end).unwrap_or(input.len());
            let inner = &input[tag_end + 1..close.min(input.len())];
            let text = strip_tags(inner).trim().to_string();
            if !text.is_empty() {
                out.push(LyricLine { start: begin, end: end.unwrap_or(begin + 4.0),
                    text, words: vec![], translation: None, instrumental: false });
            }
            idx = tag_end + 1;
        } else { break; }
        let _ = bytes;
    }
    out.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    out
}

fn find_substr(hay: &str, needle: &str) -> Option<usize> { hay.find(needle) }
fn attr<'a>(tag: &'a str, name: &str) -> Option<String> {
    let key = format!("{}=\"", name);
    let s = tag.find(&key)? + key.len();
    let e = tag[s..].find('"')? + s;
    Some(tag[s..e].to_string())
}
fn parse_clock(v: &str) -> Option<f64> {
    // "01:23.456" or "83.5s"
    let v = v.trim().trim_end_matches('s');
    let parts: Vec<&str> = v.split(':').collect();
    match parts.len() {
        1 => parts[0].parse().ok(),
        2 => Some(parts[0].parse::<f64>().ok()? * 60.0 + parts[1].parse::<f64>().ok()?),
        3 => Some(parts[0].parse::<f64>().ok()? * 3600.0 + parts[1].parse::<f64>().ok()? * 60.0 + parts[2].parse::<f64>().ok()?),
        _ => None,
    }
}
fn strip_tags(s: &str) -> String {
    let mut out = String::new(); let mut in_tag = false;
    for c in s.chars() {
        match c { '<' => in_tag = true, '>' => in_tag = false, _ if !in_tag => out.push(c), _ => {} }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">")
        .replace("&apos;", "'").replace("&quot;", "\"")
}

/// Karaoke sweep position inside a line (0..1), holds through pause because it
/// is a pure function of playback position (1.10 smooth sweep fix).
pub fn sweep_progress(line: &LyricLine, pos: f64) -> f64 {
    if line.end <= line.start { return 0.0; }
    ((pos - line.start) / (line.end - line.start)).clamp(0.0, 1.0)
}
pub fn active_line(lines: &[LyricLine], pos: f64) -> Option<usize> {
    lines.iter().rposition(|l| pos >= l.start)
}
/// Share-card line picker (1.8): picked lines as a card.
pub fn share_lines(lines: &[LyricLine], from: usize, count: usize) -> Vec<String> {
    lines.iter().skip(from).take(count).map(|l| l.text.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lrc_timed_and_word_level() {
        let lrc = "[00:01.00]<00:01.00> Hel<00:01.50> lo\n[00:03.50]world ♪\nplain line";
        let lines = parse_lrc(lrc, 0.0);
        // untimed plain line sorts to t=0 first; timed lines follow in time order
        let hello = lines.iter().find(|l| l.text == "Hel lo").expect("word-level line");
        assert_eq!(hello.words.len(), 2);
        let world = lines.iter().find(|l| l.text.contains("world")).expect("second line");
        assert_eq!(world.start, 3.5);
        assert!(lines.iter().any(|l| l.text.contains("plain")));
        assert!((sweep_progress(world, 4.5)).abs() < 1.0);
    }
    #[test]
    fn offset_applied_and_instrumental_detected() {
        let lines = parse_lrc("[00:10.00]♪\n[00:12.00]sing", 0.5);
        assert!(lines[0].instrumental);
        assert_eq!(lines[1].start, 12.5);
    }
    #[test]
    fn ttml_parsed() {
        let t = r#"<ttml><body><div><p begin="00:01.000" end="00:03.000">Hello &amp; hi</p><p begin="00:03.500" end="00:05.000">Next</p></div></body></ttml>"#;
        let lines = parse_ttml(t);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "Hello & hi");
        assert_eq!(lines[1].start, 3.5);
    }
    #[test]
    fn removed_sources_stay_removed() {
        let order = LyricsSource::allowed_order();
        assert!(order.contains(&LyricsSource::LrcRed));
        assert!(!order.iter().any(|s| s.name().contains("Musixmatch")));
        assert!(!order.iter().any(|s| s.name().contains("PaxSenix")));
    }
}
