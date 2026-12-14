# RustChord

**Now with Rust.**

RustChord is a BitChord (the original app) clone built with Rust — a Windows desktop rebuild of [BitChord](https://github.com/kushagrasinghx/BitChord) by **kushagrasinghx**, reimplemented with a **WinUI 3** interface and a **full Rust core**, by **J4ked3v**.

The original BitChord desktop app (v1.8) shipped as a ~317 MB Compose/JVM bundle that struggles to load on older PCs. RustChord keeps the same Apple Music-style desktop experience and feature set — carried forward from BitChord **v1.10.1** (Android) plus the desktop-only features introduced in **v1.8** — while running comfortably on a Sandy Bridge-era CPU (i5-2320, 8 GB RAM) thanks to a Lite mode that is on by default.

![RustChord Home](docs/home.png)
![RustChord Search](docs/search.png)

## Top Features

- **BitChord for PC, rebuilt** — Home (with Top Picks for You), Explore, Radio, Search, Library, Downloads, Replay, Player and Settings, in the Apple Music-on-Windows layout: dark sidebar, transport bar on top, numbered track rows with artwork, heart, download and add-to-queue actions.
- **Full Rust core** (`RustCore/`, ~0.4 MB DLL) — queue engine (shuffle reseed, repeat rules, history, AutoPlay top-up), InnerTube response parsing, LRC/TTML lyrics parsing, resumable download state machine, byte-budget LRU cache, Replay/listening stats, offline scrobble queue, Automix transition planning, equalizer/limiter maths, Spotify/addon track matching, Listen Together party model, addon security checks (no home-network access, no cross-origin credential forwarding), update SHA-256 verification and backup manifests. The C# side is only the WinUI shell.
- **Actual playback** — streams are resolved via the ANDROID_VR InnerTube client, downloaded into the local cache (bounded-range chunks, with the bundled **yt-dlp** as fallback for SABR-protected streams), then played as local files. Banned/age-gated live videos automatically fall back to the playable studio rendition. System media keys and the Windows volume flyout work via SMTC.
- **YouTube Music sign-in (kept from 1.8 desktop)** — optional WebView2 sign-in on the official page; the session cookie is stored DPAPI-encrypted and excluded from backups/logs. Guest mode is fully separate: Search, Home, Radio and local playback work with no account at all.
- **Account playlists** — after sign-in, Library → *Account Playlists* lists your YouTube Music playlists **with cover art**; opening one loads its tracks.
- **Old-PC optimizations** — Lite mode (default ON): no Mica/blur/animations, artwork decoded at 256 px (128 px in rows), tiered JIT, no single-file cold-start penalty, Rust built `opt-level=s`. The whole build is ~183 MB unpacked / ~65 MB installer.
- **19 languages** — English, Tiếng Việt, 简体中文, 繁體中文, 日本語, 한국어, ภาษาไทย, Bahasa Indonesia, Deutsch, Français, Español, Português (BR), Русский, Polski, Türkçe, Italiano, עברית, हिन्दी, العربية (Settings → Language; Auto follows your system language).
- **Original BitChord artwork** — the app icon is taken from the BitChord APK (`ic_launcher`), with more original variants selectable in Settings → Appearance.

## Changelog vs upstream BitChord

Carried forward from **v1.10.1 / v1.10 / v1.9** (Android): Replay Year/This week, Radio tab, Best Part, Google Drive/WebDAV/SMB backup shapes, Keep liked songs downloaded, animated lyrics share text, AutoMix artwork transitions, queue swipe/multi-select model, bit-perfect/DAC settings, Top Picks for You, video playback toggle, podcast/radio queues, offline scrobble queue, encrypted-at-rest credentials, update hash verification, and the 1.10.1 security fixes (no Musixmatch/PaxSenix lyrics sources, module network isolation, credential redaction).

Kept from **v1.8 desktop** (removed upstream after 1.8): native window drag region, media keys + volume flyout, output-device selection, Mica sidebar option, Listen Together shared-queue model, Spotify playlist import matching, cached-songs folder with unlimited-cache option, and the desktop page layout.

## Install

**Windows (x64)** — `RustChord-1.10.1-windows-x64-setup.exe` (per-user install, no administrator rights, uninstallable from Windows Settings → Apps) or `RustChord-1.10.1-windows-x64-portable.zip` (unzip anywhere and run `RustChord.exe`; data stays next to the exe in `RustChordData\`).

Requires Windows 10 1809+ / Windows 11. The setup is self-contained (no .NET install needed); playback downloading uses the bundled `yt-dlp.exe` (MIT, yt-dlp/yt-dlp).

**Sign-in is optional.** Guest search/browse/home/radio and all local/addon playback work without an account. Sign in from the avatar button (top-right) or Settings → *Sign in to YouTube Music (Google)*.

## Build from source

Requirements: Windows, .NET SDK 8, Rust (MSVC toolchain), and the bundled tools:

```powershell
./scripts/fetch-tools.ps1   # downloads tools\yt-dlp.exe
cargo build --release --manifest-path RustCore/Cargo.toml   # with VS dev prompt env
dotnet build WinUI/BitChord.WinUI.csproj -c Release -p:Platform=x64
dotnet publish WinUI/BitChord.WinUI.csproj -c Release -r win-x64 --self-contained true -p:Platform=x64 -o dist/portable
```

Notes: `EnableMsixTooling=true` is required for CLI builds without full Visual Studio (PRI generation uses the Windows SDK BuildTools from NuGet). Keep `NUGET_PACKAGES`/`CARGO_TARGET_DIR` on a data drive if your system drive is small.

Tests: `cargo test` (Rust core, incl. real 1.10.1 InnerTube fixtures) and `tests/test-ytm.ps1` (live guest checks of search / suggestions / home / radio / player / lyrics).

## Credits

- **Original app: BitChord by [kushagrasinghx](https://github.com/kushagrasinghx/BitChord)** — RustChord is a clone/rebuild of it for the desktop. All artwork and branding shown are the original BitChord assets (APK launcher icon, logo SVG/PNG).
- **This rebuild: J4ked3v.**
- Playback downloading uses [yt-dlp](https://github.com/yt-dlp/yt-dlp) (MIT). Lyrics via LRCLIB/KuGou APIs. Musixmatch/PaxSenix sources are intentionally absent (removed upstream in 1.10.1 after a legal notice).

## License

GPL-3.0-or-later, matching upstream BitChord. See [LICENSE](LICENSE).
