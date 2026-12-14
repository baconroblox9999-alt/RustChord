using System.Runtime.InteropServices;
using System.Text;

namespace BitChordWinUI.Services;

/// YouTube Music session cookie storage, encrypted at rest with DPAPI
/// (same user/machine scope — 1.10.1 privacy hardening: credentials are
/// encrypted, excluded from backups, and redacted from logs).
public static partial class SessionStore
{
    private static string SessionFilePath => Path.Combine(App.State.DataDir, "session.dat");

    [StructLayout(LayoutKind.Sequential)]
    private struct DataBlob { public int CbData; public IntPtr PbData; }

    [LibraryImport("crypt32.dll", SetLastError = true, StringMarshalling = StringMarshalling.Utf16)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool CryptProtectData(ref DataBlob pDataIn, string? szDataDescr, IntPtr pOptionalEntropy, IntPtr pvReserved, IntPtr pPromptStruct, uint dwFlags, out DataBlob pDataOut);

    [LibraryImport("crypt32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool CryptUnprotectData(ref DataBlob pDataIn, IntPtr ppszDataDescr, IntPtr pOptionalEntropy, IntPtr pvReserved, IntPtr pPromptStruct, uint dwFlags, out DataBlob pDataOut);

    [LibraryImport("kernel32.dll")]
    private static partial IntPtr LocalFree(IntPtr hMem);

    private const uint CRYPTPROTECT_UI_FORBIDDEN = 0x1;

    public static void Save(string cookieHeader)
    {
        Directory.CreateDirectory(App.State.DataDir);
        var bytes = Encoding.UTF8.GetBytes(cookieHeader);
        var blob = new DataBlob { CbData = bytes.Length, PbData = Marshal.AllocHGlobal(bytes.Length) };
        try
        {
            Marshal.Copy(bytes, 0, blob.PbData, bytes.Length);
            if (!CryptProtectData(ref blob, "RustChord-session", IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, CRYPTPROTECT_UI_FORBIDDEN, out var outBlob))
                throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error(), "DPAPI protect failed");
            try
            {
                var enc = new byte[outBlob.CbData];
                Marshal.Copy(outBlob.PbData, enc, 0, enc.Length);
                File2Write(enc);
            }
            finally { LocalFree(outBlob.PbData); }
        }
        finally { Marshal.FreeHGlobal(blob.PbData); }
        InnertubeService.SharedCookie = cookieHeader;
        SenseCookie(cookieHeader);
    }

    private static void File2Write(byte[] enc) => System.IO.File.WriteAllBytes(SessionFilePath, enc);
    private static void SenseCookie(string c)
    {
        if (c.Contains("SAPISID=")) App.State.Credentials["SAPISID"] = "present";
        foreach (var part in c.Split(';'))
        {
            var kv = part.Trim().Split('=', 2);
            if (kv.Length == 2 && kv[1].Length > 8) App.State.Credentials[kv[0]] = kv[1];
        }
    }

    public static bool TryLoad()
    {
        try
        {
            if (!File.Exists(SessionFilePath)) return false;
            var enc = FileRead();
            var blob = new DataBlob { CbData = enc.Length, PbData = Marshal.AllocHGlobal(enc.Length) };
            try
            {
                Marshal.Copy(enc, 0, blob.PbData, enc.Length);
                if (!CryptUnprotectData(ref blob, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, CRYPTPROTECT_UI_FORBIDDEN, out var outBlob))
                    return false;
                try
                {
                    var bytes = new byte[outBlob.CbData];
                    Marshal.Copy(outBlob.PbData, bytes, 0, bytes.Length);
                    var cookie = Encoding.UTF8.GetString(bytes);
                    InnertubeService.SharedCookie = cookie;
                    SenseCookie(cookie);
                    return true;
                }
                finally { LocalFree(outBlob.PbData); }
            }
            finally { Marshal.FreeHGlobal(blob.PbData); }
        }
        catch { return false; }
    }

    private static byte[] FileRead() => System.IO.File.ReadAllBytes(SessionFilePath);

    public static void Clear()
    {
        try { if (File.Exists(SessionFilePath)) { File.Delete(SessionFilePath); } } catch { /* ignore */ }
        InnertubeService.SharedCookie = null;
        App.State.Credentials.Clear();
    }

    public static bool HasSession => !string.IsNullOrEmpty(InnertubeService.SharedCookie);

    public static void SaveNamed(string name, string cookieHeader)
    {
        Directory.CreateDirectory(App.State.DataDir);
        var bytes = Encoding.UTF8.GetBytes(cookieHeader);
        var blob = new DataBlob { CbData = bytes.Length, PbData = Marshal.AllocHGlobal(bytes.Length) };
        try
        {
            Marshal.Copy(bytes, 0, blob.PbData, bytes.Length);
            if (!CryptProtectData(ref blob, "RustChord-" + name, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, CRYPTPROTECT_UI_FORBIDDEN, out var outBlob))
                throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error(), "DPAPI protect failed");
            try
            {
                var enc = new byte[outBlob.CbData];
                Marshal.Copy(outBlob.PbData, enc, 0, enc.Length);
                File.WriteAllBytes(Path.Combine(App.State.DataDir, name + "-session.dat"), enc);
            }
            finally { LocalFree(outBlob.PbData); }
        }
        finally { Marshal.FreeHGlobal(blob.PbData); }
    }

    public static bool TryLoadNamed(string name)
    {
        try
        {
            var path = Path.Combine(App.State.DataDir, name + "-session.dat");
            if (!File.Exists(path)) return false;
            var enc = File.ReadAllBytes(path);
            var blob = new DataBlob { CbData = enc.Length, PbData = Marshal.AllocHGlobal(enc.Length) };
            try
            {
                Marshal.Copy(enc, 0, blob.PbData, enc.Length);
                if (!CryptUnprotectData(ref blob, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, CRYPTPROTECT_UI_FORBIDDEN, out var outBlob))
                    return false;
                try { var b = new byte[outBlob.CbData]; Marshal.Copy(outBlob.PbData, b, 0, b.Length); return Encoding.UTF8.GetString(b).Length > 0; }
                finally { LocalFree(outBlob.PbData); }
            }
            finally { Marshal.FreeHGlobal(blob.PbData); }
        }
        catch { return false; }
    }
}
