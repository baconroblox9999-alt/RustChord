import { getBridge } from './bridge';

interface TauriGlobal {
  core: { invoke: (cmd: string, args?: Record<string, unknown>) => Promise<never> };
  event: {
    listen: (
      event: string,
      handler: (e: { payload: Record<string, unknown> }) => void,
    ) => Promise<() => void>;
  };
}

function tauriGlobal(): TauriGlobal | null {
  if (typeof window === 'undefined') return null;
  const t = (window as unknown as { __TAURI__?: TauriGlobal }).__TAURI__;
  return typeof t?.core?.invoke === 'function' && typeof t?.event?.listen === 'function' ? t : null;
}

function toBase64(bytes: Uint8Array): string {
  let binary = '';
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
}

function fromBase64(b64: string): Uint8Array {
  return Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
}

interface BridgeParams {
  url: string;
  method: 'GET' | 'POST' | 'HEAD';
  headers: Record<string, string>;
  body?: string;
  bodyEncoding?: 'text' | 'base64';
  auth: boolean;
}

async function buildParams(input: string, init: RequestInit): Promise<BridgeParams> {
  const headers: Record<string, string> = {};
  new Headers(init.headers).forEach((value, key) => {
    headers[key] = value;
  });
  // PoTokens are bound to the browser that minted them (BotGuard snapshot
  // signals include the UA); proxy requests must carry this WebView's UA,
  // not the Rust client's default, or SABR answers with context-only parts.
  if (!Object.keys(headers).some((k) => k.toLowerCase() === 'user-agent')) {
    headers['User-Agent'] = navigator.userAgent;
  }
  let body: string | undefined;
  let bodyEncoding: 'text' | 'base64' | undefined;
  if (typeof init.body === 'string') {
    body = init.body;
    bodyEncoding = 'text';
  } else if (init.body instanceof ArrayBuffer) {
    body = toBase64(new Uint8Array(init.body));
    bodyEncoding = 'base64';
  } else if (init.body != null && ArrayBuffer.isView(init.body)) {
    body = toBase64(
      new Uint8Array(init.body.buffer, init.body.byteOffset, init.body.byteLength),
    );
    bodyEncoding = 'base64';
  } else if (init.body != null) {
    body = await new Response(init.body as BodyInit).text().catch(() => undefined);
    bodyEncoding = 'text';
  }
  const rawMethod = (init.method ?? 'GET').toUpperCase();
  const method: 'GET' | 'POST' | 'HEAD' = rawMethod === 'POST' || rawMethod === 'HEAD' ? rawMethod : 'GET';
  return {
    url: input,
    method: method === 'POST' || method === 'HEAD' ? method : 'GET',
    headers,
    ...(body !== undefined && { body, bodyEncoding }),
    auth: false,
  };
}

/**
 * fetch() through the Rust bridge.
 *
 * Direct cross-origin fetch from the tauri.localhost origin is CORS-blocked
 * (YouTube and the party server send no ACAO for it), while the Electron
 * build's custom protocol origin was allowed. In Tauri the body streams:
 * `bridge_stream_start` returns once headers arrive and `bridge-stream-chunk`
 * events carry the bytes, because SABR/UMP media responses stay open and a
 * buffered read would hang. Falls back to plain fetch (web/extension) or the
 * buffered bridge call when streaming is unavailable.
 */
async function waitForBridge(timeoutMs = 4000) {
  const start = Date.now();
  while (!getBridge() && Date.now() - start < timeoutMs) {
    await new Promise((r) => setTimeout(r, 100));
  }
  return getBridge();
}

export async function bridgeFetch(input: string, init: RequestInit = {}): Promise<Response> {
  const tauri = tauriGlobal();
  if (!tauri) return fetch(input, init);
  // Playback can start (resumed session) before extension detection lands;
  // a real fetch from this origin is CORS-blocked, so wait for the bridge.
  const bridge = getBridge() ?? (await waitForBridge());
  if (!bridge) return fetch(input, init);
  const params = await buildParams(input, init);
  try {
    return await streamViaBridge(tauri, params, init.signal ?? undefined);
  } catch {
    const response = await bridge.call('yt.fetch', params);
    const payload =
      response.bodyEncoding === 'base64'
        ? (fromBase64(response.body) as unknown as BodyInit)
        : response.body;
    return new Response(response.status === 204 || response.status === 304 ? null : payload, {
      status: response.status,
      headers: response.headers,
    });
  }
}

async function streamViaBridge(
  tauri: TauriGlobal,
  params: BridgeParams,
  signal?: AbortSignal,
): Promise<Response> {
  const streamId = crypto.randomUUID();
  const queue: Uint8Array[] = [];
  let waiter: (() => void) | null = null;
  let ended = false;
  let failure: string | null = null;
  const wake = () => {
    waiter?.();
    waiter = null;
  };
  const unlisten = await tauri.event.listen('bridge-stream-chunk', (e) => {
    const p = e.payload;
    if (p.streamId !== streamId) return;
    if (typeof p.data === 'string') queue.push(fromBase64(p.data));
    if (p.done === true) ended = true;
    if (typeof p.error === 'string') {
      failure = p.error;
      ended = true;
    }
    wake();
  });
  const abort = () => {
    tauri.core
      .invoke('bridge_stream_abort', { streamId })
      .catch(() => undefined);
  };
  signal?.addEventListener('abort', abort, { once: true });
  let meta: { status: number; headers: Record<string, string> };
  try {
    meta = (await tauri.core.invoke('bridge_stream_start', {
      streamId,
      params,
    })) as unknown as { status: number; headers: Record<string, string> };
  } catch (err) {
    try { unlisten(); } catch { /* already gone */ }
    throw err;
  }
  const nullBody = meta.status === 204 || meta.status === 304;
  if (nullBody) {
    abort();
    try { unlisten(); } catch { /* already gone */ }
    return new Response(null, { status: meta.status, headers: meta.headers });
  }
  const stream = new ReadableStream<Uint8Array>({
    async pull(controller) {
      for (;;) {
        const next = queue.shift();
        if (next) {
          controller.enqueue(next);
          return;
        }
        if (failure) {
          controller.error(new Error(failure));
          return;
        }
        if (ended) {
          controller.close();
          return;
        }
        await new Promise<void>((resolve) => {
          waiter = resolve;
        });
      }
    },
    cancel() {
      abort();
      try { unlisten(); } catch { /* already gone */ }
    },
  });
  return new Response(stream, { status: meta.status, headers: meta.headers });
}
