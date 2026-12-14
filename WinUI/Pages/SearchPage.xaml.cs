using BitChordWinUI.Services;
using Microsoft.UI.Xaml.Controls;

namespace BitChordWinUI.Pages;

public sealed partial class SearchPage : Page
{
    private readonly InnertubeService _yt = new();
    private readonly List<Track> _results = new();
    private CancellationTokenSource? _cts;
    private readonly DownloadService _dl = new();

    public SearchPage()
    {
        InitializeComponent();
        Loaded += (_, _) =>
        {
            if (!string.IsNullOrWhiteSpace(App.State.PendingSearchQuery))
            {
                SearchBox.Text = App.State.PendingSearchQuery;
                _ = DoSearchAsync(App.State.PendingSearchQuery);
                App.State.PendingSearchQuery = null;
            }
        };
    }

    public Task RunSearchAsync(string query)
    {
        SearchBox.Text = query;
        return DoSearchAsync(query);
    }

    private async void SearchBox_TextChanged(AutoSuggestBox sender, AutoSuggestBoxTextChangedEventArgs args)
    {
        if (args.Reason != AutoSuggestionBoxTextChangeReason.UserInput) return;
        var q = sender.Text.Trim();
        if (q.Length < 2) { sender.ItemsSource = Array.Empty<string>(); return; }
        _cts?.Cancel(); _cts = new CancellationTokenSource();
        try
        {
            var s = await _yt.SuggestionsAsync(q, _cts.Token); // Rust parses, capped at 15 (1.8)
            sender.ItemsSource = s;
        }
        catch (OperationCanceledException) { }
        catch { /* typeahead is best-effort */ }
    }

    private void SearchBox_SuggestionChosen(AutoSuggestBox sender, AutoSuggestBoxSuggestionChosenEventArgs args)
        => _ = DoSearchAsync(args.SelectedItem?.ToString() ?? sender.Text);

    private void SearchBox_QuerySubmitted(AutoSuggestBox sender, AutoSuggestBoxQuerySubmittedEventArgs args)
        => _ = DoSearchAsync(sender.Text);

    private void Filter_Changed(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        if (!IsLoaded) return;
        if (!string.IsNullOrWhiteSpace(SearchBox.Text)) _ = DoSearchAsync(SearchBox.Text);
    }

    private async Task DoSearchAsync(string query)
    {
        query = query.Trim();
        if (query.Length == 0) return;
        StatusText.Text = "Searching…";
        try
        {
            if (FilterLibrary.IsChecked == true)
            {
                // 1.10: filter YouTube Music results to your library
                var likedIds = App.State.Liked.Select(t => t.Id).ToHashSet();
                var all = await _yt.SearchAsync(query);
                _results.Clear(); _results.AddRange(all.Where(t => likedIds.Contains(t.Id)));
                StatusText.Text = _results.Count == 0 ? "No matches in your Liked songs." : $"{_results.Count} in your library.";
            }
            else
            {
                var tracks = await _yt.SearchAsync(query, songsOnly: FilterSongs.IsChecked == true);
                _results.Clear(); _results.AddRange(tracks);
                StatusText.Text = $"{tracks.Count} results";
            }
            ResultList.ItemsSource = TrackRow.From(_results);
            UpdateOtherVersionsCard();
        }
        catch (Exception ex) { StatusText.Text = $"Search failed: {ex.Message}"; }
    }

    private Track? Selected => (ResultList.SelectedItem as TrackRow)?.TrackObj;
    private Track? _otherTrack;

    private void UpdateOtherVersionsCard()
    {
        _otherTrack = _results.FirstOrDefault(t => !string.IsNullOrEmpty(t.ArtworkUrl));
        if (_otherTrack is null) { OtherVersionsPanel.Visibility = Microsoft.UI.Xaml.Visibility.Collapsed; return; }
        OtherTitle.Text = _otherTrack.Title;
        OtherArtist.Text = $"Album • {_otherTrack.Artist}";
        OtherArtworkImg.Source = null;
        if (Uri.TryCreate(_otherTrack.ArtworkUrl, UriKind.Absolute, out var uri))
            OtherArtworkImg.Source = new Microsoft.UI.Xaml.Media.Imaging.BitmapImage(uri) { DecodePixelWidth = 320 };
        OtherVersionsPanel.Visibility = Microsoft.UI.Xaml.Visibility.Visible;
    }

    private async void OtherCard_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        if (_otherTrack is { } t) await App.Playback.PlayTracksAsync(_results, _results.IndexOf(t));
    }

    private void RowLike_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) { RowActions.ToggleLike(t); ResultList.ItemsSource = TrackRow.From(_results); } }
    private async void RowDownload_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) await RowActions.DownloadAsync(t); }
    private void RowAdd_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) RowActions.AddNext(t); }

    private async void ResultList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        bool on = Selected is not null;
        QueueBtn.IsEnabled = RadioBtn.IsEnabled = LikeBtn.IsEnabled = DlBtn.IsEnabled = on;
        // Click a song -> hear it (Apple Music behaviour). Row buttons are exempt.
        if (Selected is { } t && !RowActions.SuppressSelectionPlay)
            await App.Playback.PlayTracksAsync(_results, _results.IndexOf(t));
    }

    private async void ResultList_DoubleTapped(object sender, Microsoft.UI.Xaml.Input.DoubleTappedRoutedEventArgs e)
    {
        if (Selected is { } t) await App.Playback.PlayTracksAsync(_results, _results.IndexOf(t));
    }

    private async void QueueSelected_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        if (Selected is not { } t) return;
        var arr = System.Text.Json.JsonSerializer.SerializeToNode(new[] { t });
        var r = RustCore.Call<System.Text.Json.Nodes.JsonObject>("queue_play_next", new System.Text.Json.Nodes.JsonObject
        {
            ["state"] = RustCore.Detach(App.State.QueueState), ["tracks_json"] = arr!.ToJsonString(),
        });
        if (r?["state"] is System.Text.Json.Nodes.JsonObject st) App.State.QueueState = RustCore.Detach(st)!;
        App.State.QueueTracks.Add(t); App.State.Save();
        StatusText.Text = $"Queued next: {t.Title}";
        await Task.CompletedTask;
    }

    private async void RadioSelected_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        if (Selected is not { } t) return;
        StatusText.Text = "Starting radio…";
        try
        {
            var radio = await _yt.RadioAsync(t.Id);
            if (radio.Count > 0) { await App.Playback.PlayTracksAsync(radio, 0); StatusText.Text = $"Radio started ({radio.Count} tracks)"; }
            else StatusText.Text = "Radio returned nothing.";
        }
        catch (Exception ex) { StatusText.Text = ex.Message; }
    }

    private void LikeSelected_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        if (Selected is not { } t) return;
        if (App.State.Liked.Any(x => x.Id == t.Id)) App.State.Liked.Remove(App.State.Liked.First(x => x.Id == t.Id));
        else
        {
            App.State.Liked.Add(t);
            if (App.State.Settings.KeepLikedDownloaded) StatusText.Text = "Liked. Keep-liked-downloaded is on: download it from Downloads to stay offline.";
            else StatusText.Text = "Liked ♥";
        }
        App.State.Save();
    }

    private async void DownloadSelected_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        if (Selected is not { } t) return;
        StatusText.Text = "Resolving download source…";
        var (url, err, _) = await _yt.ResolveStreamAsync(t.Id);
        if (url is null) { StatusText.Text = err; return; }
        var dir = Path.Combine(App.State.DataDir, "Downloads");
        await _dl.EnqueueAsync(t, url, dir);
        StatusText.Text = "Queued in Downloads (persists across restarts).";
    }
}
