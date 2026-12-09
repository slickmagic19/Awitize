// Builds the Rust music-api sidecar (services/music-api) that ships inside the
// portable build next to the Electron app.
// Usage: node scripts/build-api.js
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

const ROOT = path.resolve(__dirname, '..');
const API_DIR = path.join(ROOT, 'services', 'music-api');
const MANIFEST = path.join(API_DIR, 'Cargo.toml');
const OUT = path.join(API_DIR, 'target', 'release', process.platform === 'win32' ? 'music-api.exe' : 'music-api');

const log = (...a) => console.log('[rust]', ...a);

const r = spawnSync('cargo', ['build', '--release', '--manifest-path', MANIFEST], { stdio: 'inherit', cwd: ROOT });
if (r.error) {
  console.error('[rust] cargo not found — install a Rust toolchain (https://rustup.rs).');
  process.exit(1);
}
if (r.status !== 0) {
  console.error('[rust] cargo build failed');
  process.exit(r.status ?? 1);
}
if (!fs.existsSync(OUT)) {
  console.error('[rust] binary not produced:', OUT);
  process.exit(1);
}
log(`built ${path.relative(ROOT, OUT)} (${(fs.statSync(OUT).size / 1024 / 1024).toFixed(1)} MB)`);
