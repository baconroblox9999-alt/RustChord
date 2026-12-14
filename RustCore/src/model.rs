use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: f64,
    pub artwork_url: String,
    #[serde(default)]
    pub source: SourceKind,
    /// Direct/local stream URL when known (addon, direct source, local file path).
    #[serde(default)]
    pub stream_url: String,
    #[serde(default)]
    pub is_video: bool,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default)]
    pub source_quality: String, // e.g. "FLAC 24bit/96kHz", "Opus ~256k"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SourceKind {
    #[default]
    YouTube,
    Local,
    Addon,
    Spotify,
    DirectSource,
    JioSaavn,
    Upload,
}

impl Track {
    pub fn new(id: &str, title: &str, artist: &str) -> Self {
        Self { id: id.into(), title: title.into(), artist: artist.into(), ..Default::default() }
    }
    pub fn match_key(&self) -> String { normalize_match_key(&format!("{} {}", self.title, self.artist)) }
}

/// Accent-insensitive, punctuation-insensitive key (1.10 song matching).
/// Keeps CJK characters (romanization is handled by callers supplying romaji
/// titles upstream; stripping diacritics must not destroy CJK text).
pub fn normalize_match_key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        // Simple Latin diacritic folding table (covers Vietnamese too).
        let folded = match ch {
            'à'|'á'|'ả'|'ã'|'ạ'|'ă'|'ằ'|'ắ'|'ẳ'|'ẵ'|'ặ'|'â'|'ầ'|'ấ'|'ẩ'|'ẫ'|'ậ'|'À'|'Á'|'Ả'|'Ã'|'Ạ'|'Ă'|'Ằ'|'Ắ'|'Ẳ'|'Ẵ'|'Ặ'|'Â'|'Ầ'|'Ấ'|'Ẩ'|'Ẫ'|'Ậ' => 'a',
            'è'|'é'|'ẻ'|'ẽ'|'ẹ'|'ê'|'ề'|'ế'|'ể'|'ễ'|'ệ'|'È'|'É'|'Ẻ'|'Ẽ'|'Ẹ'|'Ê'|'Ề'|'Ế'|'Ể'|'Ễ'|'Ệ' => 'e',
            'ì'|'í'|'ỉ'|'ĩ'|'ị'|'Ì'|'Í'|'Ỉ'|'Ĩ'|'Ị'|'ý'|'ỳ'|'ỷ'|'ỹ'|'ỵ'|'Ý'|'Ỳ'|'Ỷ'|'Ỹ'|'Ỵ' => 'i',
            'ò'|'ó'|'ỏ'|'õ'|'ọ'|'ô'|'ồ'|'ố'|'ổ'|'ỗ'|'ộ'|'ơ'|'ờ'|'ớ'|'ở'|'ỡ'|'ợ'|'Ò'|'Ó'|'Ỏ'|'Õ'|'Ọ'|'Ô'|'Ồ'|'Ố'|'Ổ'|'Ỗ'|'Ộ'|'Ơ'|'Ờ'|'Ớ'|'Ở'|'Ỡ'|'Ợ' => 'o',
            'ù'|'ú'|'ủ'|'ũ'|'ụ'|'ư'|'ừ'|'ứ'|'ử'|'ữ'|'ự'|'Ù'|'Ú'|'Ủ'|'Ũ'|'Ụ'|'Ư'|'Ừ'|'Ứ'|'Ử'|'Ữ'|'Ự' => 'u',
            'đ'|'Đ' => 'd',
            'ñ'|'Ñ' => 'n', 'ç'|'Ç' => 'c', 'ß' => 's',
            _ => ch,
        };
        if folded.is_alphanumeric() {
            for lc in folded.to_lowercase() { out.push(lc); }
        } else {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Playlist {
    pub id: String,
    pub title: String,
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub editable: bool,
}

impl Playlist {
    pub fn total_duration(&self) -> f64 { self.tracks.iter().map(|t| t.duration_secs).sum() }
    pub fn move_track(&mut self, from: usize, to: usize) -> bool {
        if from >= self.tracks.len() || to >= self.tracks.len() { return false; }
        let t = self.tracks.remove(from);
        self.tracks.insert(to, t);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalize_folds_vietnamese_and_accents() {
        assert_eq!(normalize_match_key("Sơn Tùng M-TP!"), "son tung m tp");
        assert_eq!(normalize_match_key("Beyoncé — Déjà Vu"), "beyonce deja vu");
        // CJK preserved
        assert_eq!(normalize_match_key("周杰倫 稻香"), "周杰倫 稻香");
    }
    #[test]
    fn playlist_reorder_and_total() {
        let mut p = Playlist { id: "1".into(), title: "x".into(), editable: true,
            tracks: vec![Track::new("a","A","x"), Track::new("b","B","y")] };
        p.tracks[0].duration_secs = 60.0; p.tracks[1].duration_secs = 30.0;
        assert_eq!(p.total_duration(), 90.0);
        assert!(p.move_track(0, 1));
        assert_eq!(p.tracks[0].id, "b");
        assert!(!p.move_track(9, 0));
    }
}
