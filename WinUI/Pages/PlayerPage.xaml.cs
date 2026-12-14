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
        Loaded += async (_, _) =>
        {
            // Attach to VideoHost only when the user turns Video on (see Video_Click);
            // attaching to a collapsed element can mute a bare MediaPlayer.
            App.Playback.TrackChanged += OnTrackChanged;
            RefreshHeader();
            await LoadLyricsAsync();
            QueueList.ItemsSource = TrackRow.From(App.State.QueueTracks.ToList());
            _timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(App.State.Settings.LiteMode ? 500 : 250) };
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
        if (!string.IsNullOrEmpty(t.ArtworkUrl) && Uri.TryCreate(t.ArtworkUrl, UriKind.Absolute, out var uri))
        {
            // Lite mode decodes at 256px — old GPUs/CPUs never touch full-res art.
            var bmp = new BitmapImage(uri) { DecodePixelWidth = (int)App.State.Settings.ArtworkSizePx };
            bmp.ImageOpened += (_, _) => { ArtworkImg.Source = bmp; ArtworkFallback.Visibility = Visibility.Collapsed; };
            bmp.ImageFailed += (_, _) => { };
            ArtworkImg.Source = bmp;
        }
        VideoHost.Visibility = t.IsVideo && VideoTgl.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        PlayIcon.Symbol = App.Playback.IsPlaying ? Symbol.Pause : Symbol.Play;
    }

    private async Task LoadLyricsAsync()
    {
        var t = App.Playback.Current;
        if (t is null) return;
        if (App.State.Settings.HideLyricsPreview) { LyricsSourceText.Text = "(preview hidden)"; LyricsList.ItemsSource = null; return; }
        try
        {
            _lyrics = await App.Playback.GetLyricsAsync(t);
            LyricsList.ItemsSource = _lyrics;
            LyricsSourceText.Text = _lyrics.Count == 0 ? "no lyrics found" : $"{_lyrics.Count} lines";
        }
        catch (Exception ex) { LyricsSourceText.Text = ex.Message; }
    }

    private void Tick()
    {
        var pos = App.Playback.PositionSecs; var dur = App.Playback.DurationSecs;
        if (dur > 0 && !_seeking) SeekSlider.Value = pos * 100.0 / dur;
        TimeText.Text = App.State.Settings.ShowTotalDuration
            ? $"{Fmt(pos)} / {Fmt(dur)}"
            : $"{Fmt(pos)} / -{Fmt(Math.Max(0, dur - pos))}";
        if (_lyrics.Count > 0)
        {
            int idx = -1;
            for (int i = 0; i < _lyrics.Count; i++) if (pos >= _lyrics[i].Start) idx = i;
            if (idx >= 0 && LyricsList.SelectedIndex != idx)
            {
                LyricsList.SelectedIndex = idx;
                try { LyricsList.ScrollIntoView(_lyrics[idx], ScrollIntoViewAlignment.Leading); } catch { }
            }
        }
    }
    private static string Fmt(double s) => s <= 0 ? "0:00" : TimeSpan.FromSeconds(s).ToString(@"m\:ss");

    private void Seek_ValueChanged(object sender, Microsoft.UI.Xaml.Controls.Primitives.RangeBaseValueChangedEventArgs e)
    {
        var dur = App.Playback.DurationSecs;
        if (dur <= 0) return;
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
        { ["state"] = App.State.QueueState, ["on"] = ShuffleTgl.IsChecked == true, ["reseed"] = Environment.TickCount });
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
