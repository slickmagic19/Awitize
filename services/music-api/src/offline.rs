// Offline copies — user-initiated, personal use, kept under AWITIZE_DATA_DIR
// (Electron userData) and never redistributed.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use regex::Regex;
use std::sync::OnceLock;
use tokio::io::AsyncWriteExt;

use crate::errors::ApiError;
use crate::model::{OfflineItem, OfflineSaved};
use crate::resolver::Resolver;

pub const OFF_MIME: [(&str, &str); 8] = [
    (".m4a", "audio/mp4"),
    (".webm", "audio/webm"),
    (".opus", "audio/ogg"),
    (".ogg", "audio/ogg"),
    (".weba", "audio/webm"),
    (".mp3", "audio/mpeg"),
    (".aac", "audio/aac"),
    (".mp4", "audio/mp4"),
];

fn dotted(ext: &str) -> String {
    format!(".{}", ext.trim_start_matches('.').to_ascii_lowercase())
}

pub fn mime_for(ext: &str) -> &'static str {
    let want = dotted(ext);
    OFF_MIME
        .iter()
        .find(|(e, _)| *e == want)
        .map(|(_, m)| *m)
        .unwrap_or("application/octet-stream")
}

pub fn is_audio_ext(ext: &str) -> bool {
    let want = dotted(ext);
    OFF_MIME.iter().any(|(e, _)| *e == want)
}

fn vid_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^[A-Za-z0-9_-]{6,20}$").unwrap())
}

pub fn valid_video_id(id: &str) -> bool {
    vid_re().is_match(id)
}

const DL_CHUNK: u64 = 4 * 1024 * 1024;
const DL_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

// googlevideo hands out plain `Range` chunks at full speed while terminating
// un-ranged bodies early, so downloads walk the file in fixed ranged chunks and
// resume from whatever already landed.
async fn download_chunk(
    client: &reqwest::Client,
    url: &str,
    start: u64,
    chunk: u64,
    file: &mut tokio::fs::File,
) -> Result<u64, String> {
    let end = start + chunk - 1;
    let resp = client
        .get(url)
        .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
        .header(reqwest::header::USER_AGENT, DL_UA)
        .header(reqwest::header::ACCEPT, "*/*")
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if status == 416 {
        return Ok(0);
    }
    if status != 200 && status != 206 {
        return Err(format!("HTTP {status}"));
    }
    if status == 200 && start > 0 {
        return Err("server ignored the range request".to_string());
    }
    let mut got: u64 = 0;
    let mut stream = resp.bytes_stream();
    while let Some(next) = stream.next().await {
        let bytes = next.map_err(|e| e.to_string())?;
        file.write_all(&bytes).await.map_err(|e| e.to_string())?;
        got += bytes.len() as u64;
    }
    Ok(got)
}

pub struct Offline {
    dir: PathBuf,
}

impl Offline {
    pub fn new(dir: impl Into<PathBuf>) -> std::io::Result<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn entries(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = std::fs::read_dir(&self.dir)
            .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).collect())
            .unwrap_or_default();
        out.sort();
        out
    }

    pub fn file_for(&self, video_id: &str) -> Option<PathBuf> {
        let prefix = format!("{video_id}.");
        self.entries().into_iter().find(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with(&prefix))
                    .unwrap_or(false)
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(is_audio_ext)
                    .unwrap_or(false)
        })
    }

    pub fn list(&self) -> Vec<OfflineItem> {
        let mut items: Vec<OfflineItem> = Vec::new();
        for p in self.entries() {
            if !p.is_file() {
                continue;
            }
            let ext_ok = p
                .extension()
                .and_then(|e| e.to_str())
                .map(is_audio_ext)
                .unwrap_or(false);
            if !ext_ok {
                continue;
            }
            if let (Some(stem), Ok(meta)) = (
                p.file_stem().and_then(|s| s.to_str()),
                std::fs::metadata(&p),
            ) {
                items.push(OfflineItem {
                    video_id: stem.to_string(),
                    bytes: meta.len(),
                });
            }
        }
        items
    }

    fn clean_parts(&self, video_id: &str) {
        let prefix = format!("{video_id}.");
        for p in self.entries() {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with(&prefix)
                && (name.ends_with(".part") || name.ends_with(".ytdl") || name.contains(".part"))
            {
                let _ = std::fs::remove_file(&p);
            }
        }
    }

    /// Audio bytes for in-app playback: the offline copy when there is one,
    /// otherwise a one-shot download that leaves nothing on disk.
    pub async fn bytes_for(
        &self,
        resolver: &Resolver,
        video_id: &str,
    ) -> Result<Vec<u8>, ApiError> {
        if !valid_video_id(video_id) {
            return Err(ApiError::bad_id());
        }
        if let Some(path) = self.file_for(video_id) {
            return tokio::fs::read(&path)
                .await
                .map_err(|e| ApiError::internal(format!("Read failed: {e}")));
        }
        let (_via, fmt) = resolver.resolve_audio(video_id, true).await?;
        let mut url = resolver.fix_host(&fmt.url).await;
        let path = std::env::temp_dir().join(format!(
            "awitize-play-{}-{}.part",
            video_id,
            std::process::id()
        ));
        let mut file = tokio::fs::File::create(&path).await?;
        let mut written: u64 = 0;
        let mut attempts: u32 = 0;
        let mut reresolved = false;
        let outcome = loop {
            match download_chunk(resolver.client(), &url, written, DL_CHUNK, &mut file).await {
                Ok(0) => break Ok(()),
                Ok(n) => {
                    written += n;
                    if n < DL_CHUNK {
                        break Ok(());
                    }
                }
                Err(e) => {
                    attempts += 1;
                    if attempts >= 3 {
                        break Err(e);
                    }
                    if (e.contains("403") || e.contains("410")) && !reresolved {
                        reresolved = true;
                        if let Ok((_, fresh)) = resolver.resolve_audio(video_id, true).await {
                            url = resolver.fix_host(&fresh.url).await;
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
            }
        };
        drop(file);
        let bytes = match outcome {
            Ok(()) => tokio::fs::read(&path).await.unwrap_or_default(),
            Err(e) => {
                let _ = tokio::fs::remove_file(&path).await;
                return Err(ApiError::internal(format!("Download failed: {e}")));
            }
        };
        let _ = tokio::fs::remove_file(&path).await;
        if bytes.is_empty() {
            return Err(ApiError::internal("Download failed: empty audio"));
        }
        Ok(bytes)
    }

    pub async fn save(
        &self,
        resolver: &Resolver,
        video_id: &str,
    ) -> Result<OfflineSaved, ApiError> {
        if !valid_video_id(video_id) {
            return Err(ApiError::bad_id());
        }
        if let Some(done) = self.file_for(video_id) {
            let bytes = std::fs::metadata(&done).map(|m| m.len()).unwrap_or(0);
            return Ok(OfflineSaved {
                video_id: video_id.to_string(),
                saved: true,
                bytes,
            });
        }

        let (_via, fmt) = resolver.resolve_audio(video_id, true).await?;
        let mut url = resolver.fix_host(&fmt.url).await;
        let ext = if fmt.ext == "audio" {
            "m4a".to_string()
        } else {
            fmt.ext.clone()
        };
        let target = self.dir.join(format!("{video_id}.{ext}"));
        let part = self.dir.join(format!("{video_id}.{ext}.part"));

        let fail = |this: &Self, msg: String| {
            this.clean_parts(video_id);
            ApiError::internal(format!("Download failed: {msg}"))
        };

        let mut file = tokio::fs::File::create(&part).await?;
        let mut written: u64 = 0;
        let mut attempts: u32 = 0;
        let mut reresolved = false;
        loop {
            match download_chunk(resolver.client(), &url, written, DL_CHUNK, &mut file).await {
                Ok(0) => break,
                Ok(n) => {
                    written += n;
                    if n < DL_CHUNK {
                        break;
                    }
                }
                Err(e) => {
                    attempts += 1;
                    let expired = e.contains("403") || e.contains("410");
                    if attempts >= 3 {
                        drop(file);
                        let _ = tokio::fs::remove_file(&part).await;
                        return Err(fail(self, e));
                    }
                    if expired && !reresolved {
                        reresolved = true;
                        match resolver.resolve_audio(video_id, true).await {
                            Ok((_, fresh)) => url = resolver.fix_host(&fresh.url).await,
                            Err(err) => {
                                drop(file);
                                let _ = tokio::fs::remove_file(&part).await;
                                return Err(err);
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
            }
        }
        if let Err(e) = file.flush().await {
            drop(file);
            return Err(fail(self, e.to_string()));
        }
        drop(file);
        if written == 0 {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(fail(self, "empty response from YouTube.".to_string()));
        }
        tokio::fs::rename(&part, &target).await.map_err(|e| {
            let _ = std::fs::remove_file(&part);
            ApiError::internal(e)
        })?;
        Ok(OfflineSaved {
            video_id: video_id.to_string(),
            saved: true,
            bytes: written,
        })
    }

    // 409 FILE_BUSY while the file is in use (Windows keeps the handle open and
    // unlink fails) — the UI tells the user to stop playback and retry.
    pub fn delete(&self, video_id: &str) -> Result<bool, ApiError> {
        if !valid_video_id(video_id) {
            return Ok(false);
        }
        let prefix = format!("{video_id}.");
        let mut removed = 0usize;
        let mut busy = false;
        for p in self.entries() {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.starts_with(&prefix) || !p.is_file() {
                continue;
            }
            match std::fs::remove_file(&p) {
                Ok(()) => removed += 1,
                Err(_) => busy = true,
            }
        }
        if removed == 0 && busy {
            return Err(ApiError::code(
                axum::http::StatusCode::CONFLICT,
                "FILE_BUSY",
                "That download is in use right now — stop playback (or wait a moment) and try again.",
            ));
        }
        Ok(removed > 0)
    }
}

// `bytes=<start>-<end>` as the renderer sends it; `None` when the header is
// absent or unparseable (Python's `re.match` then falls through to a full file).
pub fn parse_range(header: &str, size: u64) -> Option<Result<(u64, u64), ()>> {
    let caps = Regex::new(r"bytes=(\d*)-(\d*)").ok()?.captures(header)?;
    let start_s = caps.get(1).map(|m| m.as_str()).unwrap_or("");
    let end_s = caps.get(2).map(|m| m.as_str()).unwrap_or("");
    let start: u64 = if start_s.is_empty() {
        0
    } else {
        start_s.parse().ok()?
    };
    let mut end: u64 = if end_s.is_empty() {
        if size == 0 {
            0
        } else {
            size - 1
        }
    } else {
        end_s.parse().ok()?
    };
    end = end.min(size.saturating_sub(1));
    if start > end {
        return Some(Err(()));
    }
    Some(Ok((start, end)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_map_matches_sidecar() {
        assert_eq!(mime_for(".m4a"), "audio/mp4");
        assert_eq!(mime_for(".webm"), "audio/webm");
        assert_eq!(mime_for(".opus"), "audio/ogg");
        assert_eq!(mime_for(".flac"), "application/octet-stream");
    }

    #[test]
    fn video_ids_are_validated() {
        assert!(valid_video_id("dQw4w9WgXcQ"));
        assert!(valid_video_id("PL123_abc-xyz"));
        assert!(!valid_video_id("short"));
        assert!(!valid_video_id("../etc/passwd"));
        assert!(!valid_video_id("bad*glob"));
    }

    #[test]
    fn ranges_parse_like_python() {
        assert_eq!(parse_range("bytes=0-99", 1000), Some(Ok((0, 99))));
        assert_eq!(parse_range("bytes=100-", 1000), Some(Ok((100, 999))));
        assert_eq!(parse_range("bytes=-200", 1000), Some(Ok((0, 200))));
        assert_eq!(parse_range("bytes=0-99999", 1000), Some(Ok((0, 999))));
        assert_eq!(parse_range("bytes=500-400", 1000), Some(Err(())));
        assert_eq!(parse_range("", 1000), None);
        assert_eq!(parse_range("items=0-1", 1000), None);
    }

    #[test]
    fn saves_and_lists_and_deletes() {
        let tmp = std::env::temp_dir().join(format!("awitize-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let of = Offline::new(&tmp).unwrap();
        std::fs::write(tmp.join("dQw4w9WgXcQ.m4a"), b"abc").unwrap();
        std::fs::write(tmp.join("notes.txt"), b"x").unwrap();
        let list = of.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].video_id, "dQw4w9WgXcQ");
        assert_eq!(list[0].bytes, 3);
        assert!(of.file_for("dQw4w9WgXcQ").is_some());
        assert!(of.file_for("nope").is_none());
        assert!(of.delete("dQw4w9WgXcQ").unwrap());
        assert!(of.list().is_empty());
        assert!(!of.delete("dQw4w9WgXcQ").unwrap());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
