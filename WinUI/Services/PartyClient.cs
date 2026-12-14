using System.Net.WebSockets;
using System.Text;
using System.Text.Json.Nodes;

namespace BitChordWinUI.Services;

/// Listen Together client speaking the upstream BitChord party protocol
/// (backend/ wire format): REST create/join for a membership token, then a
/// WebSocket at /ws/parties/{code} with Bearer auth. The server is the same
/// one the Android app uses, so a phone in a party and RustChord on PC hear
/// the same track at the same position; each device resolves the audio
/// itself (videoId -> our cache/yt-dlp pipeline).
public sealed class PartyClientService
{
    private static readonly HttpClient Http = new() { Timeout = TimeSpan.FromSeconds(20) };
    private ClientWebSocket? _ws;
    private CancellationTokenSource? _cts;
    private string? _token;
    private string? _code;
    private long _lastSeq = -1;
    private List<Track> _queueTracks = new();
    private int _queueIndex = -1;

    public bool IsConnected => _ws?.State == WebSocketState.Open;
    public bool IsHost { get; private set; }
    public string? PartyCode => _code;
    public bool IsApplyingRemote { get; private set; }
    public event Action<string>? StatusChanged;

    private string? _serverOverride;

    private string ServerBase()
    {
        if (!string.IsNullOrWhiteSpace(_serverOverride)) return _serverOverride.Trim().TrimEnd('/');
        var s = App.State.Settings.PartyServer;
        return string.IsNullOrWhiteSpace(s) ? "https://bitchord-listen-together.onrender.com" : s.Trim().TrimEnd('/');
    }

    private string DeviceId()
    {
        try
        {
            var path = Path.Combine(App.State.DataDir, "device-id.txt");
            if (File.Exists(path))
            {
                var v = File.ReadAllText(path).Trim();
                if (v.Length >= 8) return v;
            }
            var id = "pc-" + Guid.NewGuid().ToString("N")[..12];
            Directory.CreateDirectory(App.State.DataDir);
            File.WriteAllText(path, id);
            return id;
        }
        catch { return "pc-" + Guid.NewGuid().ToString("N")[..12]; }
    }

    private JsonObject Identity(string displayName) => new()
    {
        ["userId"] = "rustchord-" + Guid.NewGuid().ToString("N")[..12],
        ["deviceId"] = DeviceId(),
        ["displayName"] = string.IsNullOrWhiteSpace(displayName) ? "RustChord PC" : displayName,
    };

    private string DisplayName()
    {
        var n = App.State.Settings.GoogleAccountName;
        return string.IsNullOrWhiteSpace(n) ? "RustChord PC" : n;
    }

    public async Task<(bool ok, string message)> CreatePartyAsync()
    {
        try
        {
            var json = await PostJson("/api/parties", Identity(DisplayName()));
            return await EnterAsync(json, isHost: true);
        }
        catch (Exception ex) { return (false, $"Create failed: {ex.Message}"); }
    }

    public async Task<(bool ok, string message)> JoinPartyAsync(string input)
    {
        try
        {
            input = input.Trim();
            // Invite links from the phone may carry ?server=<url> — honour it.
            var mServer = System.Text.RegularExpressions.Regex.Match(input, @"[?&]server=([^&\s]+)");
            if (mServer.Success) _serverOverride = Uri.UnescapeDataString(mServer.Groups[1].Value);
            string code = input;
            // Web invite URL: https://<server>/invite/CODE57 (phone share links)
            var mInvite = System.Text.RegularExpressions.Regex.Match(input, @"/invite/([A-Za-z0-9]+)");
            if (mInvite.Success)
            {
                code = mInvite.Groups[1].Value;
                var origin = System.Text.RegularExpressions.Regex.Match(input, @"^https?://[^/]+");
                if (origin.Success && string.IsNullOrEmpty(_serverOverride)) _serverOverride = origin.Value;
            }
            else
            {
                var parsed = RustCore.Call<JsonObject>("party_invite_code", new JsonObject { ["url"] = input })?["code"]?.GetValue<string>();
                if (!string.IsNullOrEmpty(parsed)) code = parsed;
            }
            code = code.Trim().ToUpperInvariant();
            var mCode = System.Text.RegularExpressions.Regex.Match(code, @"[A-Z0-9]{4,}");
            code = mCode.Success ? mCode.Value : code;
            if (code.Length < 4) return (false, "Invalid party code.");
            var json = await PostJson($"/api/parties/{Uri.EscapeDataString(code)}/join", Identity(DisplayName()));
            return await EnterAsync(json, isHost: false);
        }
        catch (Exception ex) { return (false, $"Join failed: {ex.Message}"); }
    }

    private async Task<string> PostJson(string path, JsonObject body)
    {
        for (int attempt = 0; attempt < 2; attempt++)
        {
            using var req = new HttpRequestMessage(HttpMethod.Post, ServerBase() + path);
            req.Content = new StringContent(body.ToJsonString(), Encoding.UTF8, "application/json");
            using var resp = await Http.SendAsync(req);
            var text = await resp.Content.ReadAsStringAsync();
            if (resp.IsSuccessStatusCode) return text;
            int code = (int)resp.StatusCode;
            // Render free tier: 502/503 while the service wakes up — retry once.
            if ((code == 502 || code == 503) && attempt == 0)
            {
                StartupLog.Write($"Party server HTTP {code} on {path} — retrying in 4s (waking?)");
                await Task.Delay(4000);
                continue;
            }
            string friendly;
            if (text.Contains("<html", StringComparison.OrdinalIgnoreCase))
            {
                friendly = $"HTTP {code} (party server unavailable/suspended at {ServerBase()})";
            }
            else
            {
                try
                {
                    var errNode = JsonNode.Parse(text)?.AsObject();
                    var msg = errNode?["message"]?.GetValue<string>();
                    var err = errNode?["error"]?.GetValue<string>();
                    friendly = !string.IsNullOrWhiteSpace(msg) ? msg : $"HTTP {code}: {err ?? text}";
                }
                catch { friendly = $"HTTP {code}: {text}"; }
            }
            throw new InvalidOperationException(friendly);
        }
        throw new InvalidOperationException("Party server unavailable.");
    }

    private async Task<(bool ok, string message)> EnterAsync(string membershipJson, bool isHost)
    {
        var node = JsonNode.Parse(membershipJson)?.AsObject();
        _code = node?["code"]?.GetValue<string>();
        _token = node?["token"]?.GetValue<string>();
        IsHost = isHost;
        if (string.IsNullOrEmpty(_code) || string.IsNullOrEmpty(_token))
            return (false, "Server did not return code/token.");
        await ConnectSocketAsync();
        var msg = $"{(isHost ? "Hosting" : "Joined")} party {_code}";
        StatusChanged?.Invoke(msg);
        StartupLog.Write($"Party {msg}");
        // Apply whatever is already playing in the party snapshot.
        if (node?["party"]?["playback"] is JsonObject pb) _ = ApplyPlaybackAsync(pb);
        if (node?["party"]?["queue"] is JsonObject q) ApplyQueue(q);
        return (true, msg);
    }

    private async Task ConnectSocketAsync()
    {
        // Capture credentials FIRST: disconnect cleanup must not clear them
        // (it did — producing /ws/parties/ with an empty code -> HTTP 404).
        var code = _code;
        var token = _token;
        await DisconnectSocketOnlyAsync();
        _cts = new CancellationTokenSource();
        var wsUrl = ServerBase().Replace("https://", "wss://").Replace("http://", "ws://");
        _ws = new ClientWebSocket();
        _ws.Options.SetRequestHeader("Authorization", $"Bearer {token}");
        var connectUrl = $"{wsUrl}/ws/parties/{code}";
        StartupLog.Write($"Party WS connecting url={connectUrl} tokenLen={token?.Length}");
        await _ws.ConnectAsync(new Uri(connectUrl), _cts.Token);
        _lastSeq = -1;
        _ = Task.Run(ReceiveLoopAsync);
    }

    private async Task ReceiveLoopAsync()
    {
        var ws = _ws;
        if (ws is null) return;
        var buf = new byte[64 * 1024];
        try
        {
            while (ws.State == WebSocketState.Open && (_cts?.IsCancellationRequested ?? true) == false)
            {
                using var ms = new MemoryStream();
                WebSocketReceiveResult res;
                do
                {
                    res = await ws.ReceiveAsync(new ArraySegment<byte>(buf), _cts!.Token);
                    if (res.MessageType == WebSocketMessageType.Close) return;
                    ms.Write(buf, 0, res.Count);
                } while (!res.EndOfMessage);
                var text = Encoding.UTF8.GetString(ms.ToArray());
                await HandleFrameAsync(text);
            }
        }
        catch (Exception ex) { StartupLog.Write($"Party socket closed: {ex.GetType().Name}"); }
    }

    private async Task HandleFrameAsync(string text)
    {
        try
        {
            var frame = JsonNode.Parse(text)?.AsObject();
            if (frame is null) return;
            var type = frame["type"]?.GetValue<string>();
            switch (type)
            {
                case "welcome":
                case "state":
                    var pb = frame["playback"] as JsonObject ?? frame["party"]?["playback"] as JsonObject;
                    if (pb is not null) await ApplyPlaybackAsync(pb);
                    if (frame["party"]?["queue"] is JsonObject wq) ApplyQueue(wq);
                    break;
                case "queue":
                    if (frame["queue"] is JsonObject q) ApplyQueue(q);
                    // Queue changed under us: if it carries a new index/track, state frame follows.
                    break;
                case "members":
                    var n = frame["members"]?.AsArray().Count ?? 0;
                    StatusChanged?.Invoke($"Party {_code} · {n} members");
                    break;
                case "error":
                    StartupLog.Write($"Party error frame: {text}");
                    StatusChanged?.Invoke(frame["message"]?.GetValue<string>() ?? "Party error");
                    break;
            }
        }
        catch (Exception ex) { StartupLog.Write($"Party frame failed: {ex.Message}"); }
    }

    private void ApplyQueue(JsonObject queue)
    {
        try
        {
            var items = queue["items"]?.AsArray() ?? new JsonArray();
            _queueTracks = items.Select(i => new Track
            {
                Id = i?["videoId"]?.GetValue<string>() ?? "",
                Title = i?["title"]?.GetValue<string>() ?? "",
                Artist = i?["artist"]?.GetValue<string>() ?? "",
                Album = "",
                ArtworkUrl = i?["thumbnailUrl"]?.GetValue<string>() ?? "",
                DurationSecs = (i?["durationMs"]?.GetValue<double>() ?? 0) / 1000.0,
                Source = "YouTube",
            }).Where(t => !string.IsNullOrEmpty(t.Id)).ToList();
            _queueIndex = queue["index"]?.GetValue<int>() ?? -1;
        }
        catch (Exception ex) { StartupLog.Write($"ApplyQueue failed: {ex.Message}"); }
    }

    private async Task ApplyPlaybackAsync(JsonObject playback)
    {
        try
        {
            long seq = playback["seq"]?.GetValue<long>() ?? 0;
            if (seq <= _lastSeq) return;
            _lastSeq = seq;
            var trackNode = playback["track"] as JsonObject;
            string videoId = trackNode?["videoId"]?.GetValue<string>() ?? "";
            bool isPlaying = playback["isPlaying"]?.GetValue<bool>() ?? false;
            double effectivePos = (playback["effectivePositionMs"]?.GetValue<double>() ?? playback["positionMs"]?.GetValue<double>() ?? 0) / 1000.0;
            if (string.IsNullOrEmpty(videoId)) return;

            bool sameTrack = App.Playback.Current?.Id == videoId;
            if (!sameTrack)
            {
                var track = new Track
                {
                    Id = videoId,
                    Title = trackNode?["title"]?.GetValue<string>() ?? "",
                    Artist = trackNode?["artist"]?.GetValue<string>() ?? "",
                    ArtworkUrl = trackNode?["thumbnailUrl"]?.GetValue<string>() ?? "",
                    DurationSecs = (trackNode?["durationMs"]?.GetValue<double>() ?? 0) / 1000.0,
                    Source = "YouTube",
                };
                IsApplyingRemote = true;
                try
                {
                    var queue = _queueTracks.Count > 0 ? _queueTracks : new List<Track> { track };
                    int idx = _queueTracks.FindIndex(t => t.Id == videoId);
                    if (idx < 0) { queue = new List<Track> { track }; idx = 0; }
                    _queueTracks = queue;
                    await App.Playback.PlayTracksAsync(queue, idx);
                }
                finally { IsApplyingRemote = false; }
            }
            // Sync position/transport to the server's effective position.
            IsApplyingRemote = true;
            try
            {
                double drift = Math.Abs(App.Playback.PositionSecs - effectivePos);
                if (drift > 1.5 && App.Playback.DurationSecs > 0)
                    App.Playback.Seek(TimeSpan.FromSeconds(Math.Max(0, effectivePos)));
                if (isPlaying && !App.Playback.IsPlaying) App.Playback.TogglePlayPause();
                else if (!isPlaying && App.Playback.IsPlaying) App.Playback.TogglePlayPause();
            }
            finally { IsApplyingRemote = false; }
            StartupLog.Write($"Party state seq={seq} track={videoId} playing={isPlaying} pos={effectivePos:F1}s");
        }
        catch (Exception ex) { StartupLog.Write($"ApplyPlayback failed: {ex.Message}"); }
    }

    // ---- local control -> server (host/family free-for-all, server enforces hostOnly) ----
    public void OnLocalTransport(string action, double positionSecs)
    {
        if (!IsConnected || IsApplyingRemote) return;
        _ = SendControlAsync(action, new JsonObject { ["positionMs"] = (long)(positionSecs * 1000) });
    }

    public void OnLocalTrackChanged(Track? track)
    {
        if (!IsConnected || IsApplyingRemote || track is null) return;
        if (track.Source == "Local") return; // device files are not party tracks
        _ = Task.Run(async () =>
        {
            var pt = new JsonObject
            {
                ["videoId"] = track.Id,
                ["title"] = track.Title,
                ["artist"] = track.Artist,
                ["thumbnailUrl"] = string.IsNullOrEmpty(track.ArtworkUrl) ? null : track.ArtworkUrl,
                ["durationMs"] = (long)(track.DurationSecs * 1000),
                ["fromAutoplay"] = false,
            };
            var queue = App.State.QueueTracks.Where(t => t.Source != "Local").ToList();
            int idx = queue.FindIndex(t => t.Id == track.Id);
            if (queue.Count > 1 && idx >= 0)
            {
                var arr = new JsonArray();
                foreach (var t in queue)
                    arr.Add(new JsonObject
                    {
                        ["videoId"] = t.Id, ["title"] = t.Title, ["artist"] = t.Artist,
                        ["thumbnailUrl"] = string.IsNullOrEmpty(t.ArtworkUrl) ? null : t.ArtworkUrl,
                        ["durationMs"] = (long)(t.DurationSecs * 1000), ["fromAutoplay"] = false,
                    });
                await SendControlAsync("setQueue", new JsonObject { ["queue"] = arr, ["queueIndex"] = idx });
            }
            else
            {
                await SendControlAsync("setTrack", new JsonObject { ["track"] = pt, ["positionMs"] = 0, ["isPlaying"] = true });
            }
            StatusChanged?.Invoke($"Party {_code} · playing {track.Title}");
        });
    }

    private async Task SendControlAsync(string action, JsonObject fields)
    {
        try
        {
            if (_ws?.State != WebSocketState.Open) return;
            var frame = new JsonObject { ["type"] = "control", ["action"] = action };
            foreach (var (k, v) in fields) frame[k] = v?.DeepClone();
            var bytes = Encoding.UTF8.GetBytes(frame.ToJsonString());
            await _ws.SendAsync(new ArraySegment<byte>(bytes), WebSocketMessageType.Text, true, CancellationToken.None);
            StartupLog.Write($"Party control sent: {action}");
        }
        catch (Exception ex) { StartupLog.Write($"Party control failed: {ex.Message}"); }
    }

    public async Task DisconnectAsync()
    {
        await DisconnectSocketOnlyAsync();
        _code = null;
        _token = null;
        _lastSeq = -1;
        IsHost = false;
    }

    private async Task DisconnectSocketOnlyAsync()
    {
        try
        {
            _cts?.Cancel();
            if (_ws is { State: WebSocketState.Open })
            {
                using var cts = new CancellationTokenSource(2000);
                await _ws.CloseAsync(WebSocketCloseStatus.NormalClosure, "leave", cts.Token);
            }
            _ws?.Dispose();
        }
        catch { }
        _ws = null;
    }
}
