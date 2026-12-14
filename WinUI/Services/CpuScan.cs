using System.Diagnostics;
using Microsoft.Win32;

namespace BitChordWinUI.Services;

public sealed record CpuScanResult(string Name, int Cores, long OpsPerSecond, bool Weak, string Reason);

/// CPU capability scan: model-name heuristics (built-in table, refreshed
/// from the repo's data/cpu-tiers.json when online) + a short arithmetic
/// benchmark. Weak CPUs default Lite Mode ON; strong CPUs default it OFF
/// (Mica + animations then stay enabled). Runs in ~300 ms.
public static class CpuScanService
{
    private static readonly string[] BuiltinWeak =
    {
        "i3-2", "i5-2", "i7-2", "i3-3", "i5-3", "i7-3", "i3-4", "i5-4",
        "Pentium", "Celeron", "Atom", "FX-", "A4-", "A6-", "A8-", "A10-",
        "Core 2", "Xeon E3-12", "2140", "2320",
    };

    public static string CpuName()
    {
        try
        {
            using var key = Registry.LocalMachine.OpenSubKey(@"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
            return key?.GetValue("ProcessorNameString")?.ToString()?.Trim() ?? "Unknown CPU";
        }
        catch { return "Unknown CPU"; }
    }

    public static async Task<CpuScanResult> ScanAsync()
    {
        var name = CpuName();
        var weakPatterns = await LoadWeakPatternsAsync();
        var (ops, _) = await Task.Run(() =>
        {
            // 300 ms arithmetic loop (integer + float mix, dependency chain anti-optimised).
            double acc = 0.0;
            long n = 0;
            var sw = Stopwatch.StartNew();
            while (sw.ElapsedMilliseconds < 300)
            {
                for (int i = 0; i < 100_000; i++)
                {
                    acc += Math.Sin(acc + i * 0.000001) * 1.0000001 + i;
                    n++;
                }
            }
            return (n * 1000 / Math.Max(1, sw.ElapsedMilliseconds), acc);
        });

        bool weakModel = weakPatterns.Any(p => name.Contains(p, StringComparison.OrdinalIgnoreCase));
        bool lowOps = ops < 25_000_000; // calibrated: i5-2320 lands well under modern CPUs here
        bool weak = weakModel || lowOps;
        var reason = weakModel ? "known weak/old CPU model"
            : lowOps ? $"benchmark {ops / 1_000_000}M ops/s below threshold"
            : $"benchmark {ops / 1_000_000}M ops/s is enough";
        StartupLog.Write($"CpuScan name={name} cores={Environment.ProcessorCount} ops={ops} weak={weak} ({reason})");
        return new CpuScanResult(name, Environment.ProcessorCount, ops, weak, reason);
    }

    private static async Task<string[]> LoadWeakPatternsAsync()
    {
        try
        {
            using var http = new HttpClient { Timeout = TimeSpan.FromSeconds(3) };
            var json = await http.GetStringAsync("https://raw.githubusercontent.com/baconroblox9999-alt/RustChord/main/RustCore/data/cpu-tiers.json");
            var node = System.Text.Json.Nodes.JsonNode.Parse(json);
            var arr = node?["weak_patterns"]?.AsArray();
            if (arr is { Count: > 0 })
                return arr.Select(a => a!.GetValue<string>()).ToArray();
        }
        catch { /* offline -> built-in table */ }
        return BuiltinWeak;
    }

    public static async Task<bool> ApplyFirstRunDefaultAsync()
    {
        var r = await ScanAsync();
        // Weak -> Lite ON (already default). Strong -> Lite OFF so Mica/animations run.
        if (!r.Weak) App.State.Settings.LiteMode = false;
        else App.State.Settings.LiteMode = true;
        return r.Weak;
    }
}
