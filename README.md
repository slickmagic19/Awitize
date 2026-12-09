# Awitize — blue-branded Spotify-like desktop player

Unofficial YouTube Music client. Spotify layout, blue brand (`#2E7CF6`).

**Stack:** pure Rust — a native egui/eframe window (`apps/desktop-rust`) over a local axum sidecar (`services/music-api`) that handles InnerTube metadata, ad-free audio resolution, LRCLIB synced lyrics and offline copies. No webview, no JavaScript.

Phone sync (LAN pairing + QR) and the self-updater live in the same Rust binary (`sync.rs`, `updater.rs`). The Electron shell is gone: there is no Node, no npm and no webview anywhere in the desktop build.

**Skills installed (anti-slop):**
- `.opencode/skills/awitize-design-system/SKILL.md`
- `.opencode/skills/electron-desktop-quality/SKILL.md` (retired shell, kept as UI history)
- `.opencode/skills/ytmusic-backend-contract/SKILL.md`

Load them with `skill({name:"awitize-design-system"})` before writing UI.

## Quick start
```powershell
# backend (Rust — needs a rustup toolchain, https://rustup.rs)
cd services/music-api
cargo run --release   # -> http://127.0.0.1:8765/health

# native player (new terminal)
cd apps/desktop-rust
cargo run --release
```
The native window starts the sidecar itself if port 8765 is idle and stops it on exit.

## Native Rust player (`apps/desktop-rust`)

| Piece | What it does |
| --- | --- |
| `app.rs` | Shell: profile gate, home/explore/search/library, album/artist/playlist windows, player bar, queue, lyrics overlay, context menus, toasts |
| `ui.rs` | Vector icon set, artwork cache, rows/cards/chips/progress bars |
| `api.rs` | Blocking client for the sidecar (search, details, lyrics, offline, playback bytes) |
| `audio.rs` | rodio player decoding the sidecar's m4a bytes straight from memory; a fresh sink per track so seeking and track changes never block the UI |
| `store.rs` | Per-profile JSON state (liked, history, playlists, plays, settings) under the OS config dir |
| `lyrics.rs` | LRCLIB karaoke timing (word- and line-level fill) |
| `theme.rs` | Eleven palettes, switchable in-app |
| `sync.rs` | LAN pairing server (`/awitize/v1/{ping,snapshot,merge}`), QR payload and the add-only merge | 
| `updater.rs` | GitHub release check, streamed download, two-step replace (zip carries window + sidecar) |

Playback bytes come from `GET /audio/{videoId}` on the sidecar, which reuses the offline copy when the track is saved and otherwise pulls it server-side. The client never talks to googlevideo directly.

### Self-test
```powershell
cd apps/desktop-rust
$env:AWITIZE_SMOKE="1"
$env:AWITIZE_SMOKE_OUT="$env:TEMPwitize-smoke.json"
cargo run
```
It opens the window, creates a profile, searches, plays, likes, saves offline, opens lyrics and an album, then writes a JSON summary (`ok`, `results`, `playing`, `offline`, `lyrics_lines`, `detail`, `theme`) and closes. `AWITIZE_DIAG=<path>` writes a per-second JSON trace instead, and `AWITIZE_DATA_DIR`/`AWITIZE_API` point the app at scratch state or a remote sidecar.

## Tests
```powershell
cd services/music-api
cargo test                                    # unit + mock-upstream API tests
cargo test --test live -- --ignored           # live smoke test against YouTube Music / LRCLIB

cd apps/desktop-rust
cargo test                                    # store, lyrics, api and model coverage
```

## Portable build
```powershell
pwsh -File scripts/package.ps1
```
Builds both release binaries and stages `release/Awitize/` (`awitize.exe` + `music-api.exe`), then zips it to `release/Awitize-<version>-win.zip`. Attach that zip to the GitHub release tagged `v<version>`: the in-app updater downloads it, unpacks it next to the running exe and swaps both halves on the next boot. `start-awitize.bat` builds on first run if the binaries are missing.

## Legal note
Streams resolve publicly-accessible YouTube audio for personal local playback only (same as browser + ad-blocker). No download-to-disk beyond the user-initiated offline copies kept on this device, no redistribution, no DRM bypass. Uses unofficial APIs — Google can break it. Premium 141 high-res needs login and is not promised in v1.
