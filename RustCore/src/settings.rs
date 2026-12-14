use serde::{Deserialize, Serialize};

/// User settings. Defaults favour old PCs (i5-2xxx class, no discrete GPU):
/// LiteMode ON disables Mica/blur/animations/canvas — the original 1.8 desktop
/// (Compose + Skia + bundled JVM, ~317MB installer) fails to load on such
/// machines; this build must not.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    // Performance (old-PC)
    pub lite_mode: bool,
    pub use_mica: bool,
    pub animations: bool,
    pub artwork_size_px: u32,
    pub hardware_accel: bool,
    // Playback
    pub crossfade_secs: f64,
    pub automix: bool,
    pub automix_performance: String, // Efficient | Balanced | Performance (1.5.1)
    pub gapless: bool,
    pub loudness_normalize: bool,
    pub limiter: bool,
    pub equalizer_enabled: bool,
    pub volume_persist: bool,
    pub sleep_timer_fade: bool, // gradual 30s fade (1.10)
    pub autoplay: bool,
    pub player_theme: String, // Default | Simple | Legacy (1.9.1)
    pub disable_blend_effects: bool, // 1.9.1
    pub show_total_duration: bool, // 1.10 optional total instead of time-left
    pub hide_lyrics_preview: bool, // 1.10.1 renamed from "Hide lyrics"
    pub disable_spotify_canvas: bool, // 1.10
    pub hide_output_pill: bool, // 1.9
    pub prefer_music_only_video: bool, // 1.9.1
    // Library / downloads / cache (1.8 these were new)
    pub cache_budget_mb: u64, // 0 = unlimited
    pub cache_played_only: bool,
    pub keep_liked_downloaded: bool, // 1.10
    pub keep_playlists_updated: bool, // 1.9
    pub filter_non_music_local: bool, // 1.5.1
    // Privacy/security (1.10.1)
    pub anonymous_open_count: bool, // default OFF in 1.10.1
    pub copy_log_redacts_secrets: bool,
    // Content preferences (1.9.1)
    pub hide_recents: bool,
    pub hide_videos_home: bool,
    pub square_video_thumbs: bool,
    // Integrations (1.8 desktop had Discord RPC + Spotify; 1.10.1 scrobbling)
    pub discord_rich_presence: bool,
    pub lastfm_enabled: bool,
    pub listenbrainz_enabled: bool,
    // Audio output
    pub output_device: String,
    pub bit_perfect: bool,
    pub preferred_quality: String, // Lossless | High | Normal...
    /// UI language code ("", "en", "vi", "zh-Hans", ...). Empty = system language.
    #[serde(default)]
    pub language: String,
    /// App icon variant shown in the shell: "apk" (default, from the APK),
    /// "apkround", "mark" (SVG mark), "logo" (PNG logo).
    #[serde(default)]
    pub app_icon: String,
    /// Equalizer preset name (Flat/Bass/Vocal/Treble/Custom).
    #[serde(default)]
    pub eq_preset: String,
    /// Per-band EQ gains dB for [60, 230, 910, 3.6k, 14k] Hz.
    #[serde(default)]
    pub eq_gains: Vec<f64>,
    /// Google/YouTube account avatar URL scraped at sign-in (empty = guest).
    #[serde(default)]
    pub google_avatar_url: String,
    /// Google account display name scraped at sign-in (empty = guest).
    #[serde(default)]
    pub google_account_name: String,
    /// Discord RPC (Kizzy-style customisation).
    #[serde(default)]
    pub discord_app_id: String,
    #[serde(default)]
    pub discord_details_template: String,
    #[serde(default)]
    pub discord_state_template: String,
    #[serde(default)]
    pub discord_button_label: String,
    #[serde(default)]
    pub discord_button_url: String,
    /// Listen Together party server base URL (same server the phone app uses).
    #[serde(default)]
    pub party_server: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            lite_mode: true,
            use_mica: false,
            animations: false,
            artwork_size_px: 256,
            hardware_accel: false,
            crossfade_secs: 8.0,
            automix: false,
            automix_performance: "Efficient".into(),
            gapless: true,
            loudness_normalize: true,
            limiter: true,
            equalizer_enabled: false,
            volume_persist: true,
            sleep_timer_fade: true,
            autoplay: true,
            player_theme: "Simple".into(),
            disable_blend_effects: true,
            show_total_duration: false,
            hide_lyrics_preview: false,
            disable_spotify_canvas: false,
            hide_output_pill: false,
            prefer_music_only_video: true,
            cache_budget_mb: 512,
            cache_played_only: true,
            keep_liked_downloaded: false,
            keep_playlists_updated: true,
            filter_non_music_local: true,
            anonymous_open_count: false,
            copy_log_redacts_secrets: true,
            hide_recents: false,
            hide_videos_home: false,
            square_video_thumbs: false,
            discord_rich_presence: false,
            lastfm_enabled: false,
            listenbrainz_enabled: false,
            output_device: String::new(),
            bit_perfect: false,
            preferred_quality: "High".into(),
            language: String::new(),
            app_icon: "apk".into(),
            eq_preset: "Flat".into(),
            eq_gains: vec![0.0, 0.0, 0.0, 0.0, 0.0],
            google_avatar_url: String::new(),
            google_account_name: String::new(),
            discord_app_id: "1543679166967193620".into(),
            discord_details_template: "{title}".into(),
            discord_state_template: "{artist}".into(),
            discord_button_label: "Listen with RustChord".into(),
            discord_button_url: "https://github.com/baconroblox9999-alt/RustChord".into(),
            party_server: "https://bitchord-listen-together.onrender.com".into(),
        }
    }
}

impl Settings {
    /// Effective UI flags after LiteMode overrides (old-PC safety net).
    pub fn effective_animations(&self) -> bool { self.animations && !self.lite_mode }
    pub fn effective_mica(&self) -> bool { self.use_mica && !self.lite_mode }
    pub fn effective_artwork(&self) -> u32 { self.artwork_size_px.min(if self.lite_mode { 256 } else { 540 }) }
}

/// Sleep timer with gradual fade (1.10): remaining gain ramp.
pub fn sleep_timer_gain(remaining_secs: f64, fade_secs: f64) -> f64 {
    if remaining_secs <= 0.0 { 0.0 }
    else if remaining_secs >= fade_secs { 1.0 }
    else { remaining_secs / fade_secs }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lite_mode_forces_light_ui() {
        let mut s = Settings::default();
        assert!(s.lite_mode);
        s.animations = true; s.use_mica = true; s.artwork_size_px = 1024;
        assert!(!s.effective_animations());
        assert!(!s.effective_mica());
        assert_eq!(s.effective_artwork(), 256);
    }
    #[test]
    fn sleep_fade_ramps() {
        assert_eq!(sleep_timer_gain(60.0, 30.0), 1.0);
        assert_eq!(sleep_timer_gain(15.0, 30.0), 0.5);
        assert_eq!(sleep_timer_gain(0.0, 30.0), 0.0);
    }
}
