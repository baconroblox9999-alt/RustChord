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
                ? "Đã có phiên đăng nhập (từ lần trước). Đăng nhập lại nếu tài khoản đổi."
                : "Chưa đăng nhập — hãy đăng nhập ở khung bên dưới.";
            try
            {
                await Browser.EnsureCoreWebView2Async();
                Browser.Source = new Uri("https://music.youtube.com");
                Browser.CoreWebView2.NavigationCompleted += (_, _) =>
                    StatusText.Text = SessionStore.HasSession ? "Đã có phiên. Nếu vừa đổi tài khoản, bấm Lưu phiên đăng nhập." : "Đăng nhập xong thì bấm “Lưu phiên đăng nhập”.";
            }
            catch (Exception ex)
            {
                StatusText.Text = $"WebView2 không khởi động được ({ex.Message}). Cần Microsoft Edge WebView2 Runtime (thường có sẵn trên Windows 11).";
            }
        };
    }

    private async void SaveSession_Click(object sender, Microsoft.UI.Xaml.RoutedEventArgs e)
    {
        try
        {
            if (Browser.CoreWebView2 is null) { StatusText.Text = "Trang đăng nhập chưa sẵn sàng."; return; }
            var cookies = await Browser.CoreWebView2.CookieManager.GetCookiesAsync(null);
            var parts = cookies
                .Where(c => c.Domain.Contains("youtube.com") || c.Domain.Contains("google.com"))
                .Select(c => $"{c.Name}={c.Value}");
            var header = string.Join("; ", parts);
            if (!header.Contains("SAPISID="))
            {
                StatusText.Text = "Chưa thấy cookie đăng nhập (SAPISID). Hãy đăng nhập tài khoản Google ở khung dưới rồi bấm Lưu lại.";
                return;
            }
            SessionStore.Save(header);
            App.State.Save();
            App.MainWin?.ShowStatus("YouTube Music: đã đăng nhập ✓");
            StatusText.Text = "✓ Đã lưu phiên (mã hoá DPAPI). Library/Search/Player giờ dùng tài khoản của bạn.";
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
        StatusText.Text = "Đã xoá phiên đăng nhập trên máy này.";
        App.MainWin?.ShowStatus("YouTube Music: đã đăng xuất");
    }
}
