namespace BitChordWinUI.Services;

public static class StartupLog
{
    public static void Write(string step)
    {
        try { File.AppendAllText(Path.Combine(AppContext.BaseDirectory, "rustchord-startup.log"), $"{DateTimeOffset.Now:HH:mm:ss.fff} {step}\n"); }
        catch { }
    }
}
