using System.Globalization;
using System.Text.Json.Nodes;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace BitChordWinUI.Services;

/// Lightweight localization (no resw/PRI dependency): Strings/langs.json
/// ships next to the exe, keyed by language code. The English table doubles
/// as the source-string map — ApplyTree rewrites any TextBlock/ToolTip whose
/// current text exactly matches an English UI string. Guest-safe: this runs
/// entirely offline and never blocks startup (missing file = English).
public static class L10n
{
    private static readonly Dictionary<string, Dictionary<string, string>> Dicts = new();
    private static readonly Dictionary<string, string> EnToKey = new();
    private static bool _loaded;

    public static string Current { get; private set; } = "en";
    public static event Action? Changed;

    public static void SetLanguage(string? tag)
    {
        Current = Resolve(tag);
        Changed?.Invoke();
    }

    public static string Resolve(string? tag)
    {
        EnsureLoaded();
        var want = (tag ?? "").Trim();
        if (string.IsNullOrEmpty(want) || want == "auto")
            want = CultureInfo.CurrentUICulture.Name;
        if (Dicts.ContainsKey(want)) return want;
        var lang = want.Split('-')[0];
        // Chinese variants: zh-HK/zh-TW -> Traditional, zh-CN -> Simplified
        if (lang == "zh" && (want.Contains("HK") || want.Contains("TW") || want.Contains("Hant"))) return Dicts.ContainsKey("zh-Hant") ? "zh-Hant" : "en";
        if (lang == "zh") return Dicts.ContainsKey("zh-Hans") ? "zh-Hans" : "en";
        if (lang == "pt") return Dicts.ContainsKey("pt-BR") ? "pt-BR" : "en";
        var byLang = Dicts.Keys.FirstOrDefault(k => k.StartsWith(lang + "-", StringComparison.OrdinalIgnoreCase) || k.Equals(lang, StringComparison.OrdinalIgnoreCase));
        return byLang ?? "en";
    }

    private static void EnsureLoaded()
    {
        if (_loaded) return;
        _loaded = true;
        try
        {
            var path = Path.Combine(AppContext.BaseDirectory, "Strings", "langs.json");
            if (!File.Exists(path)) return;
            var root = JsonNode.Parse(File.ReadAllText(path))?.AsObject();
            if (root is null) return;
            foreach (var (lang, node) in root)
            {
                var d = new Dictionary<string, string>();
                if (node?.AsObject() is { } obj)
                    foreach (var (k, v) in obj) d[k] = v?.GetValue<string>() ?? k;
                Dicts[lang] = d;
            }
            if (Dicts.TryGetValue("en", out var en))
                foreach (var (k, v) in en) EnToKey[v] = k;
        }
        catch { /* fall back to English source strings */ }
    }

    public static string Get(string key)
    {
        EnsureLoaded();
        if (Dicts.TryGetValue(Current, out var d) && d.TryGetValue(key, out var v)) return v;
        if (Dicts.TryGetValue("en", out var en) && en.TryGetValue(key, out var ev)) return ev;
        return key;
    }

    private static int _localizedCount;

    private static string LocalizeText(string text)
    {
        if (Current == "en") return text;
        if (EnToKey.TryGetValue(text, out var key)) { _localizedCount++; StartupLog.Write($"L10n '{text}' -> '{Get(key)}'"); return Get(key); }
        return text;
    }

    public static void ApplyTree(DependencyObject? root)
    {
        if (root is null) return;
        int before = _localizedCount;
        try { ApplyNode(root); } catch (Exception ex) { StartupLog.Write($"L10n ApplyTree failed: {ex.Message}"); }
        StartupLog.Write($"L10n ApplyTree lang={Current} localized={_localizedCount - before} enKeys={EnToKey.Count}");
    }

    private static void ApplyNode(DependencyObject node)
    {
        if (node is TextBlock tb && !string.IsNullOrEmpty(tb.Text))
            tb.Text = LocalizeText(tb.Text);
        else if (node is AutoSuggestBox asb && !string.IsNullOrEmpty(asb.PlaceholderText))
            asb.PlaceholderText = LocalizeText(asb.PlaceholderText);
        else if (node is TextBox txb && !string.IsNullOrEmpty(txBPlaceholder(txBPlaceholderText(txb))))
            txb.PlaceholderText = LocalizeText(txBPlaceholderText(txb));

        var tip = ToolTipService.GetToolTip(node) as string;
        if (!string.IsNullOrEmpty(tip)) ToolTipService.SetToolTip(node, LocalizeText(tip));

        int n = ChildCount(node);
        for (int i = 0; i < n; i++) ApplyNode(VisualTreeHelper.GetChild(node, i));
    }

    private static int ChildCount(DependencyObject node)
    {
        // WinUI3's VisualTreeHelper surface differs by SDK version; probe both names.
        try
        {
            var m = typeof(VisualTreeHelper).GetMethod("GetChildCount") ?? typeof(VisualTreeHelper).GetMethod("GetChildrenCount");
            if (m is not null) return (int)(m.Invoke(null, new object[] { node }) ?? 0);
        }
        catch { }
        return 0;
    }

    private static string txBPlaceholderText(TextBox t) => t.PlaceholderText ?? "";
    private static string txBPlaceholder(string s) => s;
}
