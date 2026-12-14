using System.Collections.ObjectModel;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace BitChordWinUI.Services;

/// Persisted state. Default data dir is next to the exe (portable on D:),
/// overridable with BITChord_DATA. Nothing writes to %LOCALAPPDATA% by default.
public sealed class AppState
{
    public string DataDir { get; } = ResolveDataDir();
    public BcSettings Settings { get; set; } = new();
    public ObservableCollection<Track> QueueTracks { get; } = new();
    public ObservableCollection<Track> Liked { get; } = new();
    public ObservableCollection<Playlist> Playlists { get; } = new();
    public ObservableCollection<DlItem> Downloads { get; } = new();
    public Queue<PlayEventRow> RecentPlays { get; } = new();
    public JsonObject QueueState { get; set; } = new();
    public JsonObject StatsState { get; set; } = new() { ["events"] = new JsonArray() };
    public JsonObject CacheState { get; set; } = new() { ["budget_bytes"] = 512UL * 1024 * 1024, ["entries"] = new JsonArray(), ["total"] = 0 };
    public JsonObject DownloadState { get; set; } = new() { ["items"] = new JsonArray() };
    public bool IsFirstRun;
    public Track? CurrentTrack;
    public string? PendingSearchQuery;
    public string LibrarySection = "library"; // library | liked | playlist | local | downloads | cached
    public string? SelectedPlaylistId;
    public string? StatusMessage;
    public string? LastCoreError;
    public Dictionary<string, string> Credentials { get; } = new(); // kept in memory only; DPAPI at rest is the C# shell's job (WindowsHello/DPAPI), never in backups/logs

    private static string ResolveDataDir()
    {
        var env = Environment.GetEnvironmentVariable("RUSTCHORD_DATA") ?? Environment.GetEnvironmentVariable("BITChord_DATA");
        if (!string.IsNullOrWhiteSpace(env)) return env;
        try
        {
            var legacy = Path.Combine(AppContext.BaseDirectory, "BitChordData");
            return Directory.Exists(legacy) ? legacy : Path.Combine(AppContext.BaseDirectory, "RustChordData");
        }
        catch { return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "BitChord"); }
    }

    private string File(string name) => Path.Combine(DataDir, name);

    public void Load()
    {
        Directory.CreateDirectory(DataDir);
        IsFirstRun = !System.IO.File.Exists(File("settings.json"));
        // Settings: Rust defaults first (single source of truth in RustCore)
        Settings = RustCore.DefaultSettings();
        try
        {
            if (System.IO.File.Exists(File("settings.json")))
                Settings = JsonSerializer.Deserialize<BcSettings>(System.IO.File.ReadAllText(File("settings.json")), RustCore.JsonOpts) ?? Settings;
            if (System.IO.File.Exists(File("library.json")))
            {
                var lib = JsonNode.Parse(System.IO.File.ReadAllText(File("library.json")));
                foreach (var n in lib?["liked"]?.AsArray() ?? new JsonArray())
                    if (n.Deserialize<Track>(RustCore.JsonOpts) is { } t) Liked.Add(t);
                foreach (var n in lib?["playlists"]?.AsArray() ?? new JsonArray())
                    if (n.Deserialize<Playlist>(RustCore.JsonOpts) is { } p) Playlists.Add(p);
            }
            if (System.IO.File.Exists(File("state.json")))
            {
                var st = JsonNode.Parse(System.IO.File.ReadAllText(File("state.json")))?.AsObject();
                if (st is not null)
                {
                    if (st["queue"] is JsonObject q) QueueState = q;
                    if (st["stats"] is JsonObject s) StatsState = s;
                    if (st["cache"] is JsonObject c) CacheState = c;
                    if (st["downloads"] is JsonObject d) DownloadState = d;
                }
            }
            SyncDownloadsFromState();
        }
        catch (Exception ex) { LastCoreError = ex.Message; }
    }

    public void Save()
    {
        try
        {
            Directory.CreateDirectory(DataDir);
            System.IO.File.WriteAllText(File("settings.json"), JsonSerializer.Serialize(Settings, RustCore.JsonOpts));
            var lib = new JsonObject
            {
                ["liked"] = JsonSerializer.SerializeToNode(Liked.ToList()),
                ["playlists"] = JsonSerializer.SerializeToNode(Playlists.ToList()),
            };
            System.IO.File.WriteAllText(File("library.json"), lib.ToJsonString());
            var st = new JsonObject
            {
                ["queue"] = QueueState.DeepClone(),
                ["stats"] = StatsState.DeepClone(),
                ["cache"] = CacheState.DeepClone(),
                ["downloads"] = DownloadState.DeepClone(),
            };
            System.IO.File.WriteAllText(File("state.json"), st.ToJsonString());
        }
        catch { /* read-only folder: keep playing, just don't persist */ }
    }

    public void SyncDownloadsFromState()
    {
        Downloads.Clear();
        foreach (var n in DownloadState["items"]?.AsArray() ?? new JsonArray())
            if (n.Deserialize<DlItem>(RustCore.JsonOpts) is { } d) Downloads.Add(d);
    }

    public string RedactForLog(string text)
    {
        if (!Settings.CopyLogRedactsSecrets || Credentials.Count == 0) return text;
        var outText = text;
        foreach (var v in Credentials.Values.Where(x => x.Length > 4)) outText = outText.Replace(v, "***");
        return outText;
    }
}
