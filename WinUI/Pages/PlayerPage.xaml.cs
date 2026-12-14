using BitChordWinUI.Services;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Media.Playback;

namespace BitChordWinUI.Pages;

public sealed partial class PlayerPage : Page
{
    private List<LyricLine> _lyrics = new();
    private DispatcherTimer? _timer;
    private bool _seeking;

    public PlayerPage()
    {
        InitializeComponent();
        SeekSlider.PointerPressed += (s, e) => SeekBubble.Visibility = Visibility.Visible;
        SeekSlider.PointerReleased += (s, e) => SeekBubble.Visibility = Visibility.Collapsed;
        SeekSlider.PointerCaptureLost += (s, e) => SeekBubble.Visibility = Visibility.Collapsed;
        SeekSlider.PointerEntered += (s, e) => SeekBubble.Visibility = Visibility.Visible;
        SeekSlider.PointerExited += (s, e) => SeekBubble.Visibility = Visibility.Collapsed;
        PlayerVolumeSlider.PointerPressed += (s, e) => { PlayerVolumePercentLabel.Text = $"{(int)Math.Round(PlayerVolumeSlider.Value * 100)}%"; PlayerVolumeBubble.Visibility = Visibility.Visible; };
        PlayerVolumeSlider.PointerReleased += (s, e) => PlayerVolumeBubble.Visibility = Visibility.Collapsed;
        PlayerVolumeSlider.PointerCaptureLost += (s, e) => PlayerVolumeBubble.Visibility = Visibility.Collapsed;
        PlayerVolumeSlider.PointerEntered += (s, e) => { PlayerVolumePercentLabel.Text = $"{(int)Math.Round(PlayerVolumeSlider.Value * 100)}%"; PlayerVolumeBubble.Visibility = Visibility.Visible; };
        PlayerVolumeSlider.PointerExited += (s, e) => PlayerVolumeBubble.Visibility = Visibility.Collapsed;
        Loaded += async (_, _) =>
        {
            // Attach to VideoHost only when the user turns Video on (see Video_Click);
            // attaching to a collapsed element can mute a bare MediaPlayer.
            App.Playback.TrackChanged += OnTrackChanged;
            RefreshHeader();
            await LoadLyricsAsync();
            QueueList.ItemsSource = TrackRow.From(App.State.QueueTracks.ToList());
            // 100ms tick so the karaoke sweep interpolates smoothly (Apple-style);
            // run rebuilds are a few dozen text runs — cheap even on old CPUs.
            _timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(100) };
            _timer.Tick += (_, _) => Tick();
            _timer.Start();
        };
        Unloaded += (_, _) =>
        {
            App.Playback.TrackChanged -= OnTrackChanged;
            _timer?.Stop();
            App.MainWin?.RestorePlayerHost();
        };
    }

    private void OnTrackChanged(Track? t) => _ = DispatcherQueue.EnqueueAsync(async () =>
    {
        RefreshHeader();
        await LoadLyricsAsync();
    });

    private void RefreshHeader()
    {
        var t = App.Playback.Current ?? App.State.CurrentTrack;
        if (t is null) { TitleText.Text = "Nothing playing"; return; }
        TitleText.Text = t.Display;
        ArtistText.Text = t.Artist;
        QualityText.Text = string.IsNullOrEmpty(t.SourceQuality) ? t.Source : t.SourceQuality;
        ArtworkFallback.Visibility = Visibility.Visible;
        ArtworkImg.Source = null;
        BgArtwork.Source = null;
        if (!string.IsNullOrEmpty(t.ArtworkUrl) && Uri.TryCreate(t.ArtworkUrl, UriKind.Absolute, out var uri))
        {
            // Lite mode decodes at 256px — old GPUs/CPUs never touch full-res art.
            var bmp = new BitmapImage(uri) { DecodePixelWidth = (int)App.State.Settings.ArtworkSizePx };
            bmp.ImageOpened += (_, _) => { ArtworkImg.Source = bmp; ArtworkFallback.Visibility = Visibility.Collapsed; };
            bmp.ImageFailed += (_, _) => { };
            ArtworkImg.Source = bmp;
            // 24px decode stretched full-screen = genuine smooth blur (cheap on old CPUs).
            try { BgArtwork.Source = new BitmapImage(uri) { DecodePixelWidth = 24 }; } catch { }
        }
        VideoHost.Visibility = t.IsVideo && VideoTgl.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        PlayIcon.Symbol = App.Playback.IsPlaying ? Symbol.Pause : Symbol.Play;
    }

    private int _activeLineIdx = -2;
    private int _activeWordIdx = -2;

    private async Task LoadLyricsAsync()
    {
        var t = App.Playback.Current;
        if (t is null) return;
        // Clear the previous track's lines IMMEDIATELY so stale lyrics never
        // float over the new song while the next fetch is in flight.
        _lyrics = new();
        _activeLineIdx = -2; _activeWordIdx = -2;
        UpdateLyricsPanel(force: true);
        if (App.State.Settings.HideLyricsPreview) { LyricsSourceText.Text = "(preview hidden)"; _lyrics = new(); UpdateLyricsPanel(force: true); return; }
        try
        {
            _lyrics = await App.Playback.GetLyricsAsync(t);
            StartupLog.Write($"Lyrics loaded count={_lyrics.Count} for {t.Id}");
            LyricsSourceText.Text = _lyrics.Count == 0 ? "no lyrics found" : $"{_lyrics.Count} lines";
            _activeLineIdx = -2; _activeWordIdx = -2;
            UpdateLyricsPanel(force: true);
        }
        catch (Exception ex) { LyricsSourceText.Text = ex.Message; StartupLog.Write($"Lyrics load failed: {ex.Message}"); }
    }

    private int ActiveLineIndex(double pos)
    {
        int idx = -1;
        for (int i = 0; i < _lyrics.Count; i++) if (pos >= _lyrics[i].Start) idx = i;
        return idx;
    }

    private void UpdateLyricsPanel(bool force = false)
    {
        var pos = App.Playback.PositionSecs;
        int idx = ActiveLineIndex(pos);
        if (idx < 0 || _lyrics.Count == 0)
        {
            if (force || _activeLineIdx != -1)
            {
                PrevLineText.Text = "";
                CurrentLineRich.Blocks.Clear();
                NextLineText.Text = _lyrics.Count > 0 ? _lyrics[0].Text : "";
                _activeLineIdx = -1; _activeWordIdx = -1;
            }
            return;
        }
        var line = _lyrics[idx];
        int wordIdx = -1;
        if (line.Words.Count > 0)
            for (int i = 0; i < line.Words.Count; i++) if (pos >= line.Words[i].Start) wordIdx = i;

        bool lineChanged = force || idx != _activeLineIdx;
        if (lineChanged)
        {
            PrevLineText.Text = idx > 0 ? _lyrics[idx - 1].Text : "";
            NextLineText.Text = idx + 1 < _lyrics.Count ? _lyrics[idx + 1].Text : "";
            _activeLineIdx = idx;
            FadeIn(CurrentLineRich);
        }
        // Plain lines: rebuild only on line change. Word-timed lines rebuild
        // every tick so the current word sweeps smoothly (alpha interpolation).
        if (line.Words.Count == 0 && !lineChanged && !force) return;
        _activeWordIdx = wordIdx;

        CurrentLineRich.Blocks.Clear();
        var para = new Microsoft.UI.Xaml.Documents.Paragraph { TextAlignment = TextAlignment.Right };
        var white = new Microsoft.UI.Xaml.Media.SolidColorBrush(Windows.UI.Color.FromArgb(255, 255, 255, 255));
        var dim = new Microsoft.UI.Xaml.Media.SolidColorBrush(Windows.UI.Color.FromArgb(120, 255, 255, 255));
        if (line.Words.Count > 0)
        {
            for (int i = 0; i < line.Words.Count; i++)
            {
                var w = line.Words[i];
                Microsoft.UI.Xaml.Media.Brush brush;
                if (i < wordIdx) brush = white;
                else if (i == wordIdx)
                {
                    double span = Math.Max(0.001, w.End - w.Start);
                    double p = Math.Clamp((pos - w.Start) / span, 0, 1);
                    byte a = (byte)(140 + (255 - 140) * p);
                    brush = new Microsoft.UI.Xaml.Media.SolidColorBrush(Windows.UI.Color.FromArgb(a, 255, 255, 255));
                }
                else brush = dim;
                para.Inlines.Add(new Microsoft.UI.Xaml.Documents.Run { Text = w.Text + " ", Foreground = brush });
            }
        }
        else
        {
            para.Inlines.Add(new Microsoft.UI.Xaml.Documents.Run { Text = line.Instrumental ? "♪" : line.Text, Foreground = white });
        }
        CurrentLineRich.Blocks.Add(para);
    }

    private void FadeIn(UIElement el)
    {
        try
        {
            var anim = new Microsoft.UI.Xaml.Media.Animation.DoubleAnimation
            {
                From = 0.35,
                To = 1.0,
                Duration = TimeSpan.FromMilliseconds(App.State.Settings.LiteMode ? 120 : 300),
                EasingFunction = new Microsoft.UI.Xaml.Media.Animation.CubicEase { EasingMode = Microsoft.UI.Xaml.Media.Animation.EasingMode.EaseOut },
            };
            var sb = new Microsoft.UI.Xaml.Media.Animation.Storyboard();
            Microsoft.UI.Xaml.Media.Animation.Storyboard.SetTarget(anim, el);
            Microsoft.UI.Xaml.Media.Animation.Storyboard.SetTargetProperty(anim, "Opacity");
            sb.Children.Add(anim);
            sb.Begin();
        }
        catch { }
    }

    private void LyricsToggle_Click(object sender, RoutedEventArgs e)
    {
        bool showLyrics = LyricsToggleBtn.IsChecked == true;
        LyricsView.Visibility = showLyrics ? Visibility.Visible : Visibility.Collapsed;
        if (showLyrics) { _activeLineIdx = -2; UpdateLyricsPanel(force: true); }
    }

    private void ClosePlayer_Click(object sender, RoutedEventArgs e)
    {
        if (App.MainWin?.IsFullscreen == true) App.MainWin.ToggleFullscreen();
        else App.MainWin?.SetActive("home");
    }

    private void Fullscreen_Click(object sender, RoutedEventArgs e) => App.MainWin?.ToggleFullscreen();

    private void QueueToggle_Click(object sender, RoutedEventArgs e)
    {
        QueueDrawer.Visibility = QueueToggleBtn.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
    }

    public void ShowQueue()
    {
        QueueToggleBtn.IsChecked = true;
        QueueDrawer.Visibility = Visibility.Visible;
    }

    private void Tick()
    {
        var pos = App.Playback.PositionSecs; var dur = App.Playback.DurationSecs;
        if (dur > 0 && !_seeking) SeekSlider.Value = pos * 100.0 / dur;
        TimeElapsedText.Text = Fmt(pos);
        TimeRemainingText.Text = App.State.Settings.ShowTotalDuration
            ? Fmt(dur)
            : $"-{Fmt(Math.Max(0, dur - pos))}";
        if (LyricsView.Visibility == Visibility.Visible) UpdateLyricsPanel();
    }
    private static string Fmt(double s) => s <= 0 ? "0:00" : TimeSpan.FromSeconds(s).ToString(@"m\:ss");

    private void PlayerVolume_Changed(object sender, Microsoft.UI.Xaml.Controls.Primitives.RangeBaseValueChangedEventArgs e)
    {
        try { App.Playback.SetVolume(e.NewValue); } catch { }
        var pct = $"{(int)Math.Round(e.NewValue * 100)}%";
        try { ToolTipService.SetToolTip(PlayerVolumeSlider, pct); } catch { }
        try { if (PlayerVolumePercentLabel is not null) PlayerVolumePercentLabel.Text = pct; } catch { }
        try { if (PlayerVolumeText is not null) PlayerVolumeText.Text = pct; } catch { }
    }

    private void Seek_ValueChanged(object sender, Microsoft.UI.Xaml.Controls.Primitives.RangeBaseValueChangedEventArgs e)
    {
        var dur = App.Playback.DurationSecs;
        if (dur <= 0) return;
        var t = Fmt(e.NewValue * dur / 100.0);
        try { ToolTipService.SetToolTip(SeekSlider, t); } catch { }
        try { if (SeekTimeLabel is not null) SeekTimeLabel.Text = t; } catch { }
        _seeking = true;
        App.Playback.Seek(TimeSpan.FromSeconds(e.NewValue * dur / 100.0));
        _seeking = false;
    }

    private void Play_Click(object sender, RoutedEventArgs e) { App.Playback.TogglePlayPause(); RefreshHeader(); }
    private async void Next_Click(object sender, RoutedEventArgs e) => await App.Playback.NextAsync();
    private async void Prev_Click(object sender, RoutedEventArgs e) => await App.Playback.PreviousAsync();

    private async void Shuffle_Click(object sender, RoutedEventArgs e)
    {
        var r = RustCore.Call<System.Text.Json.Nodes.JsonObject>("queue_set_shuffle", new System.Text.Json.Nodes.JsonObject
        { ["state"] = RustCore.Detach(App.State.QueueState), ["on"] = ShuffleTgl.IsChecked == true, ["reseed"] = Environment.TickCount });
        if (r?["state"] is System.Text.Json.Nodes.JsonObject st) App.State.QueueState = RustCore.Detach(st)!;
        await Task.CompletedTask;
    }
    private void Repeat_Click(object sender, RoutedEventArgs e)
    {
        var cur = App.State.QueueState["repeat"]?.GetValue<string>() ?? "Off";
        App.State.QueueState["repeat"] = cur switch { "Off" => "All", "All" => "One", _ => "Off" };
        RepeatTgl.IsChecked = (App.State.QueueState["repeat"]?.GetValue<string>() ?? "Off") != "Off";
        App.State.Save();
    }

    private void BestPart_Click(object sender, RoutedEventArgs e)
    {
        // 1.10 Best Part button (artwork). Lite build approximates the most-
        // replayed chorus from local listen density = midpoint of the track;
        // documented in KNOWN-LIMITATIONS.md.
        var dur = App.Playback.DurationSecs;
        if (dur <= 0) { StatusText.Text = "No duration yet."; return; }
        App.Playback.Seek(TimeSpan.FromSeconds(dur * 0.42));
        StatusText.Text = "Best Part (~42%): chorus jump. Lite build uses local approximation.";
    }

    private void Video_Click(object sender, RoutedEventArgs e)
    {
        bool on = VideoTgl.IsChecked == true;
        if (on) App.MainWin?.AttachPlayer(VideoHost); else App.MainWin?.RestorePlayerHost();
        VideoHost.Visibility = on ? Visibility.Visible : Visibility.Collapsed;
        if (App.Playback.Current is { } t) t.IsVideo = on;
        StatusText.Text = on ? "Video on (same stream; music-video renditions need a signed session)." : "Audio only.";
    }

    private void Automix_Click(object sender, RoutedEventArgs e)
    {
        App.State.Settings.Automix = AutomixTgl.IsChecked == true;
        StatusText.Text = App.State.Settings.Automix
            ? "Automix on — transition lengths come from the Rust planner (Lite mode: gapless, no ONNX model download)."
            : "Automix off.";
        App.State.Save();
    }

    private void Sleep_Click(object sender, RoutedEventArgs e)
    {
        App.Playback.StartSleepTimer(TimeSpan.FromMinutes(30));
        StatusText.Text = "Sleep timer 30:00 (30s fade-out if enabled).";
    }

    private async void ShareLyrics_Click(object sender, RoutedEventArgs e)
    {
        var pos = App.Playback.PositionSecs;
        int idx = 0;
        for (int i = 0; i < _lyrics.Count; i++) if (pos >= _lyrics[i].Start) idx = i;
        var lines = _lyrics.Skip(idx).Take(2).Select(l => l.Text).ToList();
        var text = App.Playback.Current is { } t ? $"{t.Title} — {t.Artist}\n{string.Join("\n", lines)}\nvia RustChord" : string.Join("\n", lines);
        var pkg = new Windows.ApplicationModel.DataTransfer.DataPackage();
        pkg.SetText(text);
        Windows.ApplicationModel.DataTransfer.Clipboard.SetContent(pkg);
        StatusText.Text = "Lyric lines copied as share card text.";
        await Task.CompletedTask;
    }

    private async void QueueList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (QueueList.SelectedItem is TrackRow row && !RowActions.SuppressSelectionPlay)
            await App.Playback.PlayTracksAsync(App.State.QueueTracks.ToList(), App.State.QueueTracks.ToList().FindIndex(t => t.Id == row.TrackObj.Id));
    }

    private void RowLike_Click(object sender, RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) { RowActions.ToggleLike(t); QueueList.ItemsSource = TrackRow.From(App.State.QueueTracks.ToList()); } }
    private async void RowDownload_Click(object sender, RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) await RowActions.DownloadAsync(t); }
    private void RowAdd_Click(object sender, RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) RowActions.AddNext(t); }
}
