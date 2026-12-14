using BitChordWinUI.Services;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;

namespace BitChordWinUI.Pages;

public sealed partial class LibraryPage : Page
{
    private List<Track> _tracks = new();
    private List<Track>? _localCache;
    private readonly InnertubeService _yt = new();

    public LibraryPage()
    {
        InitializeComponent();
        PathBox.Text = Environment.GetFolderPath(Environment.SpecialFolder.MyMusic);
        Loaded += (_, _) => ShowSection(App.State.LibrarySection);
    }

    private void Section_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        if ((sender as Button)?.Tag is string s) ShowSection(s);
    }

    private void ShowSection(string section)
    {
        App.State.LibrarySection = section;
        _tracks = section switch
        {
            "liked" => App.State.Liked.ToList(),
            "playlist" => App.State.Playlists.FirstOrDefault(p => p.Id == App.State.SelectedPlaylistId)?.Tracks.ToList() ?? new(),
            "local" => _localCache ?? new(),
            "downloads" => App.State.Downloads.Where(d => d.State == "Done").Select(d => new Track { Id = d.DestPath, Title = d.Title, Artist = "Downloaded", Source = "Local", StreamUrl = d.DestPath }).ToList(),
            "cached" => CachedTracks(),
            _ => App.State.Liked.Concat(App.State.Playlists.SelectMany(p => p.Tracks)).ToList(),
        };
        TrackList.ItemsSource = TrackRow.From(_tracks);
        AccountList.Visibility = section == "account" ? Microsoft.UI.Xaml.Visibility.Visible : Microsoft.UI.Xaml.Visibility.Collapsed;
        if (section == "account") _ = LoadAccountPlaylistsAsync();
        StatusText.Text = $"{_tracks.Count} tracks";
        if (section == "local" && _localCache is null) StatusText.Text = "Press Scan to load your Music folder.";
        if (section == "playlist" && App.State.SelectedPlaylistId is null) StatusText.Text = "Pick a playlist in the sidebar.";
    }

    private async Task LoadAccountPlaylistsAsync()
    {
        if (!SessionStore.HasSession)
        {
            AccountList.ItemsSource = null;
            StatusText.Text = "Đăng nhập YouTube Music (avatar góc trên phải) để xem playlist từ tài khoản của bạn — bìa playlist sẽ hiện ở đây.";
            return;
        }
        StatusText.Text = "Đang tải playlist từ tài khoản…";
        try
        {
            var refs = await _yt.LibraryPlaylistsAsync();
            var rows = refs.Select(r =>
            {
                Microsoft.UI.Xaml.Media.Imaging.BitmapImage? img = null;
                if (Uri.TryCreate(r.ArtworkUrl, UriKind.Absolute, out var uri))
                {
                    try { img = new Microsoft.UI.Xaml.Media.Imaging.BitmapImage(uri) { DecodePixelWidth = 128 }; } catch { }
                }
                return new PlaylistCardRow { Title = r.Title, Subtitle = r.Subtitle, Img = img, Ref = r };
            }).ToList();
            AccountList.ItemsSource = rows;
            StatusText.Text = $"{rows.Count} mục từ tài khoản — bấm một playlist để tải bài hát.";
        }
        catch (Exception ex) { StatusText.Text = $"Không tải được playlist tài khoản: {ex.Message}"; }
    }

    private async void AccountList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (AccountList.SelectedItem is not PlaylistCardRow row) return;
        StatusText.Text = $"Đang tải “{row.Title}”…";
        try
        {
            var tracks = await _yt.BrowsePlaylistAsync(row.Ref.Id);
            if (tracks.Count == 0) { StatusText.Text = "Playlist này chưa có bài tải được (cần đăng nhập hoặc playlist trống)."; return; }
            _tracks = tracks;
            TrackList.ItemsSource = TrackRow.From(_tracks);
            StatusText.Text = $"{tracks.Count} bài — bấm để phát.";
        }
        catch (Exception ex) { StatusText.Text = ex.Message; }
    }

    private List<Track> CachedTracks()
    {
        var ids = new List<string>();
        try
        {
            foreach (var n in App.State.CacheState["entries"]?.AsArray() ?? new System.Text.Json.Nodes.JsonArray())
                if (n.AsArray().Count > 0) ids.Add(n[0]!.GetValue<string>());
        }
        catch { }
        var known = App.State.Liked.Concat(App.State.Playlists.SelectMany(p => p.Tracks)).ToList();
        return ids.Select(id => known.FirstOrDefault(t => t.Id == id) ?? new Track { Id = id, Title = id, Artist = "Cached" }).ToList();
    }

    private async void Scan_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        StatusText.Text = "Scanning…";
        var tracks = await LocalMusicService.ScanAsync(PathBox.Text.Trim(), App.State.Settings.FilterNonMusicLocal);
        _localCache = tracks;
        if (App.State.LibrarySection != "local") ShowSection("local"); else { _tracks = tracks; TrackList.ItemsSource = TrackRow.From(_tracks); }
        StatusText.Text = $"{tracks.Count} local tracks (non-music filter {(App.State.Settings.FilterNonMusicLocal ? "on" : "off")})";
    }

    private Track? Selected => (TrackList.SelectedItem as TrackRow)?.TrackObj;

    private async void TrackList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (Selected is { } t && !RowActions.SuppressSelectionPlay)
            await App.Playback.PlayTracksAsync(_tracks, _tracks.IndexOf(t));
    }
    private async void TrackList_DoubleTapped(object sender, DoubleTappedRoutedEventArgs e)
    { if (Selected is { } t) await App.Playback.PlayTracksAsync(_tracks, _tracks.IndexOf(t)); }

    private void MoveUp_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e) => MoveSelected(-1);
    private void MoveDown_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e) => MoveSelected(1);
    private void MoveSelected(int dir)
    {
        var pl = App.State.Playlists.FirstOrDefault(p => p.Id == App.State.SelectedPlaylistId);
        if (pl is null || Selected is null) { StatusText.Text = "Reorder works inside a playlist (sidebar → Playlist)."; return; }
        int i = pl.Tracks.FindIndex(t => t.Id == Selected.Id);
        int j = i + dir;
        if (i < 0 || j < 0 || j >= pl.Tracks.Count) return;
        (pl.Tracks[i], pl.Tracks[j]) = (pl.Tracks[j], pl.Tracks[i]);
        App.State.Save(); ShowSection("playlist");
    }

    private void Remove_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        if (Selected is not { } t) return;
        if (App.State.LibrarySection == "liked") App.State.Liked.Remove(App.State.Liked.First(x => x.Id == t.Id));
        else if (App.State.LibrarySection == "playlist")
        {
            var pl = App.State.Playlists.FirstOrDefault(p => p.Id == App.State.SelectedPlaylistId);
            pl?.Tracks.RemoveAll(x => x.Id == t.Id);
        }
        else { StatusText.Text = "Remove applies to Liked / your playlists."; return; }
        App.State.Save(); ShowSection(App.State.LibrarySection);
    }

    private void RowLike_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) { RowActions.ToggleLike(t); TrackList.ItemsSource = TrackRow.From(_tracks); } }
    private async void RowDownload_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) await RowActions.DownloadAsync(t); }
    private void RowAdd_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) RowActions.AddNext(t); }
}
