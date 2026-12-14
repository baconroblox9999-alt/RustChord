using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace BitChordWinUI.Services;

/// Shared right-side row buttons (♥ / download / +) used by every track list.
/// Tags carry the Track; pages wire the three Click handlers to these one-liners.
public static class RowActions
{
    /// Set when a row button (heart/download/+) was just used, so the
    /// resulting selection change does not also start playback.
    public static DateTime LastButtonAt { get; private set; } = DateTime.MinValue;
    public static bool SuppressSelectionPlay => DateTime.UtcNow - LastButtonAt < TimeSpan.FromMilliseconds(600);
    private static void MarkButton() => LastButtonAt = DateTime.UtcNow;
    private static readonly InnertubeService Yt = new();
    private static readonly DownloadService Dl = new();

    public static Track? TrackFrom(object sender) => (sender as Button)?.Tag as Track;

    public static void ToggleLike(Track t)
    {
        MarkButton();
        var existing = App.State.Liked.FirstOrDefault(x => x.Id == t.Id);
        if (existing is not null) App.State.Liked.Remove(existing);
        else App.State.Liked.Add(t);
        App.State.Save();
        App.MainWin?.ShowStatus(existing is not null ? $"Unliked {t.Title}" : $"Liked ♥ {t.Title}");
    }

    public static void AddNext(Track t)
    {
        MarkButton();
        var arr = JsonSerializer.SerializeToNode(new[] { t });
        var r = RustCore.Call<JsonObject>("queue_play_next", new JsonObject
        {
            ["state"] = RustCore.Detach(App.State.QueueState), ["tracks_json"] = arr!.ToJsonString(),
        });
        if (r?["state"] is JsonObject st) App.State.QueueState = RustCore.Detach(st)!;
        App.State.QueueTracks.Add(t);
        App.State.Save();
        App.MainWin?.ShowStatus($"Playing next: {t.Title}");
    }

    public static async Task DownloadAsync(Track t)
    {
        MarkButton();
        App.MainWin?.ShowStatus("Resolving download source…");
        if (t.Source == "Local") { App.MainWin?.ShowStatus("Local file — already on this PC."); return; }
        var (url, err, _) = await Yt.ResolveStreamAsync(t.Id);
        if (url is null) { App.MainWin?.ShowStatus(err ?? "Cannot resolve download."); return; }
        var dir = Path.Combine(App.State.DataDir, "Downloads");
        await Dl.EnqueueAsync(t, url, dir);
        App.MainWin?.ShowStatus("Queued in Downloads (survives restart).");
    }
}
