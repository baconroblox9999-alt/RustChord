using System.Timers;
using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.UI.Xaml.Controls;
using Windows.Media;
using Windows.Media.Core;
using Windows.Media.Playback;
using Windows.Storage;

namespace BitChordWinUI.Services;

/// Playback shell. Queue/episode logic is Rust (via JSON state round-trip);
/// this class only drives MediaPlayer (which gives SMTC media keys + the
/// Windows volume flyout for free — the 1.8 desktop needed a native bridge
/// for the same thing) and local-file playback through Media Foundation.
public sealed class PlaybackService
{
    public MediaPlayer Player { get; } = new() { AudioCategory = MediaPlayerAudioCategory.Media };
    public MediaPlayerElement? Element;
    public Track? Current;
    public bool IsPlaying => Player.PlaybackSession?.PlaybackState == MediaPlaybackState.Playing;
    public event Action<Track?>? TrackChanged;
    public event Action? PositionChanged;
    public event Action? PlayStateChanged;

    private readonly InnertubeService _yt = new();
    private System.Timers.Timer? _posTimer;
    private System.Timers.Timer? _sleepTimer;
    private DateTime _startedAt;
    private double _listenAccum;
    private double _lastPos;

    public PlaybackService()
    {
        StartupLog.Write("PlaybackService.ctor begin");
        try { Player.CommandManager.IsEnabled = true; } catch (Exception ex) { StartupLog.Write($"CommandManager failed {ex.GetType().Name}: {ex.Message}"); }
        StartupLog.Write("PlaybackService MediaPlayer created");
        try
        {
            var smtc = Player.SystemMediaTransportControls;
            StartupLog.Write($"SMTC null={smtc is null} Session null={Player.PlaybackSession is null}");
            if (smtc is not null)
            {
                smtc.IsEnabled = true;
                smtc.IsPlayEnabled = true; smtc.IsPauseEnabled = true; smtc.IsNextEnabled = true; smtc.IsPreviousEnabled = true;
                smtc.ButtonPressed += (senderSm, e) =>
                {
                    _ = Task.Run(async () =>
                    {
                        switch (e.Button)
                        {
                            case SystemMediaTransportControlsButton.Play: App.MainWin!.DispatcherQueue.TryEnqueue(() => Player.Play()); break;
                            case SystemMediaTransportControlsButton.Pause: App.MainWin!.DispatcherQueue.TryEnqueue(() => Player.Pause()); break;
                            case SystemMediaTransportControlsButton.Next: App.MainWin!.DispatcherQueue.TryEnqueue(() => { _ = NextAsync(); }); break;
                            case SystemMediaTransportControlsButton.Previous: App.MainWin!.DispatcherQueue.TryEnqueue(() => { _ = PreviousAsync(); }); break;
                        }
                    });
                };
            }
            var session = Player.PlaybackSession;
            if (session is not null)
            {
                session.PlaybackStateChanged += (s, _) =>
                {
                    if (s is MediaPlaybackSession ms && ms.PlaybackState == MediaPlaybackState.Playing) _startedAt = DateTime.Now;
                    PlayStateChanged?.Invoke();
                };
            }
            Player.MediaEnded += (s, _) =>
            {
                StartupLog.Write("MediaEnded");
                App.MainWin?.DispatcherQueue.TryEnqueue(async () => await AdvanceAfterEndAsync());
            };
            Player.MediaOpened += (s, _) => StartupLog.Write($"MediaOpened state={Player.PlaybackSession?.PlaybackState}");
            Player.MediaFailed += (s, e) => StartupLog.Write($"MediaFailed err={e.Error}");
            StartupLog.Write("SMTC/session wiring ok");
        }
        catch (Exception ex) { StartupLog.Write($"SMTC/session wiring failed {ex.GetType().Name}: {ex.Message}"); }
        TrackChanged += t =>
        {
            App.Discord.Update(t, 0, t?.DurationSecs ?? 0);
            App.Party.OnLocalTrackChanged(t);
        };
        _posTimer = new System.Timers.Timer(App.State.Settings?.LiteMode == true ? 500 : 250);
        _posTimer.Elapsed += (_, _) =>
        {
            AccumulateListen();
            PositionChanged?.Invoke();
            if (Current is not null && App.State.Settings.DiscordRichPresence)
                App.Discord.Update(Current, PositionSecs, DurationSecs);
        };
        _posTimer.Start();
    }

    private void AccumulateListen()
    {
        var pos = Player.PlaybackSession?.Position.TotalSeconds ?? 0;
        if (pos > _lastPos && Player.PlaybackSession?.PlaybackState == MediaPlaybackState.Playing)
            _listenAccum += pos - _lastPos;
        _lastPos = pos;
    }

    public MediaPlaybackItem? MakeItem(string uri)
    {
        try { return new MediaPlaybackItem(MediaSource.CreateFromUri(new Uri(uri))); } catch { return null; }
    }

    public async Task PlayTracksAsync(IList<Track> tracks, int startIndex = 0)
    {
        try { await PlayTracksInnerAsync(tracks, startIndex); }
        catch (Exception ex)
        {
            StartupLog.Write($"PlayTracksAsync failed {ex.GetType().Name}: {ex.Message}");
            App.State.StatusMessage = $"Playback error: {ex.Message}";
            App.MainWin?.ShowStatus(App.State.StatusMessage);
        }
    }

    private async Task PlayTracksInnerAsync(IList<Track> tracks, int startIndex = 0)
    {
        if (tracks.Count == 0) return;
        StartupLog.Write($"PlayTracksAsync count={tracks.Count} start={startIndex} firstId={tracks[Math.Clamp(startIndex,0,tracks.Count-1)].Id}");
        App.State.QueueTracks.Clear();
        foreach (var t in tracks) App.State.QueueTracks.Add(t);
        JsonArray arr = new();
        foreach (var t in tracks) arr.Add(JsonSerializerNode(t));
        var r = RustCore.Call<JsonObject>("queue_new", new JsonObject { ["tracks_json"] = arr.ToJsonString() });
        StartupLog.Write($"queue_new stateNull={r?["state"] is null} currentNull={r?["current"] is null}");
        if (r?["state"] is JsonObject st) App.State.QueueState = RustCore.Detach(st)!;
        // Advance SILENTLY to startIndex (state-only, no playback): previously
        // this called NextAsync() per step, which actually PLAYED every
        // intermediate track — the "tracks jump around chaotically" bug.
        for (int i = 0; i < startIndex; i++) AdvanceSilent(1);
        var target = tracks[Math.Clamp(startIndex, 0, tracks.Count - 1)];
        await PlayTrackAsync(target);
    }

    private static JsonNode JsonSerializerNode(Track t) => System.Text.Json.JsonSerializer.SerializeToNode(t)!;

    public async Task PlayCurrentAsync()
    {
        var cur = CurrentFromState();
        if (cur is null) return;
        await PlayTrackAsync(cur);
    }

    private int _playGeneration;

    private void AdvanceSilent(int step)
    {
        var r = RustCore.Call<JsonObject>("queue_advance", new JsonObject { ["state"] = RustCore.Detach(App.State.QueueState), ["step"] = step });
        if (r?["state"] is JsonObject st) App.State.QueueState = RustCore.Detach(st)!;
    }

    private Track? CurrentFromState()
    {
        // Rust queue state stores `current` as an INDEX into tracks;
        // the track object only exists at the response top level.
        // (Reading the index as a Track threw and silently killed playback.)
        try
        {
            int idx = 0;
            var node = App.State.QueueState["current"];
            if (node is not null)
            {
                try { idx = node.GetValue<int>(); }
                catch { idx = node.Deserialize<int>(RustCore.JsonOpts); }
            }
            var tracks = App.State.QueueState["tracks"]?.Deserialize<List<Track>>(RustCore.JsonOpts);
            if (tracks is { Count: > 0 })
            {
                var cur = tracks[Math.Clamp(idx, 0, tracks.Count - 1)];
                Current = cur;
                return cur;
            }
        }
        catch (Exception ex) { StartupLog.Write($"CurrentFromState failed: {ex.Message}"); }
        return App.State.QueueTracks.FirstOrDefault();
    }

    private static readonly HttpClient StreamHttp = CreateStreamHttp();
    private static HttpClient CreateStreamHttp()
    {
        var h = new HttpClient { Timeout = TimeSpan.FromMinutes(5) };
        h.DefaultRequestHeaders.UserAgent.ParseAdd("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36");
        return h;
    }

    private string CacheDir => Path.Combine(App.State.DataDir, "cache");

    private string? FindCached(Track track)
    {
        try
        {
            var safeId = string.Join("_", track.Id.Split(Path.GetInvalidFileNameChars()));
            foreach (var ext in new[] { "m4a", "webm", "opus", "mp3", "aac" })
            {
                var p = Path.Combine(CacheDir, safeId + "." + ext);
                if (File.Exists(p) && new FileInfo(p).Length > 100_000) return p;
            }
        }
        catch { }
        return null;
    }

    private static string? YtDlpPath()
    {
        foreach (var cand in new[]
        {
            Path.Combine(AppContext.BaseDirectory, "tools", "yt-dlp.exe"),
            Path.Combine(AppContext.BaseDirectory, "yt-dlp.exe"),
            @"D:\Data\tools\yt-dlp.exe",
        })
            if (File.Exists(cand)) return cand;
        return null;
    }

    /// Download audio with the bundled yt-dlp (handles googlevideo SABR/range
    /// rules that reject plain HTTP downloads) into the cache. No conversion:
    /// Media Foundation plays the downloaded WebM/Opus or M4A/AAC file locally.
    private async Task<string?> DownloadViaYtDlpAsync(Track track)
    {
        var exe = YtDlpPath();
        if (exe is null) { StartupLog.Write("yt-dlp not found next to exe"); return null; }
        var safeId = string.Join("_", track.Id.Split(Path.GetInvalidFileNameChars()));
        Directory.CreateDirectory(CacheDir);
        var pattern = Path.Combine(CacheDir, safeId + ".%(ext)s");
        var psi = new System.Diagnostics.ProcessStartInfo
        {
            FileName = exe,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false,
            CreateNoWindow = true,
            WorkingDirectory = CacheDir,
        };
        psi.ArgumentList.Add("--no-playlist");
        psi.ArgumentList.Add("--no-warnings");
        psi.ArgumentList.Add("--no-progress");
        psi.ArgumentList.Add("-f");
        psi.ArgumentList.Add("bestaudio/best");
        psi.ArgumentList.Add("-o");
        psi.ArgumentList.Add(pattern);
        psi.ArgumentList.Add($"https://music.youtube.com/watch?v={track.Id}");
        StartupLog.Write($"yt-dlp start id={track.Id}");
        using var proc = System.Diagnostics.Process.Start(psi);
        if (proc is null) return null;
        var errTask = proc.StandardError.ReadToEndAsync();
        string? line;
        while ((line = await proc.StandardOutput.ReadLineAsync()) is not null)
        {
            if (line.Contains("[download]"))
            {
                StartupLog.Write(line.Trim());
                App.State.StatusMessage = line.Trim();
            }
        }
        await proc.WaitForExitAsync();
        var err = await errTask;
        StartupLog.Write($"yt-dlp exit={proc.ExitCode} err={err.Trim()}");
        if (proc.ExitCode != 0) return null;
        var found = FindCached(track);
        if (found is not null) RegisterCache(track, found);
        return found;
    }

    private void RegisterCache(Track track, string path)
    {
        try
        {
            var cr = RustCore.Call<JsonObject>("cache_insert", new JsonObject
            { ["state"] = RustCore.Detach(App.State.CacheState), ["id"] = track.Id, ["size"] = new FileInfo(path).Length });
            if (cr?["state"] is JsonObject cst) App.State.CacheState = RustCore.Detach(cst)!;
        }
        catch (Exception ex) { StartupLog.Write($"cache_insert failed: {ex.Message}"); }
    }

    /// Full YouTube-audio acquisition: cache hit -> VR stream chunked download
    /// -> yt-dlp download. Returns a LOCAL file path (Media Foundation plays
    /// local files reliably; raw googlevideo URLs do not survive MF's HTTP).
    private async Task<string?> DownloadYouTubeAudioAsync(Track track)
    {
        var hit = FindCached(track);
        if (hit is not null) { StartupLog.Write($"youtube cache hit {hit}"); return hit; }

        var (url, err, mime) = await _yt.ResolveStreamAsync(track.Id);
        StartupLog.Write($"DownloadYouTubeAudio resolve urlLen={url?.Length ?? 0} err={err}");
        if (url is not null)
        {
            var local = await EnsureCachedAsync(url, mime, track);
            if (local is not null) return local;
            StartupLog.Write("chunked cache download failed — falling back to yt-dlp");
        }
        return await DownloadViaYtDlpAsync(track);
    }

    /// Download a stream URL into the played-only cache (Rust ByteBudgetLru
    /// bookkeeping) and return the local path. Reuses existing cache files.
    private async Task<string?> EnsureCachedAsync(string url, string? mime, Track track)
    {
        try
        {
            var ext = mime?.Contains("mp4") == true ? "m4a" : mime?.Contains("webm") == true ? "webm" : "m4a";
            var safeId = string.Join("_", track.Id.Split(Path.GetInvalidFileNameChars()));
            var dir = Path.Combine(App.State.DataDir, "cache");
            Directory.CreateDirectory(dir);
            var path = Path.Combine(dir, safeId + "." + ext);
            if (File.Exists(path) && new FileInfo(path).Length > 100_000)
            {
                StartupLog.Write($"cache hit {path} ({new FileInfo(path).Length} bytes)");
                return path;
            }

            App.MainWin?.ShowStatus($"Buffering: {track.Title}…");
            var partPath = path + ".part";
            // googlevideo REJECTS unbounded/no Range (403) but accepts BOUNDED
            // ranges. Download sequentially in 1 MiB bounded chunks and append.
            const long Chunk = 1024 * 1024;
            long offset = File.Exists(partPath) ? new FileInfo(partPath).Length : 0;
            long total = -1;
            await using (var fs = new FileStream(partPath, FileMode.Append, FileAccess.Write, FileShare.Read))
            {
                while (true)
                {
                    using var req = new HttpRequestMessage(HttpMethod.Get, url);
                    req.Headers.Range = new System.Net.Http.Headers.RangeHeaderValue(offset, offset + Chunk - 1);
                    using var resp = await StreamHttp.SendAsync(req, HttpCompletionOption.ResponseHeadersRead);
                    if ((int)resp.StatusCode == 416) break; // range not satisfiable = EOF
                    if ((int)resp.StatusCode != 206 && offset == 0 && (int)resp.StatusCode == 200)
                    {
                        // Server ignored Range and sent everything (non-googlevideo URLs).
                        var s0 = await resp.Content.ReadAsStreamAsync();
                        await s0.CopyToAsync(fs);
                        break;
                    }
                    resp.EnsureSuccessStatusCode();
                    total = resp.Content.Headers.ContentRange?.Length ?? total;
                    var stream = await resp.Content.ReadAsStreamAsync();
                    var buf = new byte[64 * 1024];
                    int read; long chunkDone = 0;
                    while ((read = await stream.ReadAsync(buf)) > 0)
                    {
                        await fs.WriteAsync(buf.AsMemory(0, read));
                        chunkDone += read;
                    }
                    offset += chunkDone;
                    StartupLog.Write($"cache chunk offset={offset} total={total} status={(int)resp.StatusCode}");
                    if (total > 0) App.State.StatusMessage = $"Buffering {track.Title}… {offset * 100 / total}%";
                    if (chunkDone < Chunk || (total > 0 && offset >= total)) break;
                }
            }
            if (offset < 100_000) throw new InvalidOperationException($"download too small ({offset} bytes)");
            File.Move(partPath, path, true);
            long size = new FileInfo(path).Length;
            try
            {
                var cr = RustCore.Call<JsonObject>("cache_insert", new JsonObject
                { ["state"] = RustCore.Detach(App.State.CacheState), ["id"] = track.Id, ["size"] = size });
                if (cr?["state"] is JsonObject cst) App.State.CacheState = RustCore.Detach(cst)!;
            }
            catch (Exception ex) { StartupLog.Write($"cache_insert failed: {ex.Message}"); }
            StartupLog.Write($"cache downloaded {path} ({size} bytes)");
            return path;
        }
        catch (Exception ex)
        {
            // Log only — the yt-dlp fallback runs next; a scary 403 status here
            // (chunked attempt) misleads users while a fallback exists.
            StartupLog.Write($"cache download failed {ex.GetType().Name}: {ex.Message} (trying yt-dlp)");
            return null;
        }
    }

    public async Task PlayTrackAsync(Track track)
    {
        // Generation guard: rapid clicking / SMTC spam must not let stale
        // resolves (slow downloads) overwrite the newest track.
        int gen = ++_playGeneration;
        bool Stale() => gen != _playGeneration;
        RecordListen();
        Current = track;
        StartupLog.Write($"PlayTrack id={track.Id} title={track.Title} source={track.Source} streamUrlLen={track.StreamUrl?.Length ?? 0}");
        string? uri = null;
        string? streamMime = null;
        if (!string.IsNullOrWhiteSpace(track.StreamUrl)) uri = track.StreamUrl;
        else if (track.Source == "Local" && System.IO.File.Exists(track.Id)) uri = new Uri(track.Id).AbsoluteUri;
        else if (track.Source == "YouTube")
        {
            App.State.StatusMessage = "Buffering…";
            TrackChanged?.Invoke(track);
            // Download to local cache first (VR stream chunked, then yt-dlp),
            // then play the FILE — Media Foundation rejects raw googlevideo
            // URLs but plays local WebM/Opus and M4A/AAC files reliably.
            uri = await DownloadYouTubeAudioAsync(track);
            StartupLog.Write($"DownloadYouTubeAudio result={(uri is null ? "null" : "local file")}");
            if (Stale()) { StartupLog.Write($"PlayTrack gen={gen} stale after download, aborting"); return; }
            if (uri is null)
            {
                // Some videos (live concerts, age-gated) are LOGIN_REQUIRED for
                // every guest client. Fall back to the playable studio/audio
                // rendition of the same song instead of dead-ending.
                try
                {
                    var cleanTitle = track.Title.Split('|')[0].Trim();
                    var cands = await _yt.SearchAsync($"{track.Artist} {cleanTitle}", songsOnly: true);
                    StartupLog.Write($"Resolve fallback candidates={cands.Count}");
                    foreach (var cand in cands.Take(3))
                    {
                        if (cand.Id == track.Id) continue;
                        var local = await DownloadYouTubeAudioAsync(cand);
                        StartupLog.Write($"Resolve fallback cand={cand.Id} local={(local is not null)}");
                        if (local is not null)
                        {
                            uri = local;
                            App.State.StatusMessage = $"Playing audio version: {cand.Title} — {cand.Artist}";
                            break;
                        }
                    }
                }
                catch (Exception ex) { StartupLog.Write($"Resolve fallback failed: {ex.Message}"); }
                if (uri is null)
                {
                    var msg = "Could not download audio (YouTube blocked this video for guests). Try another track or sign in (avatar, top-right).";
                    App.State.StatusMessage = msg;
                    App.MainWin?.ShowStatus(msg);
                }
            }
        }
        if (uri is null) { App.State.StatusMessage ??= $"Cannot play “{track.Title}” (no stream URL)."; TrackChanged?.Invoke(track); return; }

        // Media Foundation rejects raw googlevideo URLs (SourceNotSupported)
        // even though they download fine over HTTP. Download to the local
        // cache first (played-only cache, Rust LRU), then play the file.
        if (uri.StartsWith("http", StringComparison.OrdinalIgnoreCase))
        {
            var local = await EnsureCachedAsync(uri, streamMime, track);
            if (local is not null) { uri = local; StartupLog.Write($"playing cached file {local}"); }
            else StartupLog.Write("cache download failed — trying direct stream URL");
        }

        MediaPlaybackItem? item = null;
        if (uri.StartsWith("file:", StringComparison.OrdinalIgnoreCase) || System.IO.File.Exists(uri))
            item = new MediaPlaybackItem(MediaSource.CreateFromUri(new Uri(System.IO.Path.GetFullPath(uri))));
        else item = MakeItem(uri);
        if (item is null) { App.State.StatusMessage = "Unsupported media format."; return; }

        var props = item.GetDisplayProperties();
        props.Type = MediaPlaybackType.Music;
        props.MusicProperties.Title = track.Title;
        props.MusicProperties.Artist = track.Artist;
        props.MusicProperties.AlbumTitle = track.Album;
        if (!string.IsNullOrEmpty(track.ArtworkUrl))
        {
            try { props.Thumbnail = Windows.Storage.Streams.RandomAccessStreamReference.CreateFromUri(new Uri(track.ArtworkUrl)); } catch { }
        }
        if (Stale()) { StartupLog.Write($"PlayTrack gen={gen} stale before Source set, aborting"); return; }
        item.ApplyDisplayProperties(props);
        Player.Source = item;
        try { Player.PlaybackSession.PlaybackRate = 1.0; } catch { }
        if (Player.Volume <= 0) Player.Volume = 0.8;
        Player.Play();
        StartupLog.Write($"Player.Play called state={Player.PlaybackSession?.PlaybackState} vol={Player.Volume} uriHost={(Uri.TryCreate(uri, UriKind.Absolute, out var u) ? u.Host : "?")}");
        _ = Task.Run(async () =>
        {
            await Task.Delay(1200);
            StartupLog.Write($"Player state after 1.2s: {Player.PlaybackSession?.PlaybackState} pos={Player.PlaybackSession?.Position}");
        });
        TrackChanged?.Invoke(track);
        App.State.StatusMessage = null;
    }

    public async Task NextAsync()
    {
        var r = RustCore.Call<JsonObject>("queue_advance", new JsonObject { ["state"] = RustCore.Detach(App.State.QueueState), ["step"] = 1 });
        if (r?["state"] is JsonObject st) App.State.QueueState = RustCore.Detach(st)!;
        var cur = r?["current"]?.Deserialize<Track>(RustCore.JsonOpts);
        if (cur is not null) await PlayTrackAsync(cur);
        else App.State.StatusMessage = "End of queue.";
    }
    public async Task PreviousAsync()
    {
        var pos = Player.PlaybackSession?.Position.TotalSeconds ?? 0;
        if (pos > 3) { Seek(TimeSpan.Zero); return; } // standard: restart track
        var r = RustCore.Call<JsonObject>("queue_advance", new JsonObject { ["state"] = RustCore.Detach(App.State.QueueState), ["step"] = -1 });
        if (r?["state"] is JsonObject st) App.State.QueueState = RustCore.Detach(st)!;
        var cur = r?["current"]?.Deserialize<Track>(RustCore.JsonOpts);
        if (cur is not null) await PlayTrackAsync(cur);
    }
    private async Task AdvanceAfterEndAsync()
    {
        // repeat-one handled here; repeat-all crossfade-into-itself prevented in Rust queue
        var repeat = App.State.QueueState["repeat"]?.GetValue<string>();
        if (repeat == "One") { Seek(TimeSpan.Zero); Player.Play(); return; }
        if (App.State.Settings.Automix || App.State.Settings.CrossfadeSecs > 0)
        {
            // Lite mode: gapless advance only (crossfade needs a second decoder — old-PC choice).
            if (!App.State.Settings.LiteMode) { /* crossfade plan logged via Rust plan_transition */ }
        }
        await NextAsync();
    }

    public void TogglePlayPause()
    {
        bool wasPlaying = IsPlaying;
        if (wasPlaying) Player.Pause(); else Player.Play();
        PlayStateChanged?.Invoke();
        App.Party.OnLocalTransport(wasPlaying ? "pause" : "play", PositionSecs);
    }
    public void Seek(TimeSpan t)
    {
        try { Player.PlaybackSession.Position = t; } catch { }
        App.Party.OnLocalTransport("seek", t.TotalSeconds);
    }
    public double PositionSecs => Player.PlaybackSession?.Position.TotalSeconds ?? 0;
    public double DurationSecs => Player.PlaybackSession?.NaturalDuration.TotalSeconds ?? Current?.DurationSecs ?? 0;
    public void SetVolume(double v01) { Player.Volume = Math.Clamp(v01, 0, 1); }

    public void StartSleepTimer(TimeSpan duration)
    {
        StopSleepTimer();
        var deadline = DateTime.Now + duration;
        bool fade = App.State.Settings.SleepTimerFade;
        _sleepTimer = new System.Timers.Timer(1000);
        _sleepTimer.Elapsed += (_, _) =>
        {
            var left = deadline - DateTime.Now;
            if (left <= TimeSpan.Zero) { Player.Pause(); StopSleepTimer(); return; }
            if (fade && left.TotalSeconds < 30)
            {
                var g = left.TotalSeconds / 30.0; // mirrors Rust sleep_timer_gain
                _ = App.MainWin?.DispatcherQueue.EnqueueAsync(() => Player.Volume = Math.Clamp(g, 0, 1));
            }
        };
        _sleepTimer.Start();
    }
    public void StopSleepTimer() { _sleepTimer?.Stop(); _sleepTimer?.Dispose(); _sleepTimer = null; }

    public void RecordListen()
    {
        try { RecordListenInner(); }
        catch (Exception ex) { StartupLog.Write($"RecordListen failed {ex.GetType().Name}: {ex.Message}"); }
    }

    private void RecordListenInner()
    {
        if (Current is null || _listenAccum < 1) { _listenAccum = 0; return; }
        var ev = new JsonObject
        {
            ["track_id"] = Current.Id, ["title"] = Current.Title, ["artist"] = Current.Artist,
            ["album"] = Current.Album, ["secs_listened"] = _listenAccum,
            ["timestamp"] = DateTimeOffset.UtcNow.ToUnixTimeSeconds(), ["counted"] = false,
        };
        var r = RustCore.Call<JsonObject>("stats_record", new JsonObject { ["state"] = RustCore.Detach(App.State.StatsState), ["event"] = ev, ["duration"] = Current.DurationSecs });
        if (r?["state"] is JsonObject st) App.State.StatsState = RustCore.Detach(st)!;
        _listenAccum = 0;
    }

    public async Task<List<LyricLine>> GetLyricsAsync(Track track, CancellationToken ct = default)
    {
        // local embedded sidecar .lrc next to file (1.9 "lyrics read from local MP3s" path)
        if (track.Source == "Local")
        {
            var lrcPath = Path.ChangeExtension(track.Id, ".lrc");
            if (System.IO.File.Exists(lrcPath))
                return RustCore.ParseLrc(await System.IO.File.ReadAllTextAsync(lrcPath, ct));
        }
        return await _yt.LyricsAsync(track, ct);
    }
}
