# RustChord

![BitChord banner — original artwork by kushagrasinghx](https://raw.githubusercontent.com/kushagrasinghx/BitChord/main/Banner.png)

**RustChord is a BitChord clone built with Rust** — a Tauri (WebView2) shell
with a full Rust backend for Windows. The original app is
[BitChord](https://github.com/kushagrasinghx/BitChord) by
**kushagrasinghx**; the desktop web UI comes from the official PC app
([TeamBitChord/BitChord-PC](https://github.com/TeamBitChord/BitChord-PC),
GPL-3.0), and everything the Electron main process used to do — the bridge,
HTTP proxying, downloads, sessions, Spotify, LAN Connect, tray — is
reimplemented in Rust in `src-tauri`.

> 1.11.0 is a full rebuild: the previous WinUI 3 + C# shell was replaced by
> Tauri, which is lighter on old hardware and shares one UI with the
> official PC app. Now with Rust.

![Home](docs/shots/screenshots-home.png)

![Search](docs/shots/screenshots-search.png)

## Features

- Search, browse and play YouTube Music: Home, New, artists, albums,
  playlists and your library (guest mode works without signing in)
- Sign in with your Google account (in-app YouTube login window; the
  session is stored DPAPI-encrypted)
- **Bit-Perfect output** — WASAPI Exclusive at the source's own sample
  rate/bit depth, no resampling or mixing, for lossless tracks to your
  DAC or headphones (USB-C/USB-A DACs included); falls back to shared
  output automatically when no eligible device is available
- Equal-power crossfade and Automix (beat/tempo-aware transitions)
- Karaoke (vocal slider), word-by-word synced lyrics, animated artwork
  and full-screen music videos, artist signatures/backdrops
- Offline downloads with embedded tags, lyrics and artwork
- Sleep timer, version switching, Lossless/Hi-Res/Dolby quality badges
- **Spotify** integration - sign in with Spotify in an in-app window
  and get a Spotify Home, Search, album and artist pages (Spotify-only
  when that is your only account; YouTube Music stays primary with
  Spotify shelves as a supplement when both are signed in). Playback
  resolves Spotify tracks to playable YouTube Music matches
- **Account menu** - click your Google or Spotify account chip for
  **Disconnect from BitChord** (keeps the saved session for quick
  reconnect) or **Sign Out** (fully removes the saved session, profile
  and cookies for that service)
- **Listen Together** — host or join a party and jam in sync with
  friends, on PC or phone (raw codes and invite links both accepted)
- **BitChord Connect** — find phones running BitChord on your network
  (mDNS `_bitchord._tcp`, P-256 pairing with six-digit codes) and hand
  playback back and forth
- System tray menu + close-to-tray, Windows taskbar thumbnail controls,
  keyboard shortcuts and media keys, resume where you left off
- Light and dark themes (dark by default), Apple Music-inspired design

## Performance (measured on an old i5-2320 test PC)

Both apps idle on the Home page, Task Manager grouped memory
(private working set, including child processes):

|  | RustChord 1.11.0 (Tauri/Rust) | BitChord PC 1.11.0 (Electron, official) |
|---|---|---|
| Processes | 1 main + WebView2 children | 7 Electron processes |
| Total memory (Task Manager) | ~161 MB | ~176 MB |
| Main process alone | ~40 MB | ~223 MB |

![Task Manager — RustChord vs BitChord grouped memory](docs/shots/screenshots-taskmgr-all.png)

The app ships with **no data**: a fresh install/portable starts empty.
Config, sessions and playback state are only created after you listen
or sign in.

## Downloads

See [Releases](../../releases):
- `RustChord_1.12.1_x64-setup.exe` - per-user installer (no admin),
  uninstalls from Windows Settings. Needs the WebView2 runtime
  (preinstalled on Windows 11; the setup downloads the bootstrapper
  on Windows 10 machines that lack it).
- `RustChord-1.12.1-portable.zip` - just `RustChord.exe`, no install.

> **Windows SmartScreen note:** builds are not code-signed yet (same
> as the original BitChord PC app). On some machines Windows SmartScreen
> may show "Windows protected your PC" on first install — choose
> **More info → Run anyway**. If you are updating over an existing
> install, Windows normally does not show this again, so there is
> nothing extra to do.

## Credits

- Original app: **BitChord by kushagrasinghx**
  ([kushagrasinghx/BitChord](https://github.com/kushagrasinghx/BitChord))
- Desktop web UI: [TeamBitChord/BitChord-PC](https://github.com/TeamBitChord/BitChord-PC)
  (GPL-3.0 — see `LICENSE`)
- RustChord rebuild: **J4ked3v**

This is a fan-made clone for personal use, not affiliated with the
original project. All trademarks belong to their owners.

## Building from source

Requirements: Node.js 22+, Rust stable (MSVC), WebView2 runtime.

```bash
cd app
npm install
# copy your Listen Together server URL into app/.env.local:
#   VITE_PARTY_SERVER_URL=https://your-party-server
cd ..
node app/node_modules/@tauri-apps/cli/tauri.js build
```

Output: `src-tauri/target/release/bundle/nsis/` (setup) and
`src-tauri/target/release/rustchord-tauri.exe` (portable binary).
