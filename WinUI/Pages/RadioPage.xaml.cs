using BitChordWinUI.Services;
using Microsoft.UI.Xaml.Controls;

namespace BitChordWinUI.Pages;

public sealed partial class RadioPage : Page
{
    private readonly InnertubeService _yt = new();
    private readonly List<Track> _tracks = new();

    public RadioPage()
    {
        InitializeComponent();
        Loaded += (_, _) =>
        {
            try
            {
                var now = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
                var r = RustCore.Call<System.Text.Json.Nodes.JsonObject>("stats_query", new System.Text.Json.Nodes.JsonObject
                {
                    ["state"] = RustCore.Detach(App.State.StatsState), ["from"] = now - 90L * 86400, ["to"] = now,
                });
                var artists = r?["top_artists"]?.AsArray().Select(a => a[0]!.GetValue<string>()).ToList() ?? new();
                ArtistList.ItemsSource = artists;
            }
            catch { }
        };
    }

    private async void Start_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e) => await StartRadioForAsync(SeedBox.Text);
    private async void ArtistList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    { if (ArtistList.SelectedItem is string a) await StartRadioForAsync(a); }

    private async Task StartRadioForAsync(string seedText)
    {
        var seed = seedText.Trim();
        if (seed.Length == 0) { StatusText.Text = "Type a song or artist first."; return; }
        StatusText.Text = "Finding a seed track…";
        try
        {
            var found = await _yt.SearchAsync(seed, songsOnly: true);
            if (found.Count == 0) { StatusText.Text = "No seed track found."; return; }
            var radio = await _yt.RadioAsync(found[0].Id);
            var list = radio.Count > 0 ? radio : found;
            _tracks.Clear(); _tracks.AddRange(list);
            TrackList.ItemsSource = TrackRow.From(_tracks);
            await App.Playback.PlayTracksAsync(list, 0);
            StatusText.Text = $"Radio from “{found[0].Title}” — {list.Count} tracks";
        }
        catch (Exception ex) { StatusText.Text = ex.Message; }
    }

    private async void TrackList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    { if (TrackList.SelectedItem is TrackRow row && !RowActions.SuppressSelectionPlay) await App.Playback.PlayTracksAsync(_tracks, _tracks.IndexOf(row.TrackObj)); }

    private void RowLike_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) { RowActions.ToggleLike(t); TrackList.ItemsSource = TrackRow.From(_tracks); } }
    private async void RowDownload_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) await RowActions.DownloadAsync(t); }
    private void RowAdd_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) RowActions.AddNext(t); }
}
