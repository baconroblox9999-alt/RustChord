using BitChordWinUI.Services;
using Microsoft.UI.Xaml.Controls;

namespace BitChordWinUI.Pages;

public sealed partial class SettingsPage : Page
{
    private bool _loading;
    private bool _partySubscribed;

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
        DisableBlendTgl.IsOn = s.DisableBlendEffects; PreferMusicOnlyTgl.IsOn = s.PreferMusicOnlyVideo;
        PlayedOnlyTgl.IsOn = s.CachePlayedOnly; KeepLikedTgl.IsOn = s.KeepLikedDownloaded; KeepPlaylistsTgl.IsOn = s.KeepPlaylistsUpdated; FilterNonMusicTgl.IsOn = s.FilterNonMusicLocal;
        HideRecentsTgl.IsOn = s.HideRecents; HideVideosTgl.IsOn = s.HideVideosHome;
        AnonCountTgl.IsOn = s.AnonymousOpenCount; RedactTgl.IsOn = s.CopyLogRedactsSecrets;
        LastfmTgl.IsOn = s.LastfmEnabled; LbTgl.IsOn = s.ListenBrainzEnabled;
        SelectCombo(ThemeBox, s.PlayerTheme); SelectCombo(QualityBox, s.PreferredQuality); SelectCombo(CacheBox, s.CacheBudgetMb.ToString()); SelectCombo(LangBox, s.Language); SelectCombo(IconBox, s.AppIcon);
        if (!_partySubscribed)
        {
            _partySubscribed = true;
            App.Party.StatusChanged += msg => DispatcherQueue.TryEnqueue(() => PartyStatusText.Text = msg);
        }
        PartyStatusText.Text = App.Party.IsConnected ? $"Party {App.Party.PartyCode}" : "";
        SignInStateText.Text = SessionStore.HasSession ? L10n.Get("yt_signed_in") : L10n.Get("yt_not_signed_in");
        LastFmStateText.Text = SessionStore.TryLoadNamed("lastfm") ? L10n.Get("lastfm_signed_in") : L10n.Get("lastfm_not_signed_in");
        bool discordSignedIn = SessionStore.TryLoadNamed("discord");
        DiscordStateText.Text = discordSignedIn ? L10n.Get("discord_signed_in") : L10n.Get("discord_not_signed_in");
        DiscordEnableTgl.IsOn = s.DiscordRichPresence;
        DiscordEnableTgl.IsEnabled = discordSignedIn;
        DiscordHintText.Visibility = discordSignedIn ? Microsoft.UI.Xaml.Visibility.Collapsed : Microsoft.UI.Xaml.Visibility.Visible;
        DiscordAppIdBox.Text = s.DiscordAppId;
        DiscordDetailsBox.Text = s.DiscordDetailsTemplate;
        DiscordStateBox.Text = s.DiscordStateTemplate;
        CpuInfoText.Text = string.Format(L10n.Get("cpu_info_format"), CpuScanService.CpuName(), Environment.ProcessorCount, s.LiteMode ? "ON" : "OFF");
        SelectCombo(EqPresetBox, s.EqPreset);
        var gains = s.EqGains;
        while (gains.Count < 5) gains.Add(0);
        Eq0.Value = gains[0]; Eq1.Value = gains[1]; Eq2.Value = gains[2]; Eq3.Value = gains[3]; Eq4.Value = gains[4];
        UpdateEqLabels();
        VersionText.Text = (RustCore.Available
            ? L10n.Get("version_ready")
            : string.Format(L10n.Get("version_missing"), RustCore.ProbeError))
            + "\n" + L10n.Get("credit_line1") + "\n" + L10n.Get("credit_line2");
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
        s.DisableBlendEffects = DisableBlendTgl.IsOn; s.PreferMusicOnlyVideo = PreferMusicOnlyTgl.IsOn;
        s.CachePlayedOnly = PlayedOnlyTgl.IsOn; s.KeepLikedDownloaded = KeepLikedTgl.IsOn; s.KeepPlaylistsUpdated = KeepPlaylistsTgl.IsOn; s.FilterNonMusicLocal = FilterNonMusicTgl.IsOn;
        s.HideRecents = HideRecentsTgl.IsOn; s.HideVideosHome = HideVideosTgl.IsOn;
        s.AnonymousOpenCount = AnonCountTgl.IsOn; s.CopyLogRedactsSecrets = RedactTgl.IsOn;
        s.LastfmEnabled = LastfmTgl.IsOn; s.ListenBrainzEnabled = LbTgl.IsOn;
        App.State.Save();
        App.MainWin?.ApplyPerformance();
        StatusText.Text = s.LiteMode ? L10n.Get("saved_lite_on") : L10n.Get("saved_lite_off");
    }

    private async void ScanCpu_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        ScanCpuBtn.IsEnabled = false;
        CpuInfoText.Text = L10n.Get("cpu_scanning");
        var r = await CpuScanService.ScanAsync();
        var s = App.State.Settings;
        s.LiteMode = r.Weak;
        LiteModeTgl.IsOn = r.Weak;
        App.State.Save();
        App.MainWin?.ApplyPerformance();
        string reason = r.Reason.Contains("weak") ? L10n.Get("reason_weak_model")
            : r.Weak ? string.Format(L10n.Get("reason_low"), r.OpsPerSecond / 1_000_000)
            : string.Format(L10n.Get("reason_strong"), r.OpsPerSecond / 1_000_000);
        string verdict = r.Weak ? L10n.Get("cpu_weak_suffix") : L10n.Get("cpu_strong_suffix");
        CpuInfoText.Text = string.Format(L10n.Get("cpu_result_format"), r.Name, r.Cores, r.OpsPerSecond / 1_000_000, verdict, reason);
        StatusText.Text = L10n.Get("cpu_scan_done");
        ScanCpuBtn.IsEnabled = true;
    }

    private void DiscordSignIn_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e) => App.MainWin?.SetActive("discord");

    private void DiscordEnable_Changed(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        if (_loading) return;
        App.State.Settings.DiscordRichPresence = DiscordEnableTgl.IsOn;
        App.State.Save();
        if (!DiscordEnableTgl.IsOn) _ = App.Discord.ClearAsync();
        else if (App.Playback.Current is { } ct) App.Discord.Update(ct, App.Playback.PositionSecs, App.Playback.DurationSecs);
        StatusText.Text = DiscordEnableTgl.IsOn ? L10n.Get("discord_rpc_on") : L10n.Get("discord_rpc_off");
    }

    private void DiscordText_Changed(object sender, TextChangedEventArgs e)
    {
        if (_loading) return;
        var s = App.State.Settings;
        if (sender == DiscordAppIdBox) s.DiscordAppId = DiscordAppIdBox.Text.Trim();
        else if (sender == DiscordDetailsBox) s.DiscordDetailsTemplate = DiscordDetailsBox.Text;
        else if (sender == DiscordStateBox) s.DiscordStateTemplate = DiscordStateBox.Text;
        App.State.Save();
        _lastKeyResetNeeded = true;
    }
    private bool _lastKeyResetNeeded;

    private void UpdateEqLabels()
    {
        var g = App.State.Settings.EqGains;
        while (g.Count < 5) g.Add(0);
        EqVal0.Text = FormatGain(g[0]); EqVal1.Text = FormatGain(g[1]); EqVal2.Text = FormatGain(g[2]); EqVal3.Text = FormatGain(g[3]); EqVal4.Text = FormatGain(g[4]);
    }
    private static string FormatGain(double v) => $"{(v > 0 ? "+" : "")}{v:0} dB";

    private void EqPreset_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_loading) return;
        var preset = ComboTag(EqPresetBox);
        var gains = preset switch
        {
            "Bass" => new List<double> { 6, 4, 1, 0, -2 },
            "Vocal" => new List<double> { -2, 2, 4, 3, 1 },
            "Treble" => new List<double> { -2, -1, 1, 4, 6 },
            "Custom" => App.State.Settings.EqGains,
            _ => new List<double> { 0, 0, 0, 0, 0 },
        };
        App.State.Settings.EqPreset = preset == "Custom" ? App.State.Settings.EqPreset : preset;
        _loading = true;
        Eq0.Value = gains[0]; Eq1.Value = gains[1]; Eq2.Value = gains[2]; Eq3.Value = gains[3]; Eq4.Value = gains[4];
        _loading = false;
        App.State.Settings.EqGains = gains;
        UpdateEqLabels();
        App.State.Save();
        StatusText.Text = string.Format(L10n.Get("eq_preset_status"), preset);
    }

    private void EqSlider_Changed(object sender, Microsoft.UI.Xaml.Controls.Primitives.RangeBaseValueChangedEventArgs e)
    {
        if (_loading) return;
        if (sender is not Slider sl || sl.Tag is not string tag || !int.TryParse(tag, out int idx)) return;
        var s = App.State.Settings;
        while (s.EqGains.Count < 5) s.EqGains.Add(0);
        s.EqGains[idx] = e.NewValue;
        s.EqPreset = "Custom";
        SelectCombo(EqPresetBox, "Custom");
        UpdateEqLabels();
        App.State.Save();
        double[] freqs = { 60, 230, 910, 3600, 14000 };
        var bq = RustCore.Call<System.Text.Json.Nodes.JsonObject>("peaking_biquad", new System.Text.Json.Nodes.JsonObject
        { ["freq"] = freqs[idx], ["q"] = 0.9, ["gain_db"] = e.NewValue, ["sample_rate"] = 48000 });
        StartupLog.Write($"EQ band{idx} {freqs[idx]}Hz {e.NewValue:F1}dB biquadOk={bq is not null}");
    }

    private void LastFmSignIn_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e) => App.MainWin?.SetActive("lastfm");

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
            StatusText.Text = mb == 0 ? L10n.Get("cache_unlimited") : string.Format(L10n.Get("cache_budget_set"), mb);
        }
    }

    private void Icon_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_loading) return;
        App.State.Settings.AppIcon = ComboTag(IconBox);
        App.State.Save();
        App.MainWin?.ApplyIcon();
        StatusText.Text = L10n.Get("app_icon_updated");
    }

    private void Lang_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_loading) return;
        App.State.Settings.Language = ComboTag(LangBox);
        L10n.SetLanguage(App.State.Settings.Language);
        App.State.Save();
        App.MainWin?.ApplyLanguage();
        StatusText.Text = string.Format(L10n.Get("language_status"), L10n.Current);
    }

    private void SignIn_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e) => App.MainWin?.SetActive("login");

    private async void JoinParty_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        var raw = PartyBox.Text.Trim();
        var r = RustCore.Call<System.Text.Json.Nodes.JsonObject>("party_invite_code", new System.Text.Json.Nodes.JsonObject { ["url"] = raw });
        var code = r?["code"]?.GetValue<string>() ?? raw;
        if (string.IsNullOrEmpty(code) || code.Length < 4) { PartyStatusText.Text = L10n.Get("party_invalid"); return; }
        PartyStatusText.Text = L10n.Get("party_joining");
        var (ok, msg) = await App.Party.JoinPartyAsync(code);
        PartyStatusText.Text = ok ? string.Format(L10n.Get("party_joined_ok"), App.Party.PartyCode ?? code) : msg;
        StatusText.Text = PartyStatusText.Text;
        if (ok && App.Playback.Current is null && App.State.QueueTracks.Count > 0)
            await App.Playback.PlayCurrentAsync();
    }

    private async void CreateParty_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        PartyStatusText.Text = L10n.Get("party_creating");
        var (ok, msg) = await App.Party.CreatePartyAsync();
        PartyStatusText.Text = ok ? string.Format(L10n.Get("party_created_code"), App.Party.PartyCode ?? "") : msg;
        StatusText.Text = PartyStatusText.Text;
        if (ok && App.Playback.Current is not null) App.Party.OnLocalTrackChanged(App.Playback.Current);
    }

    private async void LeaveParty_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        await App.Party.DisconnectAsync();
        PartyStatusText.Text = L10n.Get("party_left");
        StatusText.Text = PartyStatusText.Text;
    }

    private void ExportBackup_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        try
        {
            var manifest = new System.Text.Json.Nodes.JsonObject
            {
                ["app_version"] = "1.10.3-rustchord",
                ["created_unix"] = DateTimeOffset.UtcNow.ToUnixTimeSeconds(),
                ["playlists"] = System.Text.Json.JsonSerializer.SerializeToNode(App.State.Playlists.ToList()),
                ["liked_ids"] = System.Text.Json.JsonSerializer.SerializeToNode(App.State.Liked.Select(t => t.Id).ToList()),
                ["settings"] = System.Text.Json.JsonSerializer.SerializeToNode(App.State.Settings),
                ["contains_credentials"] = false,
            };
            var path = Path.Combine(App.State.DataDir, $"RustChord-backup-{DateTimeOffset.UtcNow:yyyyMMdd-HHmmss}.json");
            File.WriteAllText(path, manifest.ToJsonString());
            StatusText.Text = string.Format(L10n.Get("backup_written"), path);
        }
        catch (Exception ex) { StatusText.Text = ex.Message; }
    }

    private async void CheckUpdates_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        StatusText.Text = L10n.Get("checking_github");
        try
        {
            using var http = new HttpClient();
            http.DefaultRequestHeaders.UserAgent.ParseAdd("RustChord/1.10.1");
            var json = await http.GetStringAsync("https://api.github.com/repos/kushagrasinghx/BitChord/releases/tags/v1.10.1");
            var node = System.Text.Json.Nodes.JsonNode.Parse(json);
            StatusText.Text = string.Format(L10n.Get("latest_upstream"), node?["tag_name"]?.GetValue<string>());
        }
        catch (Exception ex) { StatusText.Text = string.Format(L10n.Get("update_check_failed"), ex.Message); }
    }
}
