using BitChordWinUI.Services;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media.Imaging;

namespace BitChordWinUI.Pages;

public sealed partial class HomePage : Page
{
    private readonly InnertubeService _yt = new();
    private readonly List<Track> _tracks = new();

    public HomePage()
    {
        InitializeComponent();
        CoreBadge.Text = RustCore.Available ? "Rust core: ready" : "Rust core: missing (Lite fallback)";
        TopPicksBtn.Content = $"Hide Recents: {(App.State.Settings.HideRecents ? "On" : "Off")}";
        RecentsHeader.Visibility = App.State.Settings.HideRecents ? Microsoft.UI.Xaml.Visibility.Collapsed : Microsoft.UI.Xaml.Visibility.Visible;
        Loaded += async (_, _) =>
        {
            if (App.State.QueueTracks.Count > 0)
            {
                _tracks.Clear(); _tracks.AddRange(App.State.QueueTracks);
                TrackList.ItemsSource = TrackRow.From(_tracks);
                BuildTopPicks();
            }
            else await LoadHomeAsync();
        };
    }

    private async Task LoadHomeAsync()
    {
        StatusText.Text = "Loading Home…";
        try
        {
            var tracks = await _yt.HomeAsync();
            if (tracks.Count == 0) { StatusText.Text = "Home returned no tracks (network or bot check). Try Search, or Library for local music."; return; }
            _tracks.Clear(); _tracks.AddRange(tracks);
            TrackList.ItemsSource = TrackRow.From(_tracks);
            BuildTopPicks();
            StatusText.Text = App.State.Settings.LiteMode ? "Loaded. Lite mode: artwork kept at 256px, animations off." : "Loaded.";
        }
        catch (Exception ex) { StatusText.Text = $"Load failed: {ex.Message}"; }
    }

    private async void LoadHome_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e) => await LoadHomeAsync();
    private void ToggleHideRecents_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        App.State.Settings.HideRecents = !App.State.Settings.HideRecents;
        TopPicksBtn.Content = $"Hide Recents: {(App.State.Settings.HideRecents ? "On" : "Off")}";
        RecentsHeader.Visibility = App.State.Settings.HideRecents ? Microsoft.UI.Xaml.Visibility.Collapsed : Microsoft.UI.Xaml.Visibility.Visible;
        TrackList.Visibility = App.State.Settings.HideRecents ? Microsoft.UI.Xaml.Visibility.Collapsed : Microsoft.UI.Xaml.Visibility.Visible;
        App.State.Save();
    }

    private async void TrackList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (TrackList.SelectedItem is TrackRow row && !RowActions.SuppressSelectionPlay)
        {
            var t = row.TrackObj;
            StatusText.Text = $"Playing {t.Title}…";
            await App.Playback.PlayTracksAsync(_tracks, _tracks.IndexOf(t));
        }
    }

    private sealed class TrackCard
    {
        public string Title { get; set; } = "";
        public string Artist { get; set; } = "";
        public BitmapImage? Img { get; set; }
        public Track TrackObj { get; set; } = new();
    }

    private void BuildTopPicks()
    {
        // Top Picks for You (1.9): built from listening when available,
        // otherwise the first artwork-rich Home tracks. Cards, not rows.
        var cards = new List<TrackCard>();
        IEnumerable<Track> ordered = _tracks;
        try
        {
            var now = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
            var r = RustCore.Call<System.Text.Json.Nodes.JsonObject>("stats_query", new System.Text.Json.Nodes.JsonObject
            { ["state"] = RustCore.Detach(App.State.StatsState), ["from"] = now - 90L * 86400, ["to"] = now });
            var topTitles = (r?["top_tracks"]?.AsArray() ?? new System.Text.Json.Nodes.JsonArray()).Select(a => a[0]!.GetValue<string>()).ToList();
            if (topTitles.Count > 0)
                ordered = _tracks.OrderBy(t => { int i = topTitles.IndexOf(t.Title); return i < 0 ? int.MaxValue : i; });
        }
        catch { }
        foreach (var t in ordered.Where(t => !string.IsNullOrEmpty(t.ArtworkUrl)).Take(10))
        {
            BitmapImage? img = null;
            if (Uri.TryCreate(t.ArtworkUrl, UriKind.Absolute, out var uri))
                img = new BitmapImage(uri) { DecodePixelWidth = 320 };
            cards.Add(new TrackCard { Title = t.Title, Artist = t.Artist, Img = img, TrackObj = t });
        }
        TopPicksList.ItemsSource = cards;
        TopPicksHeader.Visibility = cards.Count > 0 ? Microsoft.UI.Xaml.Visibility.Visible : Microsoft.UI.Xaml.Visibility.Collapsed;
        TopPicksList.Visibility = cards.Count > 0 ? Microsoft.UI.Xaml.Visibility.Visible : Microsoft.UI.Xaml.Visibility.Collapsed;
    }

    private async void TopPicks_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (TopPicksList.SelectedItem is TrackCard card && !RowActions.SuppressSelectionPlay)
            await App.Playback.PlayTracksAsync(_tracks, _tracks.IndexOf(card.TrackObj));
    }

    private void RowLike_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) { RowActions.ToggleLike(t); TrackList.ItemsSource = TrackRow.From(_tracks); } }
    private async void RowDownload_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) await RowActions.DownloadAsync(t); }
    private void RowAdd_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) RowActions.AddNext(t); }
}
