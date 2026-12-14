using BitChordWinUI.Services;
using Microsoft.UI.Xaml.Controls;
using System.Text.Json.Nodes;

namespace BitChordWinUI.Pages;

public sealed partial class ReplayPage : Page
{
    public ReplayPage()
    {
        InitializeComponent();
        Loaded += (_, _) => Load("week");
    }

    private void Range_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        if ((sender as Button)?.Tag is string r) Load(r);
    }

    private void Load(string range)
    {
        var now = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
        long from = range switch
        {
            "year" => now - 365L * 86400,
            "life" => 0,
            _ => now - 7L * 86400,
        };
        var r = RustCore.Call<JsonObject>("stats_query", new JsonObject
        {
            ["state"] = RustCore.Detach(App.State.StatsState), ["from"] = from, ["to"] = now,
        });
        if (r is null) { StatusText.Text = "Rust core unavailable — Replay needs it."; return; }
        MinutesText.Text = $"{r["minutes"]?.GetValue<double>() ?? 0:F0} min";
        TracksList.ItemsSource = (r["top_tracks"]?.AsArray() ?? new JsonArray()).Select(a => $"{a[0]!.GetValue<string>()} — {a[1]!.GetValue<string>()}  (×{a[2]!.GetValue<int>()})").ToList();
        ArtistsList.ItemsSource = (r["top_artists"]?.AsArray() ?? new JsonArray()).Select(a => $"{a[0]!.GetValue<string>()}  (×{a[1]!.GetValue<int>()})").ToList();
        AlbumsList.ItemsSource = (r["top_albums"]?.AsArray() ?? new JsonArray()).Select(a => $"{a[0]!.GetValue<string>()} — {a[1]!.GetValue<string>()}  (×{a[2]!.GetValue<int>()})").ToList();
        var daily = (r["daily"]?.AsArray() ?? new JsonArray())
            .Select(a => $"{DateTimeOffset.FromUnixTimeSeconds(a[0]!.GetValue<long>()).ToString("MMM d")}: {a[1]!.GetValue<double>():F0}m").ToList();
        DailyText.Text = daily.Count == 0 ? "No counted plays yet (a play counts at 50% or 4 minutes). Listen locally — it also works offline." : string.Join("   ·   ", daily);
        StatusText.Text = range == "life" ? "Lifetime. (Top albums no longer crashes on Yearly/Lifetime — 1.10 fix.)" : "";
    }
}
