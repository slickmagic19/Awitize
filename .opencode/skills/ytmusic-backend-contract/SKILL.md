---
name: ytmusic-backend-contract
description: Rust (axum) backend using the InnerTube music API for metadata and ad-free stream URLs. Defines endpoints, caching, and failure modes.
license: MIT
compatibility: opencode
metadata:
  audience: backend
  workflow: innertube
---

## What I do
- `services/music-api` is pure Rust (axum + tokio). Metadata comes from the InnerTube WEB_REMIX client on `music.youtube.com` (search, album, artist, playlist, explore, mood, lyrics). NEVER trust metadata calls for stable playback URLs.
- Stream resolution is the InnerTube `player` endpoint behind a client ladder, audio-only (itag 140/141 m4a, 251 opus webm). URLs expire ~6h, cache 4h.

## Endpoints (axum, port 8765)
- `GET /health` -> `{ok:true, ytmusic:true}`
- `GET /connectivity` -> `{online: bool}` — 2.5s TCP probe to `www.youtube.com:443`. The desktop shell probes at startup, on OS online/offline events, and every ~10s while offline. It toggles the downloads-only offline mode (Library view forced, search/remote views guarded). Returns `false` instead of erroring so the renderer can tell "no internet" apart from "backend down" (in that case it keeps the browser's own `navigator.onLine`).
- `GET /search?q=&filter=songs|albums|artists|playlists&limit=25` -> InnerTube search (limit 1-100, clamped), normalized to `{id,type,title,artists,album,duration,year,artwork,videoId,browseId,playlistId,views}`. 10-min server cache keyed by query+filter+limit — frontend pages with Show more. `GET /search/all?q=` fans the four categories out in parallel.
- `GET /album/:browseId` (tracks), `GET /artist/:browseId` (songs + albums), `GET /playlist/:id` (full track list, `VL` prefix added when browsing) — all open in the collection overlay.
- `GET /stream/:videoId?fresh=1` -> player resolve, returns `{url, via, mime, bitrate, duration, expiresIn}`. `fresh=1` bypasses the URL cache. Refresh on 403. Never proxy bytes, return the URL for the `<audio>` tag.
- `GET /lyrics/full?videoId=&title=&artists=&album=&duration=` -> synced LRC lines via LRCLIB (`{synced, lines:[{t,text}]}`), plain-text fallback via the YTM lyrics page, else `{synced:false, lines:[]}`. Sanitize the YouTube title before the LRCLIB lookup (`clean_title`: drop the "Artist - " duplicate prefix and "(Official Music Video)"-style noise) — noisy titles match plain-only YT-rip entries instead of the synced album lyrics, which silently kills the karaoke highlight; fall back once to the raw title.

## Rules
- Start unauthenticated — no oauth/cookies. Add auth only for library sync v2.
- Resolve ladder (`src/resolver.rs`, no single client works for every video — try in order, fastest first): `ios_producer` (the only client still returning plain mp4a URLs unauthenticated), then `android_vr`, `android_music`, `web_music`, `default` (ANDROID). Pick the highest-bitrate audio-only adaptive format that already carries a `url` (`signatureCipher` formats are skipped — this service never proxies or decrypts bytes). Chromium plays opus/webm; do not narrow to m4a. Google rotates these clients — re-check when playback dies.
- `GET /explore?country=PH` -> YTM Explore shelves plus charts in parallel (`new_releases`, `moods` with params, `trending`, `new_videos`, `chart_artists`), 30-min cache.
- `GET /mood?params=` -> mood playlists; `GET /playlist/:id` -> full track list (playable). Both open in the collection overlay.
- Offline copies (user-initiated, personal use): `POST /offline/save/:videoId` (bestaudio m4a first, downloaded in ranged chunks into `AWITIZE_DATA_DIR`, i.e. Electron userData; `./offline` fallback standalone), `GET /offline/list` -> `{items:[{videoId,bytes}]}`, `GET /offline/:videoId` (serves bytes with HTTP Range so `<audio>` seeks), `DELETE /offline/:videoId` (409 `FILE_BUSY` while the file is in use). Frontend prefers `/offline/:videoId` over `/stream/:videoId` when the track is saved, and shows a downloads list in Your Library.
- Errors are classified, never raw tracebacks: `UNPLAYABLE` (404: region-locked/removed/login-walled), `THROTTLED` (429), `RESOLVE_FAILED` (502) as `{detail: {code, message}}`.
- The sidecar is a single Rust binary: `services/music-api/target/release/music-api.exe` (`npm run build:api`, or `cargo build --release`). Electron spawns it with `AWITIZE_DATA_DIR` = userData; the portable build ships it in `resources/music-api`. No interpreter, no venv, nothing to vendor.
- Media-node hop (`fix_host` in `src/resolver.rs`): ISPs hand out a local cache node that may be blackholed (TCP timeout) while Google's global edges work. Every googlevideo URL authorizes all nodes in its `mn=` query param, so if the primary host is unreachable, rewrite it to `rr<N>---<mn-node>.googlevideo.com` that answers. Perf rules (measured: 21s -> ~4s first play, ~2s after, 0.01s replay): all candidates probed in one parallel batch; liveness memoized by host AND resolved IP (node names rotate per request, blocked ISP IPs don't); 0.8s TCP timeout (healthy edges answer in ~0.02s); skip the ranged-GET verify when the candidate IP already served bytes (`served_ips`). Never make these checks sequential again.
- Playback never blocks on a network check: `/stream` always returns the best URL found; the `<audio>` tag plays it. If audio doesn't start in ~10s the frontend shows a non-blocking hint. Downloads walk googlevideo in ranged chunks — un-ranged bodies get truncated or throttled by the CDN.
- Cache: in-memory map videoId->payload with timestamp (`?fresh=1` bypasses). Serve stale-while-revalidate, background refresh for queued next track.
- Errors: 404 region-locked, 410 expired (auto-retry once with fresh resolve), 429 rate-limited (backoff + tell UI "YouTube throttled, retry").
- Legal: offline copies are user-initiated, stay on the user's device (userData), and are never redistributed — keep it that way. Surface in README. Premium 141 high-res needs login, don't promise it.
