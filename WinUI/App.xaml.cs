using BitChordWinUI.Services;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace BitChordWinUI;

public partial class App : Application
{
    public static MainWindow? MainWin;
    private static PlaybackService? _playback;
    // Lazy: creating MediaPlayer inside App's static initializer (before the
    // Application/XAML framework is ready) poisons type initialization.
    public static PlaybackService Playback => _playback ??= new PlaybackService();
    private static DiscordRpcService? _discord;
    public static DiscordRpcService Discord => _discord ??= new DiscordRpcService();
    private static PartyClientService? _party;
    public static PartyClientService Party => _party ??= new PartyClientService();
    public static AppState State { get; } = new();

    public App()
    {
        StartupLog.Write("App.ctor begin");
        InitializeComponent();
        StartupLog.Write("App.InitializeComponent done");
        // Old-PC safety: never die in the loader because Rust core is missing.
        try { State.Load(); StartupLog.Write($"State.Load done coreErr={State.LastCoreError}"); RustCore.Probe(); StartupLog.Write($"RustCore.Probe available={RustCore.Available} err={RustCore.ProbeError}"); SessionStore.TryLoad(); StartupLog.Write("SessionStore.TryLoad done"); L10n.SetLanguage(State.Settings.Language); StartupLog.Write($"Language={L10n.Current}");
            if (State.IsFirstRun)
            {
                _ = Task.Run(async () =>
                {
                    var weak = await CpuScanService.ApplyFirstRunDefaultAsync();
                    StartupLog.Write($"First-run CPU scan: weak={weak} LiteMode={State.Settings.LiteMode}");
                    State.Save();
                    MainWin?.DispatcherQueue.TryEnqueue(() => MainWin.ApplyPerformance());
                });
            }
        }
        catch (Exception ex) { StartupLog.Write($"App ctor caught {ex.GetType().Name}: {ex.Message}"); try { State.LastCoreError = ex.Message; } catch { /* */ } }
        UnhandledException += (_, e) =>
        {
            e.Handled = true; // keep the player alive; surface in status bar instead of crashing
            StartupLog.Write($"UnhandledException {e.Exception.GetType().Name}: {e.Exception.Message}");
            try { State.StatusMessage = e.Exception.Message; } catch { /* */ }
        };
    }

    // BcTrackRow template is defined in App.xaml, so its row-button handlers
    // must live here (they work via the Tag carrying the Track).
    private void RowLike_Click(object sender, RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) RowActions.ToggleLike(t); }
    private async void RowDownload_Click(object sender, RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) await RowActions.DownloadAsync(t); }
    private void RowAdd_Click(object sender, RoutedEventArgs e)
    { if (RowActions.TrackFrom(sender) is { } t) RowActions.AddNext(t); }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        StartupLog.Write("OnLaunched begin");
        MainWin ??= new MainWindow();
        StartupLog.Write("MainWindow created");
        MainWin.Activate();
        MainWin.BringToFront();
    }
}
