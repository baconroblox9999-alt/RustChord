// RustChord Tauri init script: provides window.bitchordDesktop (the surface
// desktop/src/preload.ts exposes under Electron) on top of Tauri invoke(),
// and relays bitchord-bridge window messages to the Rust bridge_call command.
(() => {
  const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args || {});
  const bytes = (u8) => (u8 ? Array.from(u8) : []);
  window.bitchordDesktop = {
    platform: 'win32',
    settings: {
      get: () => invoke('desktop_settings_get'),
      set: (change) => invoke('desktop_settings_set', { change }),
    },
    paths: { root: () => invoke('paths_root') },
    downloads: {
      save: (name, extension, b) => invoke('downloads_save', { name, extension, bytes: bytes(b) }),
      saveLyrics: (name, extension, content) => invoke('downloads_save_lyrics', { name, extension, content }),
      readLyrics: (path) => invoke('downloads_read_lyrics', { path }),
      saveAnimatedArt: (name, extension, b) => invoke('downloads_save_animated_art', { name, extension, bytes: bytes(b) }),
      findAnimatedArt: (query) => invoke('downloads_find_animated_art', { query }),
      exists: (path) => invoke('downloads_exists', { path }),
      list: () => invoke('downloads_list'),
      remove: (path) => invoke('downloads_remove', { path }),
      reveal: (path) => invoke('downloads_reveal', { path: path || null }),
    },
    config: {
      get: () => invoke('config_get'),
      set: (patch) => invoke('config_set', { patch }),
    },
    playback: {
      get: () => invoke('playback_get'),
      set: (state) => invoke('playback_set', { state }),
      saveNow: (state) => { invoke('playback_save_now', { state }).catch(() => {}); },
      updateThumbar: (state) => { invoke('tray_update', { state }).catch(() => {}); },
      onThumbarAction: (cb) => {
        let un = null;
        window.__TAURI__.event.listen('thumbar-action', (e) => cb(e.payload)).then((u) => { un = u; });
        return () => { if (un) un(); };
      },
      updateTray: (state) => { invoke('tray_update', { state }).catch(() => {}); },
      onTrayAction: (cb) => {
        let un = null;
        window.__TAURI__.event.listen('tray-action', (e) => cb(e.payload)).then((u) => { un = u; });
        return () => { if (un) un(); };
      },
      onTrayRpc: () => () => {},
      sendTrayRpcResult: () => {},
    },
    // windowControls intentionally omitted: the Tauri window keeps its
    // native title bar, so the page must not draw a second set of
    // minimize/maximize/close buttons (WindowControls renders null then).
    window: {
      state: () => invoke('win_state'),
      setFullScreen: (on) => invoke('win_fullscreen', { on }),
      onStateChange: (cb) => {
        let un = null;
        window.__TAURI__.event.listen('window-state', (e) => cb(e.payload)).then((u) => { un = u; });
        return () => { if (un) un(); };
      },
    },
    openExternal: (url) => { invoke('open_external', { url }).catch(() => {}); },
    // Scrobbling (Last.fm / ListenBrainz / Resonance) in the Rust backend.
    scrobbling: {
      snapshot: () => invoke('scrobble_snapshot'),
      set: (change) => invoke('scrobble_set', { change }),
      connectLastfm: () => invoke('scrobble_connect_lastfm'),
      cancelLastfm: () => invoke('scrobble_cancel_lastfm'),
      connectListenBrainz: (token) => invoke('scrobble_connect_listenbrainz', { token }),
      connectResonance: (details) => invoke('scrobble_connect_resonance', { details }),
      disconnect: (service) => invoke('scrobble_disconnect', { service }),
      nowPlaying: (track, positionSec) => {
        invoke('scrobble_now_playing', { track, positionSec }).catch(() => {});
      },
      listen: (play) => {
        invoke('scrobble_listen', { play }).catch(() => {});
      },
      onChange: (cb) => {
        let un = null;
        window.__TAURI__.event.listen('scrobble-event', (e) => cb(e.payload)).then((u) => { un = u; });
        return () => { if (un) un(); };
      },
    },
    // Bit-Perfect (WASAPI Exclusive) in the Rust backend.
    exclusiveAudio: {
      supported: () => invoke('exclusive_supported'),
      capabilities: () => invoke('exclusive_capabilities'),
      listDevices: () => invoke('exclusive_list_devices'),
      state: () => invoke('exclusive_state'),
      start: (options) =>
        invoke('exclusive_start', {
          options: {
            ...options,
            bytes: options && options.bytes ? Array.from(options.bytes) : undefined,
          },
        }),
      pause: () => invoke('exclusive_pause'),
      resume: () => invoke('exclusive_resume'),
      seek: (sec) => invoke('exclusive_seek', { sec }),
      stop: () => invoke('exclusive_stop'),
      onStateChange: (cb) => {
        let last = '';
        const iv = setInterval(async () => {
          try {
            const s = await invoke('exclusive_state');
            const k = JSON.stringify(s);
            if (k !== last) {
              last = k;
              cb(s);
            }
          } catch {}
        }, 400);
        return () => clearInterval(iv);
      },
    },
  };
  // Google sign-in: the page's "Continue with Google" is an <a target=_blank>
  // (and an AddSession window.open). In Tauri those would open an external
  // browser whose cookies the app can never harvest, so route them to the
  // in-app YouTube login window, which polls for the session cookie and
  // pushes yt.authState back through the bridge event channel.
  const isGoogleSignIn = (u) => typeof u === 'string' && u.includes('accounts.google.com');
  const origOpen = window.open.bind(window);
  window.open = (url, target, features) => {
    if (isGoogleSignIn(url)) {
      invoke('yt_signin_window').catch(() => {});
      return null;
    }
    if (typeof url === 'string' && /^https?:\/\//.test(url)) {
      invoke('open_external', { url }).catch(() => {});
      return null;
    }
    return origOpen(url, target, features);
  };
  document.addEventListener('click', (e) => {
    const a = e.target && e.target.closest ? e.target.closest('a[href]') : null;
    if (a && isGoogleSignIn(a.getAttribute('href') || '')) {
      e.preventDefault();
      invoke('yt_signin_window').catch(() => {});
    }
  }, true);
  window.addEventListener('message', (event) => {
    if (event.source !== window) return;
    const d = event.data;
    if (!d || d.channel !== 'bitchord-bridge' || d.direction !== 'to-extension') return;
    invoke('bridge_call', { request: d })
      .then((response) => { if (response) window.postMessage(response, location.origin); })
      .catch((err) => window.postMessage(
        { channel: 'bitchord-bridge', protocol: 1, direction: 'to-page', id: d.id, ok: false, error: { code: 'internal', message: String(err) } },
        location.origin));
  });
  window.__TAURI__.event.listen('bridge-event', (e) => {
    window.postMessage({ channel: 'bitchord-bridge', direction: 'event', payload: e.payload }, location.origin);
  }).catch(() => {});
})();
