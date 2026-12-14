using System.Text.Json.Serialization;

namespace BitChordWinUI.Services;

// DTOs mirror RustCore serde shapes exactly (snake_case on the wire).

public sealed class Track
{
    [JsonPropertyName("id")] public string Id { get; set; } = "";
    [JsonPropertyName("title")] public string Title { get; set; } = "";
    [JsonPropertyName("artist")] public string Artist { get; set; } = "";
    [JsonPropertyName("album")] public string Album { get; set; } = "";
    [JsonPropertyName("duration_secs")] public double DurationSecs { get; set; }
    [JsonPropertyName("artwork_url")] public string ArtworkUrl { get; set; } = "";
    [JsonPropertyName("source")] public string Source { get; set; } = "YouTube";
    [JsonPropertyName("stream_url")] public string StreamUrl { get; set; } = "";
    [JsonPropertyName("is_video")] public bool IsVideo { get; set; }
    [JsonPropertyName("explicit")] public bool Explicit { get; set; }
    [JsonPropertyName("source_quality")] public string SourceQuality { get; set; } = "";
    public string DurationText => DurationSecs > 0 ? TimeSpan.FromSeconds(DurationSecs).ToString(@"m\:ss") : "";
    public string Display => Explicit ? $"{Title}  [E]" : Title;
}

public sealed class Playlist
{
    [JsonPropertyName("id")] public string Id { get; set; } = "";
    [JsonPropertyName("title")] public string Title { get; set; } = "";
    [JsonPropertyName("tracks")] public List<Track> Tracks { get; set; } = new();
    [JsonPropertyName("editable")] public bool Editable { get; set; }
}

public sealed class LyricLine
{
    [JsonPropertyName("start")] public double Start { get; set; }
    [JsonPropertyName("end")] public double End { get; set; }
    [JsonPropertyName("text")] public string Text { get; set; } = "";
    [JsonPropertyName("words")] public List<LyricWord> Words { get; set; } = new();
    [JsonPropertyName("instrumental")] public bool Instrumental { get; set; }
}
public sealed class LyricWord
{
    [JsonPropertyName("text")] public string Text { get; set; } = "";
    [JsonPropertyName("start")] public double Start { get; set; }
    [JsonPropertyName("end")] public double End { get; set; }
}

public sealed class BcSettings
{
    [JsonPropertyName("lite_mode")] public bool LiteMode { get; set; } = true;
    [JsonPropertyName("use_mica")] public bool UseMica { get; set; }
    [JsonPropertyName("animations")] public bool Animations { get; set; }
    [JsonPropertyName("artwork_size_px")] public uint ArtworkSizePx { get; set; } = 256;
    [JsonPropertyName("hardware_accel")] public bool HardwareAccel { get; set; }
    [JsonPropertyName("crossfade_secs")] public double CrossfadeSecs { get; set; } = 8;
    [JsonPropertyName("automix")] public bool Automix { get; set; }
    [JsonPropertyName("automix_performance")] public string AutomixPerformance { get; set; } = "Efficient";
    [JsonPropertyName("gapless")] public bool Gapless { get; set; } = true;
    [JsonPropertyName("loudness_normalize")] public bool LoudnessNormalize { get; set; } = true;
    [JsonPropertyName("limiter")] public bool Limiter { get; set; } = true;
    [JsonPropertyName("equalizer_enabled")] public bool EqualizerEnabled { get; set; }
    [JsonPropertyName("sleep_timer_fade")] public bool SleepTimerFade { get; set; } = true;
    [JsonPropertyName("autoplay")] public bool Autoplay { get; set; } = true;
    [JsonPropertyName("player_theme")] public string PlayerTheme { get; set; } = "Simple";
    [JsonPropertyName("disable_blend_effects")] public bool DisableBlendEffects { get; set; } = true;
    [JsonPropertyName("show_total_duration")] public bool ShowTotalDuration { get; set; }
    [JsonPropertyName("hide_lyrics_preview")] public bool HideLyricsPreview { get; set; }
    [JsonPropertyName("disable_spotify_canvas")] public bool DisableSpotifyCanvas { get; set; }
    [JsonPropertyName("cache_budget_mb")] public ulong CacheBudgetMb { get; set; } = 512;
    [JsonPropertyName("cache_played_only")] public bool CachePlayedOnly { get; set; } = true;
    [JsonPropertyName("keep_liked_downloaded")] public bool KeepLikedDownloaded { get; set; }
    [JsonPropertyName("keep_playlists_updated")] public bool KeepPlaylistsUpdated { get; set; } = true;
    [JsonPropertyName("filter_non_music_local")] public bool FilterNonMusicLocal { get; set; } = true;
    [JsonPropertyName("anonymous_open_count")] public bool AnonymousOpenCount { get; set; }
    [JsonPropertyName("copy_log_redacts_secrets")] public bool CopyLogRedactsSecrets { get; set; } = true;
    [JsonPropertyName("hide_recents")] public bool HideRecents { get; set; }
    [JsonPropertyName("hide_videos_home")] public bool HideVideosHome { get; set; }
    [JsonPropertyName("bit_perfect")] public bool BitPerfect { get; set; }
    [JsonPropertyName("preferred_quality")] public string PreferredQuality { get; set; } = "High";
    [JsonPropertyName("language")] public string Language { get; set; } = "";
    [JsonPropertyName("app_icon")] public string AppIcon { get; set; } = "apk";
    [JsonPropertyName("eq_preset")] public string EqPreset { get; set; } = "Flat";
    [JsonPropertyName("eq_gains")] public List<double> EqGains { get; set; } = new() { 0, 0, 0, 0, 0 };
    [JsonPropertyName("google_avatar_url")] public string GoogleAvatarUrl { get; set; } = "";
    [JsonPropertyName("google_account_name")] public string GoogleAccountName { get; set; } = "";
    [JsonPropertyName("discord_app_id")] public string DiscordAppId { get; set; } = "1543679166967193620";
    [JsonPropertyName("discord_details_template")] public string DiscordDetailsTemplate { get; set; } = "{title}";
    [JsonPropertyName("discord_state_template")] public string DiscordStateTemplate { get; set; } = "{artist}";
    [JsonPropertyName("discord_button_label")] public string DiscordButtonLabel { get; set; } = "Listen with RustChord";
    [JsonPropertyName("discord_button_url")] public string DiscordButtonUrl { get; set; } = "https://github.com/baconroblox9999-alt/RustChord";
    [JsonPropertyName("party_server")] public string PartyServer { get; set; } = "https://bitchord-listen-together.onrender.com";
    [JsonPropertyName("volume_persist")] public bool VolumePersist { get; set; } = true;
    [JsonPropertyName("prefer_music_only_video")] public bool PreferMusicOnlyVideo { get; set; } = true;
    [JsonPropertyName("hide_output_pill")] public bool HideOutputPill { get; set; }
    [JsonPropertyName("square_video_thumbs")] public bool SquareVideoThumbs { get; set; }
    [JsonPropertyName("discord_rich_presence")] public bool DiscordRichPresence { get; set; }
    [JsonPropertyName("lastfm_enabled")] public bool LastfmEnabled { get; set; }
    [JsonPropertyName("listenbrainz_enabled")] public bool ListenBrainzEnabled { get; set; }
    [JsonPropertyName("output_device")] public string OutputDevice { get; set; } = "";
}

public sealed class DlItem
{
    [JsonPropertyName("id")] public string Id { get; set; } = "";
    [JsonPropertyName("title")] public string Title { get; set; } = "";
    [JsonPropertyName("url")] public string Url { get; set; } = "";
    [JsonPropertyName("dest_path")] public string DestPath { get; set; } = "";
    [JsonPropertyName("state")] public string State { get; set; } = "Queued";
    [JsonPropertyName("bytes_done")] public ulong BytesDone { get; set; }
    [JsonPropertyName("bytes_total")] public ulong BytesTotal { get; set; }
    [JsonPropertyName("attempts")] public uint Attempts { get; set; }
    [JsonPropertyName("error")] public string Error { get; set; } = "";
    public string Progress => BytesTotal > 0 ? $"{BytesDone * 100 / BytesTotal}%" : State;
}

/// Numbered row view-model matching the Apple Music layout in the reference
/// screenshot: index, title, artist column, duration, heart, download, add.
public sealed class TrackRow
{
    public string IndexText { get; set; } = "";
    public string Title { get; set; } = "";
    public string Artist { get; set; } = "";
    public string DurationText { get; set; } = "";
    public string Heart { get; set; } = "♡";
    public Track TrackObj { get; set; } = new();
    public Microsoft.UI.Xaml.Media.Imaging.BitmapImage? Img { get; set; }

    public static List<TrackRow> From(IList<Track> tracks)
    {
        var liked = App.State.Liked.Select(t => t.Id).ToHashSet();
        var rows = new List<TrackRow>(tracks.Count);
        for (int i = 0; i < tracks.Count; i++)
        {
            var t = tracks[i];
            Microsoft.UI.Xaml.Media.Imaging.BitmapImage? img = null;
            if (!string.IsNullOrEmpty(t.ArtworkUrl) && Uri.TryCreate(t.ArtworkUrl, UriKind.Absolute, out var auri))
            {
                try { img = new Microsoft.UI.Xaml.Media.Imaging.BitmapImage(auri) { DecodePixelWidth = 128 }; } catch { }
            }
            rows.Add(new TrackRow
            {
                IndexText = (i + 1).ToString(),
                Title = t.Display,
                Artist = t.Artist,
                DurationText = t.DurationText,
                Heart = liked.Contains(t.Id) ? "♥" : "♡",
                TrackObj = t,
                Img = img,
            });
        }
        return rows;
    }
}

/// Playlist/album card from browse responses (account library, home shelves).
public sealed class PlaylistRef
{
    [JsonPropertyName("id")] public string Id { get; set; } = "";
    [JsonPropertyName("title")] public string Title { get; set; } = "";
    [JsonPropertyName("subtitle")] public string Subtitle { get; set; } = "";
    [JsonPropertyName("artwork_url")] public string ArtworkUrl { get; set; } = "";
    [JsonPropertyName("kind")] public string Kind { get; set; } = "playlist";
}

public sealed class PlaylistCardRow
{
    public string Title { get; set; } = "";
    public string Subtitle { get; set; } = "";
    public Microsoft.UI.Xaml.Media.Imaging.BitmapImage? Img { get; set; }
    public PlaylistRef Ref { get; set; } = new();
}

public sealed class PlayEventRow
{
    [JsonPropertyName("track_id")] public string TrackId { get; set; } = "";
    [JsonPropertyName("title")] public string Title { get; set; } = "";
    [JsonPropertyName("artist")] public string Artist { get; set; } = "";
    [JsonPropertyName("album")] public string Album { get; set; } = "";
    [JsonPropertyName("secs_listened")] public double SecsListened { get; set; }
    [JsonPropertyName("timestamp")] public long Timestamp { get; set; }
    [JsonPropertyName("counted")] public bool Counted { get; set; }
}
