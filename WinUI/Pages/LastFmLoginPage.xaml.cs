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
                ? "Đã có phiên Last.fm từ lần trước."
                : "Chưa đăng nhập Last.fm — hãy đăng nhập ở khung bên dưới.";
            try
            {
                await Browser.EnsureCoreWebView2Async();
                Browser.Source = new Uri("https://www.last.fm/login");
            }
            catch (Exception ex)
            {
                StatusText.Text = $"WebView2 không khởi động được ({ex.Message}). Cần Microsoft Edge WebView2 Runtime.";
            }
        };
    }

    private async void SaveSession_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        try
        {
            if (Browser.CoreWebView2 is null) { StatusText.Text = "Trang chưa sẵn sàng."; return; }
            var cookies = await Browser.CoreWebView2.CookieManager.GetCookiesAsync(null);
            var parts = cookies
                .Where(c => c.Domain.Contains("last.fm"))
                .Select(c => $"{c.Name}={c.Value}");
            var header = string.Join("; ", parts);
            if (!header.Contains("session") && !header.Contains("lastfm") && !header.Contains("dwf_"))
            {
                StatusText.Text = "Chưa thấy cookie đăng nhập Last.fm. Hãy đăng nhập xong rồi bấm Lưu lại.";
                return;
            }
            SessionStore.SaveNamed("lastfm", header);
            App.MainWin?.ShowStatus("Last.fm: đã đăng nhập ✓");
            StatusText.Text = "✓ Đã lưu phiên Last.fm (mã hoá DPAPI). FM Bot/Discord sẽ nhận scrobble qua tài khoản này.";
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
        StatusText.Text = "Đã xoá phiên Last.fm trên máy này.";
    }
}
