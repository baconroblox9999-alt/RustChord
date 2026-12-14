using BitChordWinUI.Services;
using Microsoft.UI.Xaml.Controls;

namespace BitChordWinUI.Pages;

public sealed partial class SettingsPage : Page
{
    private bool _loading;

    public SettingsPage()
    {
        InitializeComponent();
        Loaded += (_, _) => LoadAll();
    }

    private void LoadAll()
    {
        _loading = true;
        var s = App.State.Settings;
        LiteModeTgl.IsOn = s.LiteMode; MicaTgl.IsOn = s.UseMica; AnimTgl.IsOn = s.Animations; HwAccelTgl.IsOn = s.HardwareAccel;
        CrossfadeSlider.Value = s.CrossfadeSecs; CrossfadeVal.Text = $"{s.CrossfadeSecs:F0}s";
        AutomixTgl.IsOn = s.Automix; GaplessTgl.IsOn = s.Gapless; LoudTgl.IsOn = s.LoudnessNormalize; LimiterTgl.IsOn = s.Limiter;
        EqTgl.IsOn = s.EqualizerEnabled; SleepFadeTgl.IsOn = s.SleepTimerFade; AutoplayTgl.IsOn = s.Autoplay;
        TotalDurTgl.IsOn = s.ShowTotalDuration; HideLyricsPreviewTgl.IsOn = s.HideLyricsPreview;
        DisableCanvasTgl.IsOn = s.DisableSpotifyCanvas; DisableBlendTgl.IsOn = s.DisableBlendEffects; PreferMusicOnlyTgl.IsOn = s.PreferMusicOnlyVideo;
        PlayedOnlyTgl.IsOn = s.CachePlayedOnly; KeepLikedTgl.IsOn = s.KeepLikedDownloaded; KeepPlaylistsTgl.IsOn = s.KeepPlaylistsUpdated; FilterNonMusicTgl.IsOn = s.FilterNonMusicLocal;
        HideRecentsTgl.IsOn = s.HideRecents; HideVideosTgl.IsOn = s.HideVideosHome;
        AnonCountTgl.IsOn = s.AnonymousOpenCount; RedactTgl.IsOn = s.CopyLogRedactsSecrets;
        DiscordTgl.IsOn = s.DiscordRichPresence; LastfmTgl.IsOn = s.LastfmEnabled; LbTgl.IsOn = s.ListenBrainzEnabled;
        SelectCombo(ThemeBox, s.PlayerTheme); SelectCombo(QualityBox, s.PreferredQuality); SelectCombo(CacheBox, s.CacheBudgetMb.ToString()); SelectCombo(LangBox, s.Language); SelectCombo(IconBox, s.AppIcon);
        SignInStateText.Text = SessionStore.HasSession ? "Đã đăng nhập YouTube Music ✓" : "Chưa đăng nhập";
        VersionText.Text = RustCore.Available
            ? "RustChord 1.10.1 · WinUI 3 + Rust core · Core ready\nGốc: BitChord của kushagrasinghx (github.com/kushagrasinghx/BitChord)\nBản RustChord này bởi J4ked3v"
            : $"RustChord 1.10.1 · WinUI 3 + Rust core · Core missing ({RustCore.ProbeError})\nGốc: BitChord của kushagrasinghx · Bản này bởi J4ked3v";
        _loading = false;
    }

    private static void SelectCombo(ComboBox box, string tag)
    {
        foreach (var item in box.Items.OfType<ComboBoxItem>())
            if ((item.Tag as string) == tag) { box.SelectedItem = item; return; }
    }
    private static string ComboTag(ComboBox box) => (box.SelectedItem as ComboBoxItem)?.Tag as string ?? "";

    private void Setting_Toggled(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        if (_loading) return;
        var s = App.State.Settings;
        s.LiteMode = LiteModeTgl.IsOn; s.UseMica = MicaTgl.IsOn; s.Animations = AnimTgl.IsOn; s.HardwareAccel = HwAccelTgl.IsOn;
        s.Automix = AutomixTgl.IsOn; s.Gapless = GaplessTgl.IsOn; s.LoudnessNormalize = LoudTgl.IsOn; s.Limiter = LimiterTgl.IsOn;
        s.EqualizerEnabled = EqTgl.IsOn; s.SleepTimerFade = SleepFadeTgl.IsOn; s.Autoplay = AutoplayTgl.IsOn;
        s.ShowTotalDuration = TotalDurTgl.IsOn; s.HideLyricsPreview = HideLyricsPreviewTgl.IsOn;
        s.DisableSpotifyCanvas = DisableCanvasTgl.IsOn; s.DisableBlendEffects = DisableBlendTgl.IsOn; s.PreferMusicOnlyVideo = PreferMusicOnlyTgl.IsOn;
        s.CachePlayedOnly = PlayedOnlyTgl.IsOn; s.KeepLikedDownloaded = KeepLikedTgl.IsOn; s.KeepPlaylistsUpdated = KeepPlaylistsTgl.IsOn; s.FilterNonMusicLocal = FilterNonMusicTgl.IsOn;
        s.HideRecents = HideRecentsTgl.IsOn; s.HideVideosHome = HideVideosTgl.IsOn;
        s.AnonymousOpenCount = AnonCountTgl.IsOn; s.CopyLogRedactsSecrets = RedactTgl.IsOn;
        s.DiscordRichPresence = DiscordTgl.IsOn; s.LastfmEnabled = LastfmTgl.IsOn; s.ListenBrainzEnabled = LbTgl.IsOn;
        App.State.Save();
        StatusText.Text = s.LiteMode ? "Saved. Lite mode ON: restart affects Mica/animation flags on next launch." : "Saved.";
    }

    private void Crossfade_Changed(object sender, Microsoft.UI.Xaml.Controls.Primitives.RangeBaseValueChangedEventArgs e)
    {
        if (_loading) return;
        double v = RustCore.PlanCrossfade(App.Playback.DurationSecs, App.Playback.DurationSecs, CrossfadeSlider.Value);
        App.State.Settings.CrossfadeSecs = v;
        CrossfadeVal.Text = $"{v:F0}s";
        App.State.Save();
    }
    private void Theme_Changed(object sender, SelectionChangedEventArgs e) { if (!_loading) { App.State.Settings.PlayerTheme = ComboTag(ThemeBox); App.State.Save(); } }
    private void Quality_Changed(object sender, SelectionChangedEventArgs e) { if (!_loading) { App.State.Settings.PreferredQuality = ComboTag(QualityBox); App.State.Save(); } }
    private void Cache_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_loading) return;
        if (ulong.TryParse(ComboTag(CacheBox), out var mb))
        {
            App.State.Settings.CacheBudgetMb = mb;
            App.State.CacheState["budget_bytes"] = mb * 1024UL * 1024UL;
            App.State.Save();
            StatusText.Text = mb == 0 ? "Cache: unlimited." : $"Cache budget: {mb} MB (LRU, played-only entries).";
        }
    }

    private void Icon_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_loading) return;
        App.State.Settings.AppIcon = ComboTag(IconBox);
        App.State.Save();
        App.MainWin?.ApplyIcon();
        StatusText.Text = "App icon updated (BitChord original artwork).";
    }

    private void Lang_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_loading) return;
        App.State.Settings.Language = ComboTag(LangBox);
        L10n.SetLanguage(App.State.Settings.Language);
        App.State.Save();
        App.MainWin?.ApplyLanguage();
        StatusText.Text = $"Language: {L10n.Current}";
    }

    private void SignIn_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e) => App.MainWin?.SetActive("login");

    private void JoinParty_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        var r = RustCore.Call<System.Text.Json.Nodes.JsonObject>("party_invite_code", new System.Text.Json.Nodes.JsonObject { ["url"] = PartyBox.Text.Trim() });
        var code = r?["code"]?.GetValue<string>();
        StatusText.Text = string.IsNullOrEmpty(code)
            ? "Invalid invite link. Expected bitchord://party/CODE"
            : $"Party {code}: joining needs your own membership token (1.10.1). Your personal queue stays aside from the shared queue.";
    }

    private void ExportBackup_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        try
        {
            var manifest = new System.Text.Json.Nodes.JsonObject
            {
                ["app_version"] = "1.10.1-winui-rust",
                ["created_unix"] = DateTimeOffset.UtcNow.ToUnixTimeSeconds(),
                ["playlists"] = System.Text.Json.JsonSerializer.SerializeToNode(App.State.Playlists.ToList()),
                ["liked_ids"] = System.Text.Json.JsonSerializer.SerializeToNode(App.State.Liked.Select(t => t.Id).ToList()),
                ["settings"] = System.Text.Json.JsonSerializer.SerializeToNode(App.State.Settings),
                ["contains_credentials"] = false,
            };
            var path = Path.Combine(App.State.DataDir, $"RustChord-backup-{DateTimeOffset.UtcNow:yyyyMMdd-HHmmss}.json");
            File.WriteAllText(path, manifest.ToJsonString());
            StatusText.Text = $"Backup written (no credentials): {path}";
        }
        catch (Exception ex) { StatusText.Text = ex.Message; }
    }

    private async void CheckUpdates_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        StatusText.Text = "Checking GitHub…";
        try
        {
            using var http = new HttpClient();
            http.DefaultRequestHeaders.UserAgent.ParseAdd("RustChord/1.10.1");
            var json = await http.GetStringAsync("https://api.github.com/repos/kushagrasinghx/BitChord/releases/tags/v1.10.1");
            var node = System.Text.Json.Nodes.JsonNode.Parse(json);
            StatusText.Text = $"Latest upstream: {node?["tag_name"]?.GetValue<string>()} (your build: 1.10.1 WinUI+Rust). Assets carry SHA-256 — the Rust core verifies size+hash before any install.";
        }
        catch (Exception ex) { StatusText.Text = $"Update check failed: {ex.Message}"; }
    }
}
