using System.IO.Pipes;
using System.Text;
using System.Text.Json.Nodes;

namespace BitChordWinUI.Services;

/// Discord Rich Presence over the local IPC pipe (the Kizzy-protocol port
/// upstream BitChord uses, with BitChord's own Discord application id).
/// Custom timestamps: `start` is back-dated by the current playback
/// position so Discord shows a counting elapsed time, `end` is projected.
/// Best-effort only: if Discord is not running this quietly does nothing.
public sealed class DiscordRpcService
{
    private const string ClientId = "1543679166967193620"; // BitChord's Discord app (upstream)
    private NamedPipeClientStream? _pipe;
    private bool _ready;
    private string? _lastKey;
    private DateTime _lastSent = DateTime.MinValue;
    private readonly SemaphoreSlim _gate = new(1, 1);

    public void Update(Track? track, double positionSecs, double durationSecs)
    {
        _ = Task.Run(async () =>
        {
            if (!App.State.Settings.DiscordRichPresence)
            {
                await ClearAsync();
                return;
            }
            if (track is null) { await ClearAsync(); return; }
            var key = $"{track.Id}|{(long)positionSecs / 15}";
            if (key == _lastKey && DateTime.UtcNow - _lastSent < TimeSpan.FromSeconds(30)) return;
            _lastKey = key;
            _lastSent = DateTime.UtcNow;
            await SendAsync(track, positionSecs, durationSecs);
        });
    }

    public async Task ClearAsync()
    {
        _lastKey = null;
        await SendActivityAsync(null);
    }

    private async Task SendAsync(Track track, double pos, double dur)
    {
        try
        {
            if (_pipe is null || !_pipe.IsConnected)
            {
                if (!await ConnectAsync()) return;
            }
            long now = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
            long start = now - (long)Math.Max(0, pos);
            var cfg = App.State.Settings;
            string Fmt(string? tpl, string fallback) =>
                string.IsNullOrWhiteSpace(tpl) ? fallback
                : tpl.Replace("{title}", track.Title).Replace("{artist}", track.Artist).Replace("{album}", track.Album);
            var activity = new JsonObject
            {
                ["details"] = Fmt(cfg.DiscordDetailsTemplate, track.Title),
                ["state"] = Fmt(cfg.DiscordStateTemplate, track.Artist),
                ["type"] = 2, // LISTENING
                ["instance"] = true,
                ["timestamps"] = dur > 0
                    ? new JsonObject { ["start"] = start, ["end"] = start + (long)dur }
                    : new JsonObject { ["start"] = start },
                ["buttons"] = !string.IsNullOrWhiteSpace(cfg.DiscordButtonLabel) && !string.IsNullOrWhiteSpace(cfg.DiscordButtonUrl)
                    ? new JsonArray { new JsonObject { ["label"] = cfg.DiscordButtonLabel, ["url"] = cfg.DiscordButtonUrl } }
                    : new JsonArray(),
            };
            await SendActivityAsync(activity);
        }
        catch { Disconnect(); }
    }

    private async Task SendActivityAsync(JsonObject? activity)
    {
        await _gate.WaitAsync();
        try
        {
            if (_pipe is null || !_pipe.IsConnected) return;
            var payload = new JsonObject
            {
                ["cmd"] = "SET_ACTIVITY",
                ["args"] = new JsonObject
                {
                    ["pid"] = Environment.ProcessId,
                    ["activity"] = activity?.DeepClone(),
                },
                ["nonce"] = Guid.NewGuid().ToString(),
            };
            await WriteFrameAsync(1, payload.ToJsonString());
        }
        catch { Disconnect(); }
        finally { _gate.Release(); }
    }

    private async Task<bool> ConnectAsync()
    {
        for (int i = 0; i < 10; i++)
        {
            var pipe = new NamedPipeClientStream(".", $"discord-ipc-{i}", PipeDirection.InOut, PipeOptions.Asynchronous);
            try
            {
                using var cts = new CancellationTokenSource(1200);
                await pipe.ConnectAsync(cts.Token);
                _pipe = pipe;
                var appId = App.State.Settings.DiscordAppId;
                var hello = new JsonObject { ["v"] = 1, ["client_id"] = string.IsNullOrWhiteSpace(appId) ? ClientId : appId.Trim() };
                await WriteFrameAsync(0, hello.ToJsonString());
                _ready = true;
                StartupLog.Write($"Discord RPC connected on discord-ipc-{i}");
                return true;
            }
            catch { try { pipe.Dispose(); } catch { } }
        }
        return false;
    }

    private async Task WriteFrameAsync(int opcode, string json)
    {
        if (_pipe is null) return;
        var body = Encoding.UTF8.GetBytes(json);
        var header = new byte[8];
        BitConverter.GetBytes(opcode).CopyTo(header, 0);
        BitConverter.GetBytes(body.Length).CopyTo(header, 4);
        await _pipe.WriteAsync(header);
        await _pipe.WriteAsync(body);
        await _pipe.FlushAsync();
    }

    private void Disconnect()
    {
        _ready = false;
        try { _pipe?.Dispose(); } catch { }
        _pipe = null;
        _lastKey = null;
    }
}
