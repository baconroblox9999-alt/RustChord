using BitChordWinUI.Services;
using Microsoft.UI.Xaml.Controls;

namespace BitChordWinUI.Pages;

public sealed partial class DownloadsPage : Page
{
    private readonly DownloadService _dl = new();

    public DownloadsPage()
    {
        InitializeComponent();
        Loaded += (_, _) =>
        {
            DlList.ItemsSource = App.State.Downloads;
            StatusText.Text = App.State.Downloads.Count == 0
                ? "No downloads yet. Queue survives restarts; corrupt partials restart cleanly (Rust-verified)."
                : $"{App.State.Downloads.Count} items — queued downloads resume automatically.";
            _ = _dl.RunAsync();
        };
    }

    private async void Resume_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        StatusText.Text = "Resuming…";
        await _dl.RunAsync();
        DlList.ItemsSource = App.State.Downloads;
        StatusText.Text = "Done / in progress — see state column.";
    }

    private void OpenFolder_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        var dir = Path.Combine(App.State.DataDir, "Downloads");
        Directory.CreateDirectory(dir);
        try { System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(dir) { UseShellExecute = true }); }
        catch (Exception ex) { StatusText.Text = ex.Message; }
    }
}
