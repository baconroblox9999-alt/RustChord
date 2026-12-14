using BitChordWinUI.Services;
using Microsoft.UI.Xaml.Controls;

namespace BitChordWinUI.Pages;

/// 1.8 desktop sign-in, kept: system WebView2 navigates to YouTube Music,
/// the user signs in with their Google account in the official page, and the
/// resulting cookies become the app session (SAPISIDHASH-signed requests).
/// No password ever touches RustChord code — only the cookie jar, DPAPI-sealed.
public sealed partial class LoginPage : Page
{
    public LoginPage()
    {
        InitializeComponent();
        Loaded += async (_, _) =>
        {
            StatusText.Text = SessionStore.HasSession
                ? L10n.Get("login_already")
                : L10n.Get("login_not_yet");
            try
            {
                await Browser.EnsureCoreWebView2Async();
                Browser.Source = new Uri("https://music.youtube.com");
                Browser.CoreWebView2.NavigationCompleted += (_, _) =>
                    StatusText.Text = SessionStore.HasSession ? L10n.Get("login_after_nav_signed") : L10n.Get("login_after_nav_not");
            }
            catch (Exception ex)
            {
                StatusText.Text = string.Format(L10n.Get("webview2_failed"), ex.Message);
            }
        };
    }

    private async void SaveSession_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        try
        {
            if (Browser.CoreWebView2 is null) { StatusText.Text = L10n.Get("page_not_ready"); return; }
            var cookies = await Browser.CoreWebView2.CookieManager.GetCookiesAsync(null);
            var parts = cookies
                .Where(c => c.Domain.Contains("youtube.com") || c.Domain.Contains("google.com"))
                .Select(c => $"{c.Name}={c.Value}");
            var header = string.Join("; ", parts);
            if (!header.Contains("SAPISID="))
            {
                StatusText.Text = L10n.Get("login_no_cookie");
                return;
            }
            SessionStore.Save(header);
            // Scrape YouTube account avatar + display name for the top-bar account chip.
            try
            {
                var js = "(()=>{const imgs=[...document.querySelectorAll('img')].filter(i=>(i.src||'').includes('ggpht')||(i.src||'').includes('googleusercontent'));const btn=document.querySelector('#avatar,button#image-button,ytmusic-header-renderer');return JSON.stringify({avatar:(imgs[0]&&imgs[0].src)||'',name:(btn&&btn.getAttribute('aria-label'))||''});})()";
                var raw = await Browser.CoreWebView2.ExecuteScriptAsync(js);
                var node = System.Text.Json.Nodes.JsonNode.Parse(raw)?.GetValue<string>();
                var info = System.Text.Json.Nodes.JsonNode.Parse(node ?? "{}")?.AsObject();
                var avatar = info?["avatar"]?.GetValue<string>() ?? "";
                var name = info?["name"]?.GetValue<string>() ?? "";
                if (!string.IsNullOrEmpty(avatar)) App.State.Settings.GoogleAvatarUrl = avatar;
                if (!string.IsNullOrEmpty(name)) App.State.Settings.GoogleAccountName = name;
                StartupLog.Write($"YT account scraped avatarLen={avatar.Length} name={name}");
            }
            catch (Exception ex) { StartupLog.Write($"YT avatar scrape failed: {ex.Message}"); }
            App.State.Save();
            App.MainWin?.ApplyAccountLabel();
            App.MainWin?.ShowStatus(L10n.Get("yt_status_signed"));
            StatusText.Text = L10n.Get("login_saved_status");
        }
        catch (Exception ex) { StatusText.Text = ex.Message; }
    }

    private void Reload_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        try { Browser.Source = new Uri("https://music.youtube.com"); } catch (Exception ex) { StatusText.Text = ex.Message; }
    }

    private async void SignOut_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        SessionStore.Clear();
        App.State.Settings.GoogleAvatarUrl = "";
        App.State.Settings.GoogleAccountName = "";
        App.State.Save();
        App.MainWin?.ApplyAccountLabel();
        try
        {
            if (Browser.CoreWebView2 is not null)
            {
                Browser.CoreWebView2.CookieManager.DeleteAllCookies();
                Browser.Source = new Uri("https://music.youtube.com");
            }
            await Task.CompletedTask;
        }
        catch { }
        StatusText.Text = L10n.Get("signed_out_status");
        App.MainWin?.ShowStatus(L10n.Get("yt_status_signed_out"));
    }
}
