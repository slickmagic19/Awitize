# Awitize — blue-branded Spotify-like desktop player

Unofficial YouTube Music client. Spotify layout, blue brand (`#2E7CF6`).

**Stack:** Electron + Vite + React (Windows-first) + Rust sidecar (InnerTube for metadata, ad-free audio stream resolution, LRCLIB synced lyrics, offline copies).

**Skills installed (anti-slop):**
- `.opencode/skills/awitize-design-system/SKILL.md`
- `.opencode/skills/electron-desktop-quality/SKILL.md`
- `.opencode/skills/ytmusic-backend-contract/SKILL.md`

Load them with `skill({name:"awitize-design-system"})` before writing UI.

## Quick start
```powershell
# backend (Rust — needs a rustup toolchain, https://rustup.rs)
cd services/music-api
cargo run --release   # -> http://127.0.0.1:8765/health

# desktop (new terminal)
cd apps/desktop
npm install
npm run dev
```
The Electron window starts the Rust sidecar itself if it is not already running, so double-clicking `start-awitize.bat` is enough once `npm install` and `cargo build --release` have run.

## Tests
```powershell
cd services/music-api
cargo test                                   # unit + mock-upstream API tests
cargo test --test live -- --ignored           # live smoke test against YouTube Music / LRCLIB
```

## Portable build
`npm run dist:portable` compiles the Rust sidecar (`scripts/build-api.js`), builds the renderer and packages `music-api.exe` next to the app.

## Legal note
Streams resolve publicly-accessible YouTube audio for personal local playback only (same as browser + ad-blocker). No download-to-disk beyond the user-initiated offline copies kept on this device, no redistribution, no DRM bypass. Uses unofficial APIs — Google can break it. Premium 141 high-res needs login and is not promised in v1.
