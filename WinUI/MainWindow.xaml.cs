using BitChordWinUI.Pages;
using BitChordWinUI.Services;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;
using Windows.Graphics;

namespace BitChordWinUI;

public sealed partial class MainWindow : Window
{
    static MainWindow() { StartupLog.Write("MainWindow static ctor"); }
    private readonly InnertubeService _yt = new();
    private string _activeTag = "home";

    public MainWindow()
    {
        StartupLog.Write("MainWindow.ctor begin");
        InitializeComponent();
        StartupLog.Write("MainWindow.InitializeComponent done");
        Title = "RustChord";
        try
        {
            if (AppWindow.Presenter is Microsoft.UI.Windowing.OverlappedPresenter presenter)
            {
                presenter.IsMaximizable = true;
                presenter.Maximize();
            }
            else AppWindow.Resize(new SizeInt32 { Width = 1280, Height = 800 });
        }
        catch { try { AppWindow.Resize(new SizeInt32 { Width = 1280, Height = 800 }); } catch { } }
        // Native drag region over the transport bar (1.8 desktop had this too)
        ExtendsContentIntoTitleBar = true;
        try { SetTitleBar(TopBar); } catch { }
        // Apple-Music-on-Windows look is dark in the screenshot; Lite mode has no Mica blur cost either way.
        ContentFrameworkThemeDark();
        if (App.State.Settings.UseMica && !App.State.Settings.LiteMode)
        { try { SystemBackdrop = new MicaBackdrop(); } catch { } }

        PlayerHost.SetMediaPlayer(App.Playback.Player);
        App.Playback.Element = PlayerHost;
        StartupLog.Write("PlayerHost.SetMediaPlayer done");
        // WebView2 is used ONLY for the login page (YouTube session), never for playback.
        App.Playback.TrackChanged += track => _ = DispatcherQueue.EnqueueAsync(() =>
        {
            NowPlayingTitle.Text = track is null ? "" : $"{track.Title} — {track.Artist}";
            NowPlayingText.Visibility = track is null ? Visibility.Visible : Visibility.Collapsed;
            NowPlayingArt.Source = null;
            if (track is not null && !string.IsNullOrEmpty(track.ArtworkUrl) && Uri.TryCreate(track.ArtworkUrl, UriKind.Absolute, out var auri))
            {
                try { NowPlayingArt.Source = new Microsoft.UI.Xaml.Media.Imaging.BitmapImage(auri) { DecodePixelWidth = 64 }; } catch { }
            }
            PlayIcon.Symbol = App.Playback.IsPlaying ? Symbol.Pause : Symbol.Play;
        });
        App.Playback.PlayStateChanged += () => _ = DispatcherQueue.EnqueueAsync(() =>
            PlayIcon.Symbol = App.Playback.IsPlaying ? Symbol.Pause : Symbol.Play);
        App.Playback.PositionChanged += () => _ = DispatcherQueue.EnqueueAsync(() =>
        {
            if (!string.IsNullOrEmpty(App.State.StatusMessage)) StatusText.Text = App.State.StatusMessage;
            var pos = App.Playback.PositionSecs;
            NowPlayingTime.Text = pos > 0 ? TimeSpan.FromSeconds(pos).ToString(@"m\:ss") : "";
        });

        SidebarPlaylists.ItemsSource = App.State.Playlists;
        ContentFrame.Navigated += (s, e) =>
        {
            // Page templates (Button content etc.) only exist after Loaded.
            if (e.Content is FrameworkElement fe)
                fe.Loaded += (_, _) => { try { L10n.ApplyTree(fe); } catch { } };
        };
        Activated += (_, _) => ApplyLanguage();
        ApplyLanguage();
        ApplyIcon();
        SetActive("home");
        // Templates (Button content) exist only after first layout pass.
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () => ApplyLanguage());
    }

    private void ContentFrameworkThemeDark()
    {
        try { if (Content is FrameworkElement fe) fe.RequestedTheme = ElementTheme.Dark; } catch { }
    }

    public void ApplyLanguage()
    {
        try { L10n.ApplyTree(Content as Microsoft.UI.Xaml.DependencyObject); } catch { }
    }

    /// Icon variants ship in Assets (BitChord originals: APK launcher icon,
    /// APK round icon, SVG mark, PNG logo). Default = the APK icon.
    public void ApplyIcon()
    {
        try
        {
            // Default = the APK's own Logo.svg artwork (vector, renders on any
            // Windows build; older WIC lacks WebP decoding for the .webp).
            var (uriText, isSvg) = (App.State.Settings.AppIcon ?? "apk") switch
            {
                "mark" => ("ms-appx:///Assets/logo_mark.svg", true),
                "logo" => ("ms-appx:///Assets/logo.png", false),
                "apkround" => ("ms-appx:///Assets/icon-apk-round.webp", false),
                "apkweb" => ("ms-appx:///Assets/icon-apk.webp", false),
                _ => ("ms-appx:///Assets/icon-apk.svg", true),
            };
            Microsoft.UI.Xaml.Media.ImageSource src = isSvg
                ? new Microsoft.UI.Xaml.Media.Imaging.SvgImageSource(new Uri(uriText))
                : new Microsoft.UI.Xaml.Media.Imaging.BitmapImage(new Uri(uriText));
            TopLogoImg.Source = src;
            AvatarLogoImg.Source = src;
        }
        catch (Exception ex) { StartupLog.Write($"ApplyIcon failed: {ex.Message}"); }
    }

    [System.Runtime.InteropServices.DllImport("user32.dll")]
    private static extern bool SetForegroundWindow(IntPtr hWnd);

    [System.Runtime.InteropServices.DllImport("user32.dll")]
    private static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int x, int y, int cx, int cy, uint flags);

    private static readonly IntPtr HWND_TOP = new(0);

    public void BringToFront()
    {
        try
        {
            var hwnd = GetHwnd();
            if (hwnd == IntPtr.Zero) return;
            SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010);
            SetForegroundWindow(hwnd);
        }
        catch (Exception ex) { StartupLog.Write($"BringToFront failed: {ex.Message}"); }
    }

    private IntPtr GetHwnd()
    {
        try
        {
            var t = Type.GetType("Microsoft.UI.Win32Interop.WindowNative, Microsoft.WinUI")
                 ?? Type.GetType("Microsoft.UI.Win32Interop.WindowNative, Microsoft.UI.Xaml");
            var m = t?.GetMethod("GetWindowHandle");
            if (m?.Invoke(null, new object[] { this }) is IntPtr h && h != IntPtr.Zero) return h;
        }
        catch { }
        try { return (IntPtr)AppWindow.Id.Value; } catch { }
        return IntPtr.Zero;
    }

    public void ShowStatus(string msg)
    {
        App.State.StatusMessage = msg;
        try { StatusText.Text = msg; } catch { }
    }
    public void RefreshStatus() => ShowStatus(App.State.StatusMessage ?? "");

    public void SetActive(string tag)
    {
        _activeTag = tag;
        Type page = tag switch
        {
            "explore" => typeof(ExplorePage),
            "radio" => typeof(RadioPage),
            "search" => typeof(SearchPage),
            "library" or "liked" => typeof(LibraryPage),
            "downloads" => typeof(DownloadsPage),
            "replay" => typeof(ReplayPage),
            "player" => typeof(PlayerPage),
            "settings" => typeof(SettingsPage),
            "login" => typeof(LoginPage),
            _ => typeof(HomePage),
        };
        if (tag == "liked") App.State.LibrarySection = "liked";
        else if (tag == "library" && App.State.LibrarySection == "liked") App.State.LibrarySection = "library";
        if (ContentFrame.CurrentSourcePageType != page || tag == "liked")
            ContentFrame.Navigate(page);
        HighlightNav(tag);
    }

    private void HighlightNav(string tag)
    {
        // Solid selected pill like the screenshot (no blur/animation cost).
        foreach (var btn in new[] { NavHome, NavExplore, NavLibrary, NavSearch, NavSettings })
        {
            bool on = (btn.Tag as string) == tag;
            btn.Background = on ? new SolidColorBrush(Windows.UI.Color.FromArgb(255, 44, 44, 46)) : new SolidColorBrush(Windows.UI.Color.FromArgb(0, 0, 0, 0));
            btn.Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 255, 255, 255));
        }
    }

    public void GoPlayer() => SetActive("player");

    public void AttachPlayer(MediaPlayerElement element) => element.SetMediaPlayer(App.Playback.Player);
    public void RestorePlayerHost() => PlayerHost.SetMediaPlayer(App.Playback.Player);

    private void Nav_Click(object sender, RoutedEventArgs e)
    {
        if ((sender as Button)?.Tag is string tag) SetActive(tag);
    }

    private void Back_Click(object sender, RoutedEventArgs e)
    {
        if (ContentFrame.CanGoBack) ContentFrame.GoBack();
    }

    private void Play_Click(object sender, RoutedEventArgs e) => App.Playback.TogglePlayPause();
    private async void Next_Click(object sender, RoutedEventArgs e) => await App.Playback.NextAsync();
    private async void Prev_Click(object sender, RoutedEventArgs e) => await App.Playback.PreviousAsync();

    private async void Shuffle_Click(object sender, RoutedEventArgs e)
    {
        bool on = ShuffleBtn.IsChecked == true;
        var r = RustCore.Call<System.Text.Json.Nodes.JsonObject>("queue_set_shuffle", new System.Text.Json.Nodes.JsonObject
        {
            ["state"] = App.State.QueueState, ["on"] = on, ["reseed"] = Environment.TickCount,
        });
        if (r?["state"] is System.Text.Json.Nodes.JsonObject st) App.State.QueueState = RustCore.Detach(st)!;
        ShowStatus(on ? "Shuffle on (reseeded)" : "Shuffle off");
        await Task.CompletedTask;
    }

    private void Repeat_Click(object sender, RoutedEventArgs e)
    {
        var cur = App.State.QueueState["repeat"]?.GetValue<string>() ?? "Off";
        var next = cur switch { "Off" => "All", "All" => "One", _ => "Off" };
        App.State.QueueState["repeat"] = next;
        RepeatBtn.IsChecked = next != "Off";
        ShowStatus($"Repeat: {next}");
        App.State.Save();
    }

    private void Vol_ValueChanged(object sender, RangeBaseValueChangedEventArgs e) => App.Playback.SetVolume(e.NewValue);
    private void Queue_Click(object sender, RoutedEventArgs e) => GoPlayer();
    private void Lyrics_Click(object sender, RoutedEventArgs e) => GoPlayer();
    private void Output_Click(object sender, RoutedEventArgs e) => ShowStatus(string.IsNullOrEmpty(App.State.Settings.OutputDevice) ? "Output: System default" : $"Output: {App.State.Settings.OutputDevice}");
    private void Avatar_Click(object sender, RoutedEventArgs e) => SetActive("login");

    // Sidebar + top search both feed the Search page (pending query hand-off)
    public void SubmitSearch(string query)
    {
        App.State.PendingSearchQuery = query;
        SetActive("search");
        if (ContentFrame.Content is SearchPage sp) _ = sp.RunSearchAsync(query);
    }

    private async void SidebarSearch_TextChanged(AutoSuggestBox sender, AutoSuggestBoxTextChangedEventArgs args)
    {
        if (args.Reason != AutoSuggestionBoxTextChangeReason.UserInput) return;
        var q = sender.Text.Trim();
        if (q.Length < 2) { sender.ItemsSource = Array.Empty<string>(); return; }
        try { sender.ItemsSource = await _yt.SuggestionsAsync(q); }
        catch { /* best-effort typeahead */ }
    }
    private void SidebarSearch_SuggestionChosen(AutoSuggestBox sender, AutoSuggestBoxSuggestionChosenEventArgs args)
        => SubmitSearch(args.SelectedItem?.ToString() ?? sender.Text);
    private void SidebarSearch_QuerySubmitted(AutoSuggestBox sender, AutoSuggestBoxQuerySubmittedEventArgs args)
        => SubmitSearch(sender.Text);

    private void SidebarPlaylists_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (SidebarPlaylists.SelectedItem is Playlist p)
        {
            App.State.LibrarySection = "playlist";
            App.State.SelectedPlaylistId = p.Id;
            SetActive("library");
        }
    }

    private async void NewPlaylist_Click(object sender, RoutedEventArgs e)
    {
        var name = $"Playlist {App.State.Playlists.Count + 1}";
        App.State.Playlists.Add(new Playlist { Id = $"pl-{DateTimeOffset.UtcNow.ToUnixTimeSeconds()}", Title = name, Editable = true });
        App.State.Save();
        ShowStatus($"Created “{name}”");
        await Task.CompletedTask;
    }
}
