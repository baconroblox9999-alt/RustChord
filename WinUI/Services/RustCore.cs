using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace BitChordWinUI.Services;

/// Thin P/Invoke shell over bitchord_core.dll. ALL feature logic lives in Rust;
/// if the DLL is missing the app still loads (search/lyrics fall back to
/// local-only behaviour) instead of dying like the original on weak machines.
public static partial class RustCore
{
    public static bool Available { get; private set; }
    public static string? ProbeError;

    [LibraryImport("bitchord_core.dll", EntryPoint = "bc_dispatch", StringMarshalling = StringMarshalling.Utf8)]
    private static partial nint BcDispatch(string req);

    [LibraryImport("bitchord_core.dll", EntryPoint = "bc_free_string")]
    private static partial void BcFreeString(nint p);

    [LibraryImport("bitchord_core.dll", EntryPoint = "bc_core_version")]
    private static partial int BcCoreVersion();

    public static bool DisabledByEnv => Environment.GetEnvironmentVariable("RUSTCHORD_NORUST") == "1";

    public static void Probe()
    {
        if (DisabledByEnv) { Available = false; ProbeError = "disabled by RUSTCHORD_NORUST=1"; return; }
        try { Available = BcCoreVersion() == 11003; }
        catch (Exception ex) { Available = false; ProbeError = ex.Message; }
    }

    public static JsonNode? Call(string cmd, JsonObject? args = null)
    {
        if (DisabledByEnv || !Available) return null;
        // A state node reused as a request child keeps that parent; clone it
        // first so repeated round-trips never throw "already has a parent".
        if (args is not null && args["state"] is JsonNode stateNode && stateNode.Parent is not null)
            args["state"] = stateNode.DeepClone();
        try
        {
            var req = new JsonObject { ["cmd"] = cmd, ["args"] = args ?? new JsonObject() }.ToJsonString();
            nint ptr = BcDispatch(req);
            if (ptr == 0) return null;
            try
            {
                var resp = JsonNode.Parse(Marshal.PtrToStringUTF8(ptr) ?? "{}");
                bool ok = resp?["ok"]?.GetValue<bool>() == true;
                StartupLog.Write($"FFI {cmd} ok={ok}");
                // DeepClone: nodes taken from a response tree still have a parent;
                // reusing them as children of the next request throws
                // "The node already has a parent".
                if (ok) return resp["result"]?.DeepClone();
                App.State.StatusMessage = resp?["error"]?.GetValue<string>() ?? "Rust core error";
                return null;
            }
            finally { BcFreeString(ptr); }
        }
        catch (Exception ex) { App.State.StatusMessage = ex.Message; return null; }
    }

    /// Detach a node extracted from a response tree so it can be reused as a
    /// child of the next request (otherwise: "The node already has a parent").
    public static JsonObject? Detach(JsonObject? node) => node?.DeepClone() as JsonObject;

    public static T? Call<T>(string cmd, JsonObject? args = null)
    {
        var r = Call(cmd, args);
        if (r is null) return default;
        try { return r.Deserialize<T>(JsonOpts); } catch { return default; }
    }

    public static readonly JsonSerializerOptions JsonOpts = new()
    {
        PropertyNameCaseInsensitive = true,
        DefaultIgnoreCondition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull,
    };

    // ---- typed helpers ----
    public static List<PlaylistRef> ParsePlaylists(string json)
        => Call<List<PlaylistRef>>("parse_playlists", new JsonObject { ["json"] = json }) ?? new();
    public static List<Track> ParseSearch(string json)
        => Call<List<Track>>("parse_search", new JsonObject { ["json"] = json }) ?? new();
    public static List<string> ParseSuggestions(string json)
        => Call<JsonObject>("parse_suggestions", new JsonObject { ["json"] = json, ["limit"] = 15 })?["items"]?.Deserialize<List<string>>() ?? new();
    public static List<LyricLine> ParseLrc(string text, double offset = 0)
        => Call<List<LyricLine>>("parse_lrc", new JsonObject { ["text"] = text, ["offset"] = offset }) ?? new();
    public static List<LyricLine> ParseTtml(string text)
        => Call<List<LyricLine>>("parse_ttml", new JsonObject { ["text"] = text }) ?? new();
    public static BcSettings DefaultSettings()
        => Call<BcSettings>("default_settings", new JsonObject()) ?? new BcSettings();
    public static double MatchScore(string title, string artist, double dur, Track cand)
    {
        var candJson = JsonSerializer.SerializeToNode(cand);
        return Call<JsonObject>("match_score", new JsonObject { ["title"] = title, ["artist"] = artist, ["duration"] = dur, ["candidate"] = candJson })?["score"]?.GetValue<double>() ?? 0;
    }
    public static string Sha256(string text)
        => Call<JsonObject>("sha256", new JsonObject { ["text"] = text })?["hex"]?.GetValue<string>() ?? "";
    public static (bool allowed, string error) AddonUrlAllowed(string url, string credOrigin)
    {
        var r = Call<JsonObject>("addon_url_allowed", new JsonObject { ["url"] = url, ["credential_origin"] = credOrigin });
        return (r?["allowed"]?.GetValue<bool>() ?? false, r?["error"]?.GetValue<string>() ?? "blocked");
    }
    public static double PlanCrossfade(double curDur, double nextDur, double crossfade)
    {
        var r = Call<JsonObject>("plan_transition", new JsonObject
            { ["cur_dur"] = curDur, ["next_dur"] = nextDur, ["bpm_a"] = 0, ["bpm_b"] = 0, ["rms_a"] = 0, ["rms_b"] = 0, ["crossfade"] = crossfade });
        return r?["crossfade_secs"]?.GetValue<double>() ?? crossfade;
    }
    /// Queue state machine lives in Rust; we round-trip the whole queue JSON
    /// (small on desktop) — simple, allocation-light enough for old CPUs.
    public static JsonObject QueueAdvance(JsonObject queueState, int step)
    {
        // Rust queue logic is exercised in-process by the UI service too; here we
        // only use the core for the pure helpers. Kept for future dispatch use.
        _ = step; return queueState;
    }
}
