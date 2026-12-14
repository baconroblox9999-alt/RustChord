using BitChordWinUI.Services;
using Microsoft.UI.Xaml.Controls;

namespace BitChordWinUI.Pages;

/// Discord sign-in via WebView2 (official page). The session cookie is
/// DPAPI-sealed to discord-session.dat; Settings' Discord RPC section only
/// enables Rich Presence after this sign-in exists.
public sealed partial class DiscordLoginPage : Page
{
    public DiscordLoginPage()
    {
        InitializeComponent();
        Loaded += async (_, _) =>
        {
            StatusText.Text = SessionStore.TryLoadNamed("discord")
                ? L10n.Get("discord_page_signed")
                : L10n.Get("discord_page_not");
            try
            {
                await Browser.EnsureCoreWebView2Async();
                Browser.Source = new Uri("https://discord.com/login");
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
                .Where(c => c.Domain.Contains("discord.com"))
                .Select(c => $"{c.Name}={c.Value}");
            var header = string.Join("; ", parts);
            if (!header.Contains("token") && !header.Contains("__cf_bm"))
            {
                StatusText.Text = L10n.Get("discord_no_cookie_status");
                return;
            }
            SessionStore.SaveNamed("discord", header);
            App.MainWin?.ShowStatus("Discord: signed in ✓");
            StatusText.Text = L10n.Get("discord_saved_status");
        }
        catch (Exception ex) { StatusText.Text = ex.Message; }
    }

    private async void SignOut_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        try
        {
            if (Browser.CoreWebView2 is not null)
            {
                Browser.CoreWebView2.CookieManager.DeleteAllCookies();
                Browser.Source = new Uri("https://discord.com/login");
            }
            await Task.CompletedTask;
        }
        catch { }
        try { File.Delete(Path.Combine(App.State.DataDir, "discord-session.dat")); } catch { }
        App.State.Settings.DiscordRichPresence = false;
        App.State.Save();
        StatusText.Text = L10n.Get("discord_signed_out_status");
    }
}
