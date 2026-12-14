using BitChordWinUI.Services;
using Microsoft.UI.Xaml.Controls;

namespace BitChordWinUI.Pages;

/// Last.fm login via WebView2 (official page). The resulting session cookie
/// is DPAPI-sealed to lastfm-session.dat so the app can talk to Last.fm /
/// FM Bot flows. Independent from the YouTube Music session: neither login
/// blocks the other, and guest playback never depends on either.
public sealed partial class LastFmLoginPage : Page
{
    public LastFmLoginPage()
    {
        InitializeComponent();
        Loaded += async (_, _) =>
        {
            StatusText.Text = SessionStore.TryLoadNamed("lastfm")
                ? L10n.Get("lastfm_already")
                : L10n.Get("lastfm_not_yet");
            try
            {
                await Browser.EnsureCoreWebView2Async();
                Browser.Source = new Uri("https://www.last.fm/login");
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
                .Where(c => c.Domain.Contains("last.fm"))
                .Select(c => $"{c.Name}={c.Value}");
            var header = string.Join("; ", parts);
            if (!header.Contains("session") && !header.Contains("lastfm") && !header.Contains("dwf_"))
            {
                StatusText.Text = L10n.Get("lastfm_no_cookie");
                return;
            }
            SessionStore.SaveNamed("lastfm", header);
            App.MainWin?.ShowStatus(L10n.Get("lastfm_status_signed"));
            StatusText.Text = L10n.Get("lastfm_saved_status");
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
                Browser.Source = new Uri("https://www.last.fm/login");
            }
            await Task.CompletedTask;
        }
        catch { }
        try { File.Delete(Path.Combine(App.State.DataDir, "lastfm-session.dat")); } catch { }
        StatusText.Text = L10n.Get("signed_out_status");
    }
}
