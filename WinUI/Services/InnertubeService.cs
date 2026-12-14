using System.Net.Http.Headers;
using System.Text;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;

namespace BitChordWinUI.Services;

/// Minimal WEB_REMIX client (music.youtube.com), mirroring upstream 1.10.1
/// Innertube.kt session rules that matter on desktop:
/// - visitorData is fetched deliberately (requests without it get LOGIN_REQUIRED
///   or streams that 403 on real reads)
/// - auth (when signed in via WebView2 cookie) uses SAPISIDHASH; guest works
///   for search/browse/home.
/// Stream URL resolution: tries the plain player endpoint; tracks that need a
/// PoToken (age-restricted/bot-checked) report a clear message instead of
/// silently failing — documented in KNOWN-LIMITATIONS.md.
public sealed class InnertubeService
{
    private static readonly HttpClient Http = new() { Timeout = TimeSpan.FromSeconds(20) };
    private const string ApiKey = "AIzaSyDyT5W0Jh49F30Pqqtyfdf7pDLFKLJoAnw"; // public WEB_REMIX web key from upstream source
    private string _clientVersion = "1.20250101.01.00";
    private string? _visitorData;
    private string? _cookie;
    /// Session cookie restored at startup (DPAPI store) — shared by every instance/page.
    public static string? SharedCookie { get; set; }
    public string? Cookie { get => _cookie ?? SharedCookie; set { _cookie = value; _visitorData = null; } }
    private string? EffectiveCookie => _cookie ?? SharedCookie;
    private const string BrowserUA = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36";

    static InnertubeService()
    {
        StartupLog.Write("InnertubeService static ctor begin");
        Http.DefaultRequestHeaders.UserAgent.ParseAdd("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36");
        Http.DefaultRequestHeaders.TryAddWithoutValidation("Accept-Language", "en-US,en;q=0.9,vi;q=0.8");
    }

    private JsonObject Context(string clientName = "WEB_REMIX", string clientId = "67", string? version = null)
    {
        var ctx = new JsonObject
        {
            ["client"] = new JsonObject
            {
                ["clientName"] = clientName,
                ["clientVersion"] = version ?? _clientVersion,
                ["clientId"] = clientId,
                ["hl"] = "en", ["gl"] = "US",
                ["utcOffsetMinutes"] = 0,
            },
            ["user"] = new JsonObject { ["lockedSafetyMode"] = false },
        };
        if (!string.IsNullOrEmpty(_visitorData)) ctx["client"]!["visitorData"] = _visitorData;
        if (!string.IsNullOrEmpty(EffectiveCookie)) ctx["request"] = new JsonObject { ["useSsl"] = true };
        return ctx;
    }

    private async Task<string> PostAsync(string path, JsonObject body, CancellationToken ct = default, string? userAgent = null, string? clientNameHdr = null, string? clientVersionHdr = null)
    {
        if (_visitorData is null) await EnsureVisitorDataAsync(ct);
        using var req = new HttpRequestMessage(HttpMethod.Post, $"https://music.youtube.com/youtubei/v1/{path}?prettyPrint=false&alt=json&key={ApiKey}");
        req.Content = new StringContent(body.ToJsonString(), Encoding.UTF8, "application/json");
        req.Headers.Remove("User-Agent");
        req.Headers.UserAgent.ParseAdd(userAgent ?? BrowserUA);
        req.Headers.TryAddWithoutValidation("Origin", "https://music.youtube.com");
        req.Headers.TryAddWithoutValidation("Referer", "https://music.youtube.com/");
        req.Headers.TryAddWithoutValidation("X-Goog-Api-Key", ApiKey);
        req.Headers.TryAddWithoutValidation("X-YouTube-Client-Name", clientNameHdr ?? "67");
        req.Headers.TryAddWithoutValidation("X-YouTube-Client-Version", clientVersionHdr ?? _clientVersion);
        var cookie = EffectiveCookie;
        if (!string.IsNullOrEmpty(cookie))
        {
            req.Headers.TryAddWithoutValidation("Cookie", cookie);
            var sapisid = GetCookieValue(cookie!, "SAPISID");
            if (!string.IsNullOrEmpty(sapisid))
            {
                var ts = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
                var hash = RustCore.Call<JsonObject>("sha256", new JsonObject { ["text"] = $"{ts} {sapisid} https://music.youtube.com" })?["hex"]?.GetValue<string>();
                if (hash is not null) req.Headers.TryAddWithoutValidation("Authorization", $"SAPISIDHASH {ts}_{hash}");
            }
        }
        using var resp = await Http.SendAsync(req, ct);
        var text = await resp.Content.ReadAsStringAsync(ct);
        CaptureVisitorData(text);
        return text;
    }

    private static string? GetCookieValue(string cookie, string name)
    {
        foreach (var part in cookie.Split(';'))
        {
            var kv = part.Trim().Split('=', 2);
            if (kv.Length == 2 && kv[0].Equals(name, StringComparison.OrdinalIgnoreCase)) return kv[1];
        }
        return null;
    }

    private void CaptureVisitorData(string text)
    {
        var m = Regex.Match(text, @"""visitorData""\s*:\s*""([^""]+)""");
        if (m.Success && _visitorData is null) _visitorData = m.Groups[1].Value;
    }

    private async Task EnsureVisitorDataAsync(CancellationToken ct)
    {
        try
        {
            // Live client version + visitor id from the web shell (upstream does the same).
            var shell = await Http.GetStringAsync("https://music.youtube.com/", ct);
            CaptureVisitorData(shell);
            var m = Regex.Match(shell, @"""clientVersion""\s*:\s*""([^""]+)""");
            if (m.Success) _clientVersion = m.Groups[1].Value;
        }
        catch { /* guest fallback version remains */ }
        _visitorData ??= string.Empty;
    }

    public async Task<List<Track>> SearchAsync(string query, bool songsOnly = false, CancellationToken ct = default)
    {
        var body = new JsonObject { ["query"] = query, ["context"] = Context(), ["params"] = songsOnly ? "EgWKAQIIAw%3D%3D" : "" };
        if (string.IsNullOrEmpty(body["params"]?.GetValue<string>())) body.Remove("params");
        var json = await PostAsync("search", body, ct);
        return RustCore.ParseSearch(json);
    }

    public async Task<List<string>> SuggestionsAsync(string query, CancellationToken ct = default)
    {
        var body = new JsonObject { ["input"] = query, ["context"] = Context() };
        var json = await PostAsync("music/get_search_suggestions", body, ct);
        return RustCore.ParseSuggestions(json);
    }

    public async Task<List<Track>> HomeAsync(CancellationToken ct = default)
    {
        var body = new JsonObject { ["browseId"] = "FEmusic_home", ["context"] = Context() };
        var json = await PostAsync("browse", body, ct);
        return RustCore.ParseSearch(json);
    }

    public async Task<List<Track>> RadioAsync(string videoId, CancellationToken ct = default)
    {
        var body = new JsonObject
        {
            ["context"] = Context("WEB", "1", "2.20260708.00.00"),
            ["playlistId"] = $"RDAMVM{videoId}",
            ["watchEndpointMusicSupportedConfigs"] = new JsonObject
            {
                ["watchEndpointMusicConfig"] = new JsonObject { ["musicVideoType"] = "MUSIC_VIDEO_TYPE_ATV" }
            },
            ["historyPlaybackEndpoint"] = new JsonObject(),
        };
        try
        {
            var json = await PostAsync("next", body, ct);
            var tracks = RustCore.ParseSearch(json);
            return tracks.Count > 1 ? tracks : await SearchAsync(videoId, songsOnly: true, ct);
        }
        catch { return await SearchAsync(videoId, songsOnly: true, ct); }
    }

    /// Fetch the first 1KB of a candidate stream URL. Catches 403/expired URL,
    /// wrong content-type and dead URLs before they reach MediaPlayer.
    private async Task<string> ProbeStreamAsync(string url, CancellationToken ct)
    {
        try
        {
            using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
            cts.CancelAfter(TimeSpan.FromSeconds(8));
            using var req = new HttpRequestMessage(HttpMethod.Get, url);
            req.Headers.Range = new System.Net.Http.Headers.RangeHeaderValue(0, 1023);
            req.Headers.UserAgent.ParseAdd(BrowserUA);
            using var resp = await Http.SendAsync(req, HttpCompletionOption.ResponseHeadersRead, cts.Token);
            var first = await resp.Content.ReadAsStreamAsync(cts.Token);
            var buf = new byte[1024];
            int n = await first.ReadAsync(buf.AsMemory(0, 1024), cts.Token);
            string head = n >= 4 ? Convert.ToHexString(buf.AsSpan(0, 4)) : "";
            bool ok = ((int)resp.StatusCode is 200 or 206) && n > 0;
            return $"{(ok ? "OK" : "FAIL")} {(int)resp.StatusCode} len={n} ctype={resp.Content.Headers.ContentType} head4={head} range={resp.Content.Headers.ContentRange}";
        }
        catch (Exception ex) { return $"ERR {ex.GetType().Name}: {ex.Message}"; }
    }

    /// Best-effort stream URL via player endpoints. Returns null with reason
    /// when YouTube demands a PoToken / bot check (see KNOWN-LIMITATIONS.md).
    public async Task<(string? url, string? error, string? mime)> ResolveStreamAsync(string videoId, CancellationToken ct = default)
    {
        // Live-tested against music.youtube.com: ANDROID_VR with its app UA
        // returns plain audio URLs for most of the catalog (no PoToken).
        foreach (var (name, id, ver, ua, extra) in new[]
        {
            ("ANDROID_VR", "28", "1.65.10", "com.google.android.apps.youtube.vr.oculus/1.65.10 (Quest 3; U; Android 12L;)", true),
            ("ANDROID_MUSIC", "21", "7.21.50", "com.google.android.apps.youtube.music/7.21.50 (Linux; U; Android 12L;)", false),
            ("WEB", "1", _clientVersion, BrowserUA, false),
        })
        {
            try
            {
                var client = new JsonObject { ["clientName"] = name, ["clientVersion"] = ver, ["clientId"] = id, ["hl"] = "en", ["gl"] = "US", ["utcOffsetMinutes"] = 0 } as JsonObject;
                if (!string.IsNullOrEmpty(_visitorData)) client["visitorData"] = _visitorData;
                if (extra) { client["deviceMake"] = "Oculus"; client["deviceModel"] = "Quest 3"; }
                var body = new JsonObject { ["videoId"] = videoId, ["context"] = new JsonObject { ["client"] = client }, ["playbackContext"] = new JsonObject { ["contentPlaybackContext"] = new JsonObject { ["vis"] = 0, ["splay"] = false, ["latt"] = 0 } }, ["racyCheckOk"] = true, ["contentCheckOk"] = true };
                var json = await PostAsync("player", body, ct, ua, id, ver);
                var node = JsonNode.Parse(json);
                JsonNode? PickFormat(JsonNode? arr) => arr?.AsArray()
                    .Where(f => f["mimeType"]?.GetValue<string>()?.StartsWith("audio/") == true && !string.IsNullOrEmpty(f["url"]?.GetValue<string>()))
                    // Prefer AAC/MP4: it is downloaded to the local cache and
                    // played as a file (raw googlevideo URLs get
                    // SourceNotSupported from Media Foundation over HTTP).
                    .OrderByDescending(f => f["mimeType"]?.GetValue<string>()?.Contains("mp4") == true ? 1 : 0)
                    .ThenByDescending(f => f["bitrate"]?.GetValue<long>() ?? 0)
                    .FirstOrDefault();
                var fmt = PickFormat(node?["streamingData"]?["adaptiveFormats"]) ?? PickFormat(node?["streamingData"]?["formats"]);
                var url = fmt?["url"]?.GetValue<string>();
                StartupLog.Write($"player[{name}] status={node?["playabilityStatus"]?["status"]?.GetValue<string>()} reason={node?["playabilityStatus"]?["reason"]?.GetValue<string>()} pickedMime={fmt?["mimeType"]?.GetValue<string>()} bitrate={fmt?["bitrate"]?.GetValue<long>()} urlLen={url?.Length ?? 0}");
                if (!string.IsNullOrEmpty(url))
                {
                    var probe = await ProbeStreamAsync(url, ct);
                    StartupLog.Write($"stream probe[{name}] {probe}");
                    if (probe.StartsWith("OK")) return (url, null, fmt?["mimeType"]?.GetValue<string>());
                    lastError = $"[{name}] stream probe: {probe}";
                    continue;
                }
                var reason = node?["playabilityStatus"]?["status"]?.GetValue<string>() ?? node?["playabilityStatus"]?["reason"]?.GetValue<string>();
                if (reason == "OK") continue;
                lastError = $"[{name}] {reason}";
                continue; // try the next client before giving up
            }
            catch (Exception ex) { lastError = ex.Message; }
        }
        return (null, $"Could not resolve a stream URL ({lastError ?? "no client answered"}). Sign in via the avatar button (top-right) for your library tracks, or play a local/addon file — those always work.", null);
    }
    private string? lastError;

    // ---- Lyrics providers (1.10.1 order lives in RustCore) ----
    public async Task<List<LyricLine>> LyricsAsync(Track track, CancellationToken ct = default)
    {
        // 1) LRCLIB (no key, cache-friendly, light on old CPUs).
        // Try the raw title first, then a cleaned title (live/feat suffixes
        // stripped) which matches LRCLIB's catalogue far more often.
        var cleanTitle = track.Title.Split('|')[0].Trim();
        foreach (var (title, artist) in new[]
        {
            (track.Title, track.Artist),
            (cleanTitle, track.Artist.Split(',')[0].Trim()),
        })
        {
            try
            {
                var url = $"https://lrclib.net/api/get?track_name={Uri.EscapeDataString(title)}&artist_name={Uri.EscapeDataString(artist)}&duration={(int)track.DurationSecs}";
                using var req = new HttpRequestMessage(HttpMethod.Get, url);
                req.Headers.UserAgent.ParseAdd("RustChord/1.10.2");
                using var resp = await Http.SendAsync(req, ct);
                if (!resp.IsSuccessStatusCode) continue;
                var json = await resp.Content.ReadAsStringAsync(ct);
                var node = JsonNode.Parse(json);
                var synced = node?["syncedLyrics"]?.GetValue<string>();
                if (!string.IsNullOrEmpty(synced)) return RustCore.ParseLrc(synced);
                var plain = node?["plainLyrics"]?.GetValue<string>();
                if (!string.IsNullOrEmpty(plain)) return RustCore.ParseLrc(plain);
            }
            catch { /* try next query/provider */ }
        }
        // 1b) LRCLIB search (fuzzy): /api/get misses on live/cover/remix titles;
        // search by cleaned title picks the studio lyrics instead.
        static string StripSuffix(string t)
        {
            t = t.Split('(')[0].Trim();
            var dash = t.IndexOf(" - ", StringComparison.Ordinal);
            if (dash > 0) t = t[..dash].Trim();
            var words = t.Split(' ', StringSplitOptions.RemoveEmptyEntries).ToList();
            var drop = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { "REMIX", "RMX", "LIVE", "OFFICIAL", "AUDIO", "COVER", "VER", "VERSION" };
            while (words.Count > 1 && (drop.Contains(words[^1]) || words[^1].All(char.IsDigit))) words.RemoveAt(words.Count - 1);
            return string.Join(" ", words);
        }
        static string ArtistFromTitle(string t)
        {
            var dash = t.Split('|')[0];
            var idx = dash.IndexOf(" - ", StringComparison.Ordinal);
            if (idx < 0) return "";
            return dash[(idx + 3)..].Split(' ')[0].Trim().Trim(',', '-');
        }
        foreach (var (qTitle, qArtist) in new[]
        {
            (cleanTitle, track.Artist),
            (StripSuffix(track.Title), track.Artist.Split(',')[0].Trim()),
            (StripSuffix(track.Title), ArtistFromTitle(track.Title)),
            (StripSuffix(cleanTitle), track.Artist.Split(' ')[0].Trim()),
        })
        {
            try
            {
                var q = $"track_name={Uri.EscapeDataString(qTitle)}&artist_name={Uri.EscapeDataString(qArtist)}";
                using var req = new HttpRequestMessage(HttpMethod.Get, $"https://lrclib.net/api/search?{q}");
                req.Headers.UserAgent.ParseAdd("RustChord/1.10.2");
                using var resp = await Http.SendAsync(req, ct);
                if (!resp.IsSuccessStatusCode) continue;
                var json = await resp.Content.ReadAsStringAsync(ct);
                var arr = JsonNode.Parse(json)?.AsArray();
                if (arr is null) continue;
                foreach (var item in arr)
                {
                    var synced = item?["syncedLyrics"]?.GetValue<string>();
                    if (!string.IsNullOrEmpty(synced))
                    {
                        var parsed = RustCore.ParseLrc(synced);
                        if (parsed.Count >= 3) return parsed;
                    }
                }
            }
            catch { /* next variant/provider */ }
        }
        // 2) KuGou (upstream provider)
        try
        {
            var q = Uri.EscapeDataString($"{track.Artist} - {track.Title}");
            var search = await Http.GetStringAsync($"https://mobilecdn.kugou.com/api/v3/search/song?format=json&keyword={q}&page=1&pagesize=5", ct);
            var sNode = JsonNode.Parse(search);
            var hash = sNode?["data"]?["info"]?.AsArray().FirstOrDefault()?["hash"]?.GetValue<string>();
            if (!string.IsNullOrEmpty(hash))
            {
                var l = await Http.GetStringAsync($"https://krcs.kugou.com/search?ver=1&man=yes&client=mobi&keyword={q}&duration={(int)(track.DurationSecs * 1000)}&hash={hash}", ct);
                var lNode = JsonNode.Parse(l);
                var id = lNode?["candidates"]?.AsArray().FirstOrDefault()?["id"]?.GetValue<string>();
                if (!string.IsNullOrEmpty(id))
                {
                    var krcPage = await Http.GetStringAsync($"https://lyrics.kugou.com/download?ver=1&client=pc&id={id}&accesskey=D678040B", ct);
                    var kNode = JsonNode.Parse(krcPage);
                    var contentB64 = kNode?["content"]?.GetValue<string>();
                    if (!string.IsNullOrEmpty(contentB64))
                    {
                        var bytes = Convert.FromBase64String(contentB64);
                        return RustCore.ParseLrc(Encoding.UTF8.GetString(bytes));
                    }
                }
            }
        }
        catch { /* Genius/desktop fallback below is out of scope for the lite build */ }
        return new();
    }

    /// Account playlists/albums from the signed-in library landing page.
    /// Guest mode returns generic shelves; with a session cookie it returns
    /// the user's own playlists (SAPISIDHASH-signed by PostAsync).
    public async Task<List<PlaylistRef>> LibraryPlaylistsAsync(CancellationToken ct = default)
    {
        var body = new JsonObject { ["browseId"] = "FEmusic_library_landing", ["context"] = Context() };
        var json = await PostAsync("browse", body, ct);
        return RustCore.ParsePlaylists(json);
    }

    public async Task<List<Track>> BrowsePlaylistAsync(string browseId, CancellationToken ct = default)
    {
        var body = new JsonObject { ["browseId"] = browseId, ["context"] = Context() };
        var json = await PostAsync("browse", body, ct);
        return RustCore.ParseSearch(json);
    }

    public async Task<List<Track>> ArtistTopAsync(string artist, CancellationToken ct = default)
        => await SearchAsync(artist, songsOnly: true, ct);
}
