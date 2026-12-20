//! Video inspection (`ffprobe`), on-demand transcoding (`ffmpeg`), single-flight
//! deduplication, and LRU disk cache for Discord CDN attachments.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

pub const DEFAULT_CACHE_MAX_BYTES: u64 = 512 * 1024 * 1024;
pub const DEFAULT_MAX_SOURCE_BYTES: u64 = 250 * 1024 * 1024;
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const TRANSCODE_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_CONCURRENT_TRANSCODES: usize = 2;

#[derive(Debug, Clone)]
pub struct MediaConfig {
    pub cache_dir: PathBuf,
    pub cache_max_bytes: u64,
    pub max_source_bytes: u64,
    pub ffprobe_bin: String,
    pub ffmpeg_bin: String,
}

impl MediaConfig {
    pub fn new(cache_dir: PathBuf) -> Self {
        Self {
            cache_dir,
            cache_max_bytes: DEFAULT_CACHE_MAX_BYTES,
            max_source_bytes: DEFAULT_MAX_SOURCE_BYTES,
            ffprobe_bin: "ffprobe".into(),
            ffmpeg_bin: "ffmpeg".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoDecision {
    Passthrough,
    CachedFile(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscodePlan {
    Passthrough,
    Transcode { copy_video: bool, copy_audio: bool },
}

#[derive(Debug, Deserialize)]
pub struct FfprobeOutput {
    #[serde(default)]
    pub streams: Vec<FfprobeStream>,
    pub format: Option<FfprobeFormat>,
}

#[derive(Debug, Deserialize)]
pub struct FfprobeFormat {
    pub size: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FfprobeStream {
    pub codec_type: Option<String>,
    pub codec_name: Option<String>,
    pub pix_fmt: Option<String>,
    pub profile: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// True for CDN URLs that point at a video attachment rather than an image or
/// Discord's `?format=webp` poster thumbnail of a video.
pub fn is_video_candidate(target: &str) -> bool {
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (target, None),
    };
    let lower = path.to_ascii_lowercase();
    let video_ext = lower.ends_with(".mp4")
        || lower.ends_with(".mov")
        || lower.ends_with(".m4v")
        || lower.ends_with(".mkv");
    if !video_ext {
        return false;
    }
    if let Some(q) = query {
        for pair in q.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k.eq_ignore_ascii_case("format") {
                    let v = v.to_ascii_lowercase();
                    if matches!(
                        v.as_str(),
                        "webp" | "png" | "jpg" | "jpeg" | "gif" | "avif"
                    ) {
                        return false;
                    }
                }
            }
        }
    }
    true
}

/// Stable cache key from host + path (ignoring Discord's rotating `?ex=&is=&hm=`
/// attachment signatures so scrubbing and revisiting a channel hit cache).
pub fn cache_key(host: &str, target: &str) -> String {
    let path = target.split_once('?').map_or(target, |(p, _)| p);
    let mut h = Sha256::new();
    h.update(host.to_ascii_lowercase().as_bytes());
    h.update(b"\0");
    h.update(path.as_bytes());
    hex::encode(h.finalize())
}

/// Decide whether Flatpak Discord's Linux Electron build can play this file
/// natively (OpenH264 8-bit 4:2:0 + libvpx/dav1d + AAC/Opus/MP3/Vorbis/FLAC)
/// or whether we need to transcode/remux it to MP4 H.264 Main 8-bit 4:2:0.
pub fn decide_plan(probe: &FfprobeOutput, target: &str, max_source_bytes: u64) -> TranscodePlan {
    if let Some(size) = probe
        .format
        .as_ref()
        .and_then(|f| f.size.as_deref())
        .and_then(|s| s.parse::<u64>().ok())
    {
        if size > max_source_bytes {
            return TranscodePlan::Passthrough;
        }
    }

    let video = probe
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video"));
    let Some(video) = video else {
        return TranscodePlan::Passthrough;
    };

    let vcodec = video
        .codec_name
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    let pix_fmt = video
        .pix_fmt
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    let profile = video
        .profile
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    let width = video.width.unwrap_or(0);
    let height = video.height.unwrap_or(0);

    let video_playable = match vcodec.as_str() {
        "vp8" | "vp9" | "av1" => true,
        "h264" => {
            let basic_pix = matches!(pix_fmt.as_str(), "yuv420p" | "yuvj420p");
            let basic_profile =
                !profile.contains("10") && !profile.contains("4:2:2") && !profile.contains("4:4:4");
            let fits_openh264 = width <= 3840 && height <= 2160;
            basic_pix && basic_profile && fits_openh264
        }
        _ => false,
    };

    let audio = probe
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"));
    let (audio_playable, audio_mp4_copyable) = match audio.and_then(|a| a.codec_name.as_deref()) {
        None => (true, true),
        Some(c) => match c.to_ascii_lowercase().as_str() {
            "aac" | "mp3" => (true, true),
            "opus" | "flac" => (true, true),
            "vorbis" => (true, false),
            _ => (false, false),
        },
    };

    let path = target.split_once('?').map_or(target, |(p, _)| p);
    let is_mkv = path.to_ascii_lowercase().ends_with(".mkv");

    if video_playable && audio_playable && !is_mkv {
        return TranscodePlan::Passthrough;
    }

    let copy_video = video_playable && matches!(vcodec.as_str(), "h264" | "vp9" | "av1");
    TranscodePlan::Transcode {
        copy_video,
        copy_audio: audio_mp4_copyable,
    }
}

struct InFlight {
    done: Mutex<Option<VideoDecision>>,
    cv: Condvar,
}

struct Semaphore {
    count: Mutex<usize>,
    cv: Condvar,
}

impl Semaphore {
    fn new(max: usize) -> Self {
        Self {
            count: Mutex::new(max),
            cv: Condvar::new(),
        }
    }

    fn acquire(&self) -> SemaphoreGuard<'_> {
        let mut g = self.count.lock().unwrap();
        while *g == 0 {
            g = self.cv.wait(g).unwrap();
        }
        *g -= 1;
        SemaphoreGuard { sem: self }
    }
}

struct SemaphoreGuard<'a> {
    sem: &'a Semaphore,
}

impl Drop for SemaphoreGuard<'_> {
    fn drop(&mut self) {
        let mut g = self.sem.count.lock().unwrap();
        *g += 1;
        self.sem.cv.notify_one();
    }
}

pub struct MediaCache {
    config: MediaConfig,
    /// In-memory decision cache (passthrough vs cached file) so repeated Range
    /// requests never re-probe.
    decisions: Mutex<HashMap<String, VideoDecision>>,
    /// Single-flight map so parallel Range requests for the same attachment
    /// share one probe/transcode job.
    inflight: Mutex<HashMap<String, Arc<InFlight>>>,
    transcode_slots: Semaphore,
}

impl MediaCache {
    pub fn new(config: MediaConfig) -> Result<Self, String> {
        fs::create_dir_all(&config.cache_dir)
            .map_err(|e| format!("create cache {}: {e}", config.cache_dir.display()))?;
        cleanup_orphaned_tmps(&config.cache_dir);
        let _ = prune_cache_dir(&config.cache_dir, config.cache_max_bytes);
        Ok(Self {
            config,
            decisions: Mutex::new(HashMap::new()),
            inflight: Mutex::new(HashMap::new()),
            transcode_slots: Semaphore::new(MAX_CONCURRENT_TRANSCODES),
        })
    }

    /// Resolve a CDN video request to either `Passthrough` or a locally
    /// transcoded MP4 file ready for Range serving. Fails open to `Passthrough`
    /// on any probe or transcode error.
    pub fn resolve(&self, host: &str, target: &str, upstream_url: &str) -> VideoDecision {
        let key = cache_key(host, target);
        let cached_path = self.config.cache_dir.join(format!("{key}.mp4"));

        // 1. Fast path: already decided in RAM or already cached on disk.
        if let Some(d) = self.decisions.lock().unwrap().get(&key).cloned() {
            match &d {
                VideoDecision::CachedFile(p) if p.is_file() => return d,
                VideoDecision::Passthrough => return d,
                _ => {}
            }
        }
        if cached_path.is_file() {
            let d = VideoDecision::CachedFile(cached_path);
            self.decisions.lock().unwrap().insert(key, d.clone());
            return d;
        }

        // 2. Single-flight coordination across concurrent Range requests.
        let (flight, leader) = {
            let mut map = self.inflight.lock().unwrap();
            if let Some(existing) = map.get(&key) {
                (Arc::clone(existing), false)
            } else {
                let f = Arc::new(InFlight {
                    done: Mutex::new(None),
                    cv: Condvar::new(),
                });
                map.insert(key.clone(), Arc::clone(&f));
                (f, true)
            }
        };

        if !leader {
            let mut g = flight.done.lock().unwrap();
            while g.is_none() {
                g = flight.cv.wait(g).unwrap();
            }
            return g.clone().unwrap_or(VideoDecision::Passthrough);
        }

        let decision = self.probe_and_transcode(&key, target, upstream_url, &cached_path);

        self.decisions
            .lock()
            .unwrap()
            .insert(key.clone(), decision.clone());
        {
            let mut g = flight.done.lock().unwrap();
            *g = Some(decision.clone());
            flight.cv.notify_all();
        }
        self.inflight.lock().unwrap().remove(&key);

        decision
    }

    fn probe_and_transcode(
        &self,
        key: &str,
        target: &str,
        upstream_url: &str,
        cached_path: &Path,
    ) -> VideoDecision {
        if !(upstream_url.starts_with("https://") || upstream_url.starts_with("http://")) {
            return VideoDecision::Passthrough;
        }

        let probe = match run_ffprobe(&self.config.ffprobe_bin, upstream_url) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("pulsar-discord-media: ffprobe failed ({e}); passing through");
                return VideoDecision::Passthrough;
            }
        };

        let plan = decide_plan(&probe, target, self.config.max_source_bytes);
        let TranscodePlan::Transcode {
            copy_video,
            copy_audio,
        } = plan
        else {
            return VideoDecision::Passthrough;
        };

        let _slot = self.transcode_slots.acquire();
        let tmp_path = self
            .config
            .cache_dir
            .join(format!("{key}.mp4.tmp.{}", std::process::id()));
        let _ = fs::remove_file(&tmp_path);

        match run_ffmpeg(
            &self.config.ffmpeg_bin,
            upstream_url,
            &tmp_path,
            copy_video,
            copy_audio,
        ) {
            Ok(()) => {
                if let Err(e) = fs::rename(&tmp_path, cached_path) {
                    eprintln!("pulsar-discord-media: rename cache failed ({e})");
                    let _ = fs::remove_file(&tmp_path);
                    return VideoDecision::Passthrough;
                }
                let _ = prune_cache_dir(&self.config.cache_dir, self.config.cache_max_bytes);
                VideoDecision::CachedFile(cached_path.to_path_buf())
            }
            Err(e) => {
                eprintln!("pulsar-discord-media: ffmpeg transcode failed ({e}); passing through");
                let _ = fs::remove_file(&tmp_path);
                VideoDecision::Passthrough
            }
        }
    }
}

fn run_ffprobe(bin: &str, url: &str) -> Result<FfprobeOutput, String> {
    let mut child = Command::new(bin)
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=size:stream=codec_type,codec_name,pix_fmt,profile,width,height",
            "-of",
            "json",
            "-i",
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn {bin}: {e}"))?;

    let (status, stdout, stderr) = wait_with_timeout(&mut child, PROBE_TIMEOUT)?;
    if !status.success() {
        let err = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(format!("exit {status}: {err}"));
    }
    serde_json::from_slice(&stdout).map_err(|e| format!("parse ffprobe json: {e}"))
}

fn run_ffmpeg(
    bin: &str,
    url: &str,
    out_path: &Path,
    copy_video: bool,
    copy_audio: bool,
) -> Result<(), String> {
    let mut cmd = Command::new(bin);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i", url])
        .args(["-map", "0:v:0", "-map", "0:a:0?"]);

    if copy_video {
        cmd.args(["-c:v", "copy"]);
    } else {
        // H.264 Main 8-bit 4:2:0 capped at 3840x2160 with even dimensions:
        // guaranteed decodable by Cisco OpenH264 in Flatpak Discord.
        cmd.args([
            "-c:v",
            "libx264",
            "-preset",
            "superfast",
            "-crf",
            "22",
            "-profile:v",
            "main",
            "-pix_fmt",
            "yuv420p",
            "-vf",
            "scale='min(3840,trunc(iw/2)*2)':'min(2160,trunc(ih/2)*2)':force_original_aspect_ratio=decrease:force_divisible_by=2",
        ]);
    }

    if copy_audio {
        cmd.args(["-c:a", "copy"]);
    } else {
        cmd.args(["-c:a", "aac", "-b:a", "192k", "-ac", "2"]);
    }

    cmd.args(["-movflags", "+faststart", "-f", "mp4"])
        .arg(out_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| format!("spawn {bin}: {e}"))?;
    let (status, _stdout, stderr) = wait_with_timeout(&mut child, TRANSCODE_TIMEOUT)?;
    if !status.success() {
        let err = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(format!("exit {status}: {err}"));
    }
    Ok(())
}

fn wait_with_timeout(
    child: &mut std::process::Child,
    timeout: Duration,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String> {
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();

    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut r) = stdout_pipe {
            let _ = r.take(2 * 1024 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut r) = stderr_pipe {
            let _ = r.take(64 * 1024).read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_thread.join();
                    let _ = err_thread.join();
                    return Err(format!("timed out after {}s", timeout.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(format!("wait: {e}")),
        }
    };

    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    Ok((status, stdout, stderr))
}

fn cleanup_orphaned_tmps(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().contains(".tmp.") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Prune oldest `.mp4` files in `dir` until total size is at most `max_bytes`.
pub fn prune_cache_dir(dir: &Path, max_bytes: u64) -> Result<usize, String> {
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total: u64 = 0;

    let entries = fs::read_dir(dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("mp4") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let len = meta.len();
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        total = total.saturating_add(len);
        files.push((path, len, mtime));
    }

    if total <= max_bytes {
        return Ok(0);
    }

    // Oldest first.
    files.sort_by_key(|(_, _, mtime)| *mtime);

    let mut removed = 0usize;
    for (path, len, _) in files {
        if total <= max_bytes {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
            removed += 1;
        }
    }
    Ok(removed)
}
