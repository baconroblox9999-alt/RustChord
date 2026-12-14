using System.Net.Http.Headers;
using System.Text.Json.Nodes;
using Windows.Storage;

namespace BitChordWinUI.Services;

public static class LocalMusicService
{
    private static readonly string[] Exts = { ".mp3", ".flac", ".m4a", ".ogg", ".opus", ".wav", ".alac", ".ape", ".aac" };

    public static async Task<List<Track>> ScanAsync(string root, bool filterNonMusic)
    {
        var tracks = new List<Track>();
        if (string.IsNullOrWhiteSpace(root) || !Directory.Exists(root)) return tracks;
        foreach (var file in Directory.EnumerateFiles(root, "*.*", SearchOption.AllDirectories))
        {
            if (!Exts.Contains(Path.GetExtension(file).ToLowerInvariant())) continue;
            var name = Path.GetFileNameWithoutExtension(file);
            if (filterNonMusic && (name.Contains("voice", StringComparison.OrdinalIgnoreCase)
                || name.Contains("record", StringComparison.OrdinalIgnoreCase)
                || name.Contains("ducati", StringComparison.OrdinalIgnoreCase))) continue;
            var t = new Track { Id = file, Title = name, Artist = "Local", Source = "Local", StreamUrl = file };
            try
            {
                var storage = await StorageFile.GetFileFromPathAsync(file);
                var props = await storage.Properties.GetMusicPropertiesAsync();
                if (!string.IsNullOrWhiteSpace(props.Title)) t.Title = props.Title;
                if (!string.IsNullOrWhiteSpace(props.Artist)) t.Artist = props.Artist;
                if (!string.IsNullOrWhiteSpace(props.Album)) t.Album = props.Album;
                t.DurationSecs = props.Duration.TotalSeconds;
                if (filterNonMusic && t.DurationSecs > 0 && t.DurationSecs < 20) continue; // short clips/ringtones
            }
            catch { /* keep filename-based track */ }
            tracks.Add(t);
            if (tracks.Count >= 5000) break; // old-PC guard: never explode the UI thread on huge libraries
        }
        tracks.Sort((a, b) => string.Compare(a.Title, b.Title, StringComparison.OrdinalIgnoreCase));
        return tracks;
    }
}

/// Resumable downloads. Transfer happens here (HttpClient), ALL policy
/// (dedupe, survive restart, corrupt-partial restart, storage-full) is Rust.
public sealed class DownloadService
{
    private static readonly HttpClient Http = new();
    private bool _running;

    public async Task EnqueueAsync(Track track, string url, string destDir)
    {
        Directory.CreateDirectory(destDir);
        var dest = Path.Combine(destDir, Sanitize($"{track.Artist} - {track.Title}") + GuessExt(url));
        var item = new DlItem { Id = track.Id, Title = track.Title, Url = url, DestPath = dest, State = "Queued" };
        var r = RustCore.Call<JsonObject>("dl_enqueue", new JsonObject
        {
            ["state"] = RustCore.Detach(App.State.DownloadState),
            ["item"] = System.Text.Json.JsonSerializer.SerializeToNode(item),
        });
        if (r?["state"] is JsonObject st) App.State.DownloadState = RustCore.Detach(st)!;
        App.State.SyncDownloadsFromState();
        App.State.Save();
        _ = RunAsync();
    }

    private static string Sanitize(string s) => string.Join("_", s.Split(Path.GetInvalidFileNameChars())).Trim();
    private static string GuessExt(string url)
    {
        var u = url.Split('?')[0].ToLowerInvariant();
        foreach (var e in new[] { ".flac", ".mp3", ".m4a", ".opus", ".ogg" }) if (u.EndsWith(e)) return e;
        return ".m4a";
    }

    public async Task RunAsync()
    {
        if (_running) return; _running = true;
        try
        {
            while (true)
            {
                App.State.SyncDownloadsFromState();
                var next = App.State.Downloads.FirstOrDefault(d => d.State == "Queued");
                if (next is null) break;
                await DownloadOneAsync(next);
            }
        }
        finally { _running = false; App.State.Save(); }
    }

    private async Task DownloadOneAsync(DlItem item)
    {
        try
        {
            var dir = Path.GetDirectoryName(item.DestPath)!;
            Directory.CreateDirectory(dir);
            long existing = File.Exists(item.DestPath) ? new FileInfo(item.DestPath).Length : 0;
            using var req = new HttpRequestMessage(HttpMethod.Get, item.Url);
            if (existing > 0) req.Headers.Range = new RangeHeaderValue(existing, null);
            using var resp = await Http.SendAsync(req, HttpCompletionOption.ResponseHeadersRead);
            if (resp.StatusCode == System.Net.HttpStatusCode.RequestedRangeNotSatisfiable) existing = 0;
            resp.EnsureSuccessStatusCode();
            var total = existing + (resp.Content.Headers.ContentLength ?? 0);
            var mode = existing > 0 && resp.StatusCode == System.Net.HttpStatusCode.PartialContent ? FileMode.Append : FileMode.Create;
            await using (var fs = new FileStream(item.DestPath, mode, FileAccess.Write, FileShare.Read))
            {
                var stream = await resp.Content.ReadAsStreamAsync();
                var buf = new byte[64 * 1024]; int read; long done = mode == FileMode.Append ? existing : 0;
                while ((read = await stream.ReadAsync(buf)) > 0)
                {
                    await fs.WriteAsync(buf.AsMemory(0, read));
                    done += read;
                    UpdateItem(item, done, (ulong)total);
                }
            }
            var actual = (ulong)new FileInfo(item.DestPath).Length;
            var r = RustCore.Call<JsonObject>("dl_verify", new JsonObject
            {
                ["state"] = RustCore.Detach(App.State.DownloadState), ["id"] = item.Id,
                ["actual"] = actual, ["expected"] = total,
            });
            if (r?["state"] is JsonObject st) App.State.DownloadState = RustCore.Detach(st)!;
            App.State.SyncDownloadsFromState(); App.State.Save();
            // played-only cache bookkeeping (1.8): insert after successful download
            var cr = RustCore.Call<JsonObject>("cache_insert", new JsonObject
            {
                ["state"] = RustCore.Detach(App.State.CacheState), ["id"] = item.Id, ["size"] = actual,
            });
            if (cr?["state"] is JsonObject cst) App.State.CacheState = RustCore.Detach(cst)!;
        }
        catch (HttpRequestException ex) when (IsStorageFull(ex))
        {
            var r = RustCore.Call<JsonObject>("dl_verify", new JsonObject
            {
                ["state"] = RustCore.Detach(App.State.DownloadState), ["id"] = item.Id, ["actual"] = 0, ["expected"] = ulong.MaxValue,
            });
            _ = r;
            App.State.StatusMessage = "Storage full — download paused. Free space and press Resume.";
            item.State = "StorageFull"; item.Error = ex.Message;
        }
        catch (Exception ex)
        {
            item.State = "Failed"; item.Error = ex.Message;
            App.State.StatusMessage = $"Download failed: {ex.Message}";
        }
        App.State.Save();
    }

    private static bool IsStorageFull(Exception ex) => ex.Message.Contains("space", StringComparison.OrdinalIgnoreCase) || ex.Message.Contains("ENOSPC", StringComparison.OrdinalIgnoreCase);

    private void UpdateItem(DlItem item, long done, ulong total)
    {
        item.State = "Downloading"; item.BytesDone = (ulong)done; item.BytesTotal = total;
        // keep persisted Rust state in sync without hammering disk every chunk
        if (done % (1024 * 1024) < 65536) App.State.Save();
    }

    public void ResumeAll() { _ = RunAsync(); }
}
