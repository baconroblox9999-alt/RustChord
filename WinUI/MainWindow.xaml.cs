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
        // NOTE: no custom title bar. Extending content into the title bar made
        // the top volume slider drag the whole window (caption hit-testing
        // wins over the slider thumb). The standard Windows title bar stays
        // (like Apple Music on Windows); the transport bar below it is plain
        // content, so the slider can never move the window. Tint the standard
        // frame dark so it matches the app instead of showing a white strip.
        try
        {
            var tb = AppWindow.TitleBar;
            var bg = Windows.UI.Color.FromArgb(255, 28, 28, 30);
            var fg = Windows.UI.Color.FromArgb(255, 255, 255, 255);
            var btnBg = Windows.UI.Color.FromArgb(0, 0, 0, 0);
            var hoverBg = Windows.UI.Color.FromArgb(255, 58, 58, 60);
            var pressedBg = Windows.UI.Color.FromArgb(255, 80, 80, 84);
            tb.BackgroundColor = bg; tb.ForegroundColor = fg;
            tb.InactiveBackgroundColor = bg; tb.InactiveForegroundColor = fg;
            tb.ButtonBackgroundColor = btnBg; tb.ButtonForegroundColor = fg;
            tb.ButtonHoverBackgroundColor = hoverBg; tb.ButtonHoverForegroundColor = fg;
            tb.ButtonPressedBackgroundColor = pressedBg; tb.ButtonPressedForegroundColor = fg;
            tb.ButtonInactiveBackgroundColor = btnBg; tb.ButtonInactiveForegroundColor = fg;
        }
        catch (Exception ex) { StartupLog.Write($"TitleBar tint failed: {ex.Message}"); }
        // Apple-Music-on-Windows look is dark in the screenshot; Lite mode has no Mica blur cost either way.
        ContentFrameworkThemeDark();
        if (App.State.Settings.UseMica && !App.State.Settings.LiteMode)
        { try { SystemBackdrop = new MicaBackdrop(); } catch { } }

        VolSlider.PointerPressed += (s, e) => { VolPercentLabel.Text = $"{(int)Math.Round(VolSlider.Value * 100)}%"; VolPercentBubble.Visibility = Visibility.Visible; StartupLog.Write("VolSlider PointerPressed bubble shown"); };
        VolSlider.PointerReleased += (s, e) => VolPercentBubble.Visibility = Visibility.Collapsed;
        VolSlider.PointerCaptureLost += (s, e) => VolPercentBubble.Visibility = Visibility.Collapsed;
        VolSlider.PointerEntered += (s, e) => { VolPercentLabel.Text = $"{(int)Math.Round(VolSlider.Value * 100)}%"; VolPercentBubble.Visibility = Visibility.Visible; };
        VolSlider.PointerExited += (s, e) => VolPercentBubble.Visibility = Visibility.Collapsed;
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
            ApplyAccountLabel();
            // Page templates (Button content etc.) only exist after Loaded.
            if (e.Content is FrameworkElement fe)
                fe.Loaded += (_, _) => { try { L10n.ApplyTree(fe); } catch { } };
        };
        Activated += (_, _) => ApplyLanguage();
        ApplyLanguage();
        ApplyIcon();
        ApplyAccountLabel();
        SetActive("home");
        // Templates (Button content) exist only after first layout pass.
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () => ApplyLanguage());
        App.Playback.SetVolume(VolSlider.Value);
        _shellReady = true;
    }

    private void ContentFrameworkThemeDark()
    {
        try { if (Content is FrameworkElement fe) fe.RequestedTheme = ElementTheme.Dark; } catch { }
    }

    /// Live performance switch: Lite Mode off + Mica on actually applies the
    /// backdrop immediately (and Lite on removes it); animations follow suit
    /// for our own list surfaces via the same flag.
    public void ApplyAccountLabel()
    {
        try
        {
            bool signedIn = SessionStore.HasSession;
            var s = App.State.Settings;
            AccountLabel.Text = !signedIn ? "Guest"
                : !string.IsNullOrWhiteSpace(s.GoogleAccountName) ? s.GoogleAccountName
                : "YouTube Music";
            Uri? auri = null;
            bool hasAvatar = signedIn && !string.IsNullOrWhiteSpace(s.GoogleAvatarUrl)
                && Uri.TryCreate(s.GoogleAvatarUrl, UriKind.Absolute, out auri);
            if (hasAvatar && auri is not null)
            {
                AvatarImg.Source = new Microsoft.UI.Xaml.Media.Imaging.BitmapImage(auri) { DecodePixelWidth = 64 };
                AvatarImg.Visibility = Visibility.Visible;
                AvatarPersonIcon.Visibility = Visibility.Collapsed;
            }
            else
            {
                AvatarImg.Source = null;
                AvatarImg.Visibility = Visibility.Collapsed;
                AvatarPersonIcon.Visibility = Visibility.Visible;
            }
        }
        catch (Exception ex) { StartupLog.Write($"ApplyAccount failed: {ex.Message}"); }
    }

    public void ApplyPerformance()
    {
        try
        {
            var s = App.State.Settings;
            if (s.LiteMode) SystemBackdrop = null;
            else if (s.UseMica) { try { SystemBackdrop = new MicaBackdrop(); } catch { } }
            else SystemBackdrop = null;
            StartupLog.Write($"ApplyPerformance lite={s.LiteMode} mica={s.UseMica} anim={s.Animations}");
        }
        catch (Exception ex) { StartupLog.Write($"ApplyPerformance failed: {ex.Message}"); }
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
            "lastfm" => typeof(LastFmLoginPage),
            "discord" => typeof(DiscordLoginPage),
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

    private bool _isFullscreen;
    public bool IsFullscreen => _isFullscreen;

    public void ToggleFullscreen()
    {
        try
        {
            _isFullscreen = !_isFullscreen;
            if (AppWindow.Presenter is Microsoft.UI.Windowing.OverlappedPresenter presenter)
            {
                if (_isFullscreen)
                {
                    // Apple-Music-style fullscreen: no sidebar, no top bar, no chrome.
                    Sidebar.Visibility = Visibility.Collapsed;
                    SidebarColumn.Width = new GridLength(0);
                    TopBar.Visibility = Visibility.Collapsed;
                    TopBarRow.Height = new GridLength(0);
                    presenter.SetBorderAndTitleBar(false, false);
                    var disp = Microsoft.UI.Windowing.DisplayArea.Primary;
                    if (disp is not null) AppWindow.MoveAndResize(disp.OuterBounds);
                }
                else
                {
                    presenter.SetBorderAndTitleBar(true, true);
                    Sidebar.Visibility = Visibility.Visible;
                    SidebarColumn.Width = new GridLength(232);
                    TopBar.Visibility = Visibility.Visible;
                    TopBarRow.Height = new GridLength(56);
                    presenter.Maximize();
                }
            }
            StartupLog.Write($"ToggleFullscreen fullscreen={_isFullscreen}");
        }
        catch (Exception ex) { StartupLog.Write($"ToggleFullscreen failed: {ex.Message}"); }
    }

    private void SidebarToggle_Click(object sender, RoutedEventArgs e)
    {
        bool hide = Sidebar.Visibility == Visibility.Visible;
        Sidebar.Visibility = hide ? Visibility.Collapsed : Visibility.Visible;
        SidebarColumn.Width = new GridLength(hide ? 0 : 232);
        StartupLog.Write($"Sidebar hidden={hide}");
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
            ["state"] = RustCore.Detach(App.State.QueueState), ["on"] = on, ["reseed"] = Environment.TickCount,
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

    private bool _shellReady;

    private void Vol_ValueChanged(object sender, RangeBaseValueChangedEventArgs e)
    {
        // Fires during XAML inflation (Value="0.8") before sibling fields are
        // connected — and must NOT create the MediaPlayer mid-inflation
        // (that poisoned startup before). Volume is applied once shell ready.
        if (!_shellReady) return;
        try { App.Playback.SetVolume(e.NewValue); } catch { }
        var pct = $"{(int)Math.Round(e.NewValue * 100)}%";
        try { ToolTipService.SetToolTip(VolSlider, pct); } catch { }
        try { if (VolPercentLabel is not null) VolPercentLabel.Text = pct; } catch { }
        try { if (VolPercentText is not null) VolPercentText.Text = pct; } catch { }
        StartupLog.Write($"TopVolume changed {pct}");
    }
    private void Queue_Click(object sender, RoutedEventArgs e)
    {
        GoPlayer();
        // Top-bar Queue button opens the player AND reveals Up Next.
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            if (ContentFrame.Content is PlayerPage pp) pp.ShowQueue();
        });
    }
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
