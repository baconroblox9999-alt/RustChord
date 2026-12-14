using Microsoft.UI.Dispatching;

namespace BitChordWinUI.Services;

/// DispatcherQueue has TryEnqueue only; this adds the EnqueueAsync the app uses.
public static class DispatcherQueueExtensions
{
    public static Task EnqueueAsync(this DispatcherQueue q, Action action)
    {
        var tcs = new TaskCompletionSource();
        if (!q.TryEnqueue(() =>
        {
            try { action(); tcs.TrySetResult(); }
            catch (Exception ex) { tcs.TrySetException(ex); }
        })) tcs.TrySetCanceled();
        return tcs.Task;
    }

    public static Task EnqueueAsync(this DispatcherQueue q, Func<Task> func)
    {
        var tcs = new TaskCompletionSource();
        if (!q.TryEnqueue(async () =>
        {
            try { await func(); tcs.TrySetResult(); }
            catch (Exception ex) { tcs.TrySetException(ex); }
        })) tcs.TrySetCanceled();
        return tcs.Task;
    }
}
