using BitChordWinUI.Services;
using Microsoft.UI.Xaml.Controls;

namespace BitChordWinUI.Pages;

public sealed partial class ExplorePage : Page
{
    private readonly InnertubeService _yt = new();
    private readonly List<Track> _tracks = new();

    public ExplorePage() { InitializeComponent(); }

    private async void Load_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        StatusText.Text = "Loading…";
        try
        {
            var t = await _yt.SearchAsync("trending music 2026", songsOnly: true);
            _tracks.Clear(); _tracks.AddRange(t);
            TrackList.ItemsSource = TrackRow.From(_tracks);
            StatusText.Text = $"{t.Count} tracks";
        }
        catch (Exception ex) { StatusText.Text = ex.Message; }
    }

    private void Card_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        if ((sender as Button)?.Tag is string q) App.MainWin?.SubmitSearch(q);
    }

    private async void TrackList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (TrackList.SelectedItem is TrackRow row && !RowActions.SuppressSelectionPlay) await App.Playback.PlayTracksAsync(_tracks, _tracks.IndexOf(row.TrackObj));
    }

    private void RowLike_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) { RowActions.ToggleLike(t); TrackList.ItemsSource = TrackRow.From(_tracks); } }
    private async void RowDownload_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) await RowActions.DownloadAsync(t); }
    private void RowAdd_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) RowActions.AddNext(t); }
}
