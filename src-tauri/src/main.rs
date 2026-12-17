// Meowverter - a cute, simple OLED-dark GUI for FFmpeg.
// Keep the console in debug builds (handy for logs); hide it in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

mod auto;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod tools;

#[derive(Default)]
struct AppState {
    ffmpeg: Mutex<Option<PathBuf>>,
    ffprobe: Mutex<Option<PathBuf>>,
    child: Mutex<Option<Child>>,
    cancel: Mutex<bool>,
    active_job: Mutex<bool>,
    tool_setup: Mutex<()>,
    hw_cache: Mutex<HashMap<String, bool>>, // per-encoder "does this machine support it?"
    hw_probe: Mutex<()>,                    // one encoder probe at a time
    // what the running job is still writing: a convert's unfinished file, or
    // a download's folder of pieces. Removed if the app closes mid-job.
    partial: Mutex<Option<PathBuf>>,
}

#[cfg(test)]
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

/// Runs blocking work (ffmpeg/yt-dlp processes, network, file dialogs) on
/// Tauri's blocking pool. Async commands share one small set of runtime
/// workers, so parking them on a multi-second yt-dlp call or an open file
/// dialog would stall every other command behind it.
async fn run_blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

fn new_cmd<P: AsRef<std::ffi::OsStr>>(program: P) -> Command {
    // `mut` is only needed for the Windows console-hiding flag below.
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

fn bin_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Meowverter")
        .join("bin")
}

/// Tool file names carry a `.exe` suffix on Windows and none elsewhere.
fn tool_name(stem: &str) -> String {
    format!("{stem}{}", std::env::consts::EXE_SUFFIX)
}

/// Looks a tool up on PATH and returns its full path. Callers that hand the
/// location to another program (yt-dlp's `--ffmpeg-location`) need a real
/// directory, not a bare command name.
fn which(stem: &str) -> Option<PathBuf> {
    let name = tool_name(stem);
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(&name))
            .find(|p| p.is_file())
    })
}

#[cfg(test)]
fn temp_path(prefix: &str, extension: &str) -> PathBuf {
    let n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let suffix = if extension.is_empty() {
        String::new()
    } else {
        format!(".{extension}")
    };
    std::env::temp_dir().join(format!("{prefix}_{}_{}{suffix}", std::process::id(), n))
}

fn on_path(exe: &str) -> Option<PathBuf> {
    which(exe)
}

// Capture the original before encoding. A growing or replaced file is never recycled.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct FileStamp {
    size: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    identity: (u64, u64),
}

fn file_stamp(path: &Path) -> std::io::Result<FileStamp> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    let m = path.symlink_metadata()?;
    if !m.is_file() {
        return Err(std::io::Error::other("expected a regular file"));
    }
    Ok(FileStamp {
        size: m.len(),
        modified: m.modified()?,
        #[cfg(unix)]
        identity: (m.dev(), m.ino()),
    })
}

// Same-filesystem publication must never replace a file another job just created.
fn publish(src: &Path, dest: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{renameat_with, RenameFlags, CWD};
        renameat_with(CWD, src, CWD, dest, RenameFlags::NOREPLACE)?;
    }
    #[cfg(not(target_os = "linux"))]
    {
        // Only private staging files reach this branch (auto is Linux only).
        tempfile::TempPath::try_from_path(src)?
            .persist_noclobber(dest)
            .map_err(|e| e.error)?;
    }
    Ok(())
}

fn valid_resolution(res: &str) -> bool {
    matches!(
        res,
        "" | "source" | "2160" | "1440" | "1080" | "720" | "480" | "360" | "240" | "144"
    )
}

fn local_media(path: &str) -> Result<(), String> {
    let path = Path::new(path);
    if !path.is_absolute() || !path.is_file() {
        return Err("Choose a local media file.".into());
    }
    Ok(())
}

/// Reads a child's output to its end on a side thread, keeping only the last
/// `keep` bytes. A pipe nobody reads blocks the child once it fills, and a
/// damaged file can make ffmpeg log a warning per frame for hours - so the
/// log is drained as it comes instead of being collected whole. Bytes that
/// aren't UTF-8 (odd file names) are replaced rather than losing the text.
fn drain_tail<R: Read + Send + 'static>(
    mut stream: R,
    keep: usize,
) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut tail: Vec<u8> = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    tail.extend_from_slice(&buf[..n]);
                    if tail.len() > keep * 2 {
                        tail.drain(..tail.len() - keep);
                    }
                }
            }
        }
        if tail.len() > keep {
            tail.drain(..tail.len() - keep);
        }
        String::from_utf8_lossy(&tail).into_owned()
    })
}

/// Stops a child together with everything it started. yt-dlp runs ffmpeg to
/// merge and to download trimmed sections (and its Windows build is a
/// launcher around the real process), so stopping only the process we
/// started would leave the rest downloading in the background.
fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        let _ = new_cmd("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        // only reaches anything when the child leads its own process group
        // (see `own_process_group`); otherwise there is no such group
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{}", child.id())])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
}

/// Makes the command the leader of a new process group, so `kill_tree` can
/// reach its children too. Nothing to do on Windows: taskkill walks the tree.
fn own_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = cmd;
}

/// Prefer Meowverter's bundled tools. This avoids launching several `-version`
/// checks on every startup and ensures the updater manages the tools we use.
fn locate_tools() -> (Option<PathBuf>, Option<PathBuf>) {
    let local_mpeg = bin_dir().join(tool_name("ffmpeg"));
    let local_probe = bin_dir().join(tool_name("ffprobe"));
    let ffmpeg = local_mpeg
        .exists()
        .then_some(local_mpeg)
        .or_else(|| on_path("ffmpeg"));
    let ffprobe = local_probe
        .exists()
        .then_some(local_probe)
        .or_else(|| on_path("ffprobe"));
    (ffmpeg, ffprobe)
}

/// The directory holding ffmpeg: Meowverter's own bin folder on Windows, or
/// wherever the distro installed it. yt-dlp's `--ffmpeg-location` needs a
/// directory, so a bare "ffmpeg" from PATH is not enough. Uses the location
/// found at startup; searching again would launch ffmpeg and ffprobe once
/// more on every link.
fn ffmpeg_dir(state: &AppState) -> PathBuf {
    stored_ffmpeg(state)
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(bin_dir)
}

/// Puts `bin` at the front of PATH so yt-dlp finds deno and ffmpeg, using the
/// platform's own separator (`;` on Windows, `:` elsewhere).
fn tool_path_env(bin: &Path) -> String {
    let existing = std::env::var_os("PATH").unwrap_or_default();
    let mut search: Vec<PathBuf> = vec![bin.to_path_buf()];
    search.extend(std::env::split_paths(&existing));
    std::env::join_paths(search)
        .map(|joined| joined.to_string_lossy().to_string())
        .unwrap_or_else(|_| existing.to_string_lossy().to_string())
}

fn claim_job(state: &AppState) -> Result<(), String> {
    let mut active = state.active_job.lock().unwrap();
    if *active {
        return Err("Another conversion or download is already running.".into());
    }
    *state.cancel.lock().unwrap() = false;
    *active = true;
    Ok(())
}

struct ActiveJob<'a>(&'a AppState);

impl Drop for ActiveJob<'_> {
    fn drop(&mut self) {
        *self.0.active_job.lock().unwrap() = false;
    }
}

fn stored_ffmpeg(state: &AppState) -> Result<PathBuf, String> {
    if let Some(p) = state.ffmpeg.lock().unwrap().clone() {
        return Ok(p);
    }
    let (m, p) = locate_tools();
    *state.ffmpeg.lock().unwrap() = m.clone();
    *state.ffprobe.lock().unwrap() = p;
    m.ok_or_else(|| "ffmpeg not found - let Meowverter download it first.".into())
}

fn stored_ffprobe(state: &AppState) -> Result<PathBuf, String> {
    if let Some(p) = state.ffprobe.lock().unwrap().clone() {
        return Ok(p);
    }
    let (m, p) = locate_tools();
    *state.ffmpeg.lock().unwrap() = m;
    *state.ffprobe.lock().unwrap() = p.clone();
    p.ok_or_else(|| "ffprobe not found - let Meowverter download it first.".into())
}

/// Whether NVIDIA NVENC (hevc) encoding works here. Tested once, then cached.
/// Does this machine's ffmpeg actually encode with the given hardware encoder?
/// Runs a tiny throwaway encode and caches the yes/no per encoder name. This is
/// how we adapt to whatever GPU the user has (NVIDIA/AMD/Intel) without needing
/// to know the model.
fn hw_ok(state: &AppState, ff: &Path, encoder: &str) -> bool {
    if let Some(v) = state.hw_cache.lock().unwrap().get(encoder) {
        return *v;
    }
    // A warm-up and a real convert can ask at the same moment: let one probe
    // run and have the other read its answer instead of starting the GPU twice.
    let _probing = state.hw_probe.lock().unwrap();
    if let Some(v) = state.hw_cache.lock().unwrap().get(encoder) {
        return *v;
    }
    let ok = new_cmd(ff)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=256x256:d=0.1",
            "-c:v",
            encoder,
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    state
        .hw_cache
        .lock()
        .unwrap()
        .insert(encoder.to_string(), ok);
    ok
}

#[derive(Clone, Copy, PartialEq)]
enum Vendor {
    Nvenc, // NVIDIA
    Amf,   // AMD
    Qsv,   // Intel
    Cpu,
}

#[derive(Clone, Copy, PartialEq)]
enum Family {
    Hevc,
    Av1,
    Vp9,
    H264,
}

#[derive(Clone, Copy)]
struct VideoEnc {
    vendor: Vendor,
    name: &'static str, // ffmpeg encoder
    family: Family,
}

/// The CPU encoder for a format (the always-available fallback).
fn cpu_encoder(format: &str) -> VideoEnc {
    match format {
        "mp4_h265" => VideoEnc {
            vendor: Vendor::Cpu,
            name: "libx265",
            family: Family::Hevc,
        },
        "mp4_av1" => VideoEnc {
            vendor: Vendor::Cpu,
            name: "libsvtav1",
            family: Family::Av1,
        },
        "webm" => VideoEnc {
            vendor: Vendor::Cpu,
            name: "libvpx-vp9",
            family: Family::Vp9,
        },
        _ => VideoEnc {
            vendor: Vendor::Cpu,
            name: "libx264",
            family: Family::H264,
        },
    }
}

/// Pick the fastest working encoder for the format: probe NVIDIA, then AMD, then
/// Intel hardware; fall back to CPU. Result is cached per encoder in hw_ok.
fn pick_encoder(state: &AppState, ff: &Path, format: &str) -> VideoEnc {
    let (fam, cands): (Family, &[(Vendor, &'static str)]) = match format {
        "mp4_h265" => (
            Family::Hevc,
            &[
                (Vendor::Nvenc, "hevc_nvenc"),
                (Vendor::Amf, "hevc_amf"),
                (Vendor::Qsv, "hevc_qsv"),
            ],
        ),
        // av1_amf is left out on purpose: its QP scale differs (0-255) and we
        // can't verify it, so AMD AV1 falls back to CPU rather than risk bad output
        "mp4_av1" => (
            Family::Av1,
            &[(Vendor::Nvenc, "av1_nvenc"), (Vendor::Qsv, "av1_qsv")],
        ),
        _ => return cpu_encoder(format),
    };
    for (v, name) in cands {
        if hw_ok(state, ff, name) {
            return VideoEnc {
                vendor: *v,
                name,
                family: fam,
            };
        }
    }
    cpu_encoder(format)
}

/// Constant-quality number for a hardware encoder (roughly a CRF; lower = better).
fn quality_number(fam: Family, quality: &str) -> String {
    let n = match (fam, quality) {
        (Family::Av1, "high") => 27,
        (Family::Av1, "small") => 42,
        (Family::Av1, _) => 33,
        (_, "high") => 23,
        (_, "small") => 33,
        (_, _) => 28,
    };
    n.to_string()
}

/// Hardware constant-quality args (`-c:v <enc> ...`), vendor-specific.
fn hw_quality_args(venc: &VideoEnc, quality: &str) -> Vec<String> {
    let q = quality_number(venc.family, quality);
    let name = venc.name.to_string();
    let v = |s: &str| s.to_string();
    match venc.vendor {
        Vendor::Nvenc => vec![
            v("-c:v"),
            name,
            v("-preset"),
            v("p6"),
            v("-rc"),
            v("vbr"),
            v("-cq"),
            q,
            v("-b:v"),
            v("0"),
        ],
        Vendor::Qsv => vec![
            v("-c:v"),
            name,
            v("-preset"),
            v("medium"),
            v("-global_quality"),
            q,
        ],
        Vendor::Amf => vec![
            v("-c:v"),
            name,
            v("-quality"),
            v("quality"),
            v("-rc"),
            v("cqp"),
            v("-qp_i"),
            q.clone(),
            v("-qp_p"),
            q.clone(),
            v("-qp_b"),
            q,
        ],
        Vendor::Cpu => vec![],
    }
}

/// Hardware bitrate (target-size) args, vendor-specific single-pass VBR.
fn hw_bitrate_args(venc: &VideoEnc, vk: i64) -> Vec<String> {
    let name = venc.name.to_string();
    let vb = format!("{vk}k");
    let mx = format!("{}k", (vk as f64 * 1.2).round() as i64);
    let bf = format!("{}k", vk * 2);
    let v = |s: &str| s.to_string();
    match venc.vendor {
        Vendor::Nvenc => vec![
            v("-c:v"),
            name,
            v("-preset"),
            v("p6"),
            v("-rc"),
            v("vbr"),
            v("-b:v"),
            vb,
            v("-maxrate"),
            mx,
            v("-bufsize"),
            bf,
            v("-multipass"),
            v("fullres"),
        ],
        Vendor::Qsv => vec![v("-c:v"), name, v("-b:v"), vb, v("-maxrate"), mx],
        Vendor::Amf => vec![
            v("-c:v"),
            name,
            v("-rc"),
            v("vbr_peak"),
            v("-b:v"),
            vb,
            v("-maxrate"),
            mx,
        ],
        Vendor::Cpu => vec![],
    }
}

// ---------------------------------------------------------------------------
// commands: ffmpeg availability + download
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct FfmpegStatus {
    present: bool,
    on_path: bool,
    ffmpeg: Option<String>,
}

// NOTE: heavy/blocking commands are `async` - sync Tauri commands run on the
// MAIN thread and freeze the UI - and hand their work to `run_blocking`.
#[tauri::command]
async fn check_ffmpeg(app: AppHandle) -> Result<FfmpegStatus, String> {
    run_blocking(move || {
        let state = app.state::<AppState>();
        let (m, p) = locate_tools();
        let from_path = m.as_ref().is_some_and(|p| !p.starts_with(bin_dir()));
        let present = m.is_some() && p.is_some();
        *state.ffmpeg.lock().unwrap() = m.clone();
        *state.ffprobe.lock().unwrap() = p;
        Ok(FfmpegStatus {
            present,
            on_path: from_path,
            ffmpeg: m.map(|p| p.to_string_lossy().to_string()),
        })
    })
    .await
}

#[tauri::command]
fn download_ffmpeg(app: AppHandle) {
    std::thread::spawn(move || {
        if let Err(e) = do_download(&app) {
            let _ = app.emit(
                "setup",
                serde_json::json!({ "stage": "error", "message": e }),
            );
        }
    });
}

/// Linux and macOS get FFmpeg from a package manager, so there is nothing to
/// download - just adopt what's already installed.
#[cfg(not(windows))]
fn do_download(app: &AppHandle) -> Result<(), String> {
    let emit = |stage: &str, percent: f64, msg: &str| {
        let _ = app.emit(
            "setup",
            serde_json::json!({ "stage": stage, "percent": percent, "message": msg }),
        );
    };

    emit("download", 0.0, "Looking for FFmpeg…");
    let (ffmpeg, ffprobe) = locate_tools();
    let (Some(ffmpeg), Some(ffprobe)) = (ffmpeg, ffprobe) else {
        return Err("Install FFmpeg and FFprobe with your package manager, then try again.".into());
    };
    let state = app.state::<AppState>();
    *state.ffmpeg.lock().unwrap() = Some(ffmpeg);
    *state.ffprobe.lock().unwrap() = Some(ffprobe);
    emit("done", 100.0, "Using your system FFmpeg ✨");
    Ok(())
}

#[cfg(windows)]
fn do_download(app: &AppHandle) -> Result<(), String> {
    let emit = |stage: &str, percent: f64, msg: &str| {
        let _ = app.emit(
            "setup",
            serde_json::json!({ "stage": stage, "percent": percent, "message": msg }),
        );
    };

    let state = app.state::<AppState>();
    let _setup = state.tool_setup.lock().unwrap();
    emit("download", 0.0, "Reaching out for FFmpeg…");
    let marker = tools::install(&bin_dir(), tools::FFMPEG, |pct| {
        emit("download", pct, "Downloading FFmpeg…")
    })?;
    *state.ffmpeg.lock().unwrap() = Some(bin_dir().join("ffmpeg.exe"));
    *state.ffprobe.lock().unwrap() = Some(bin_dir().join("ffprobe.exe"));
    state.hw_cache.lock().unwrap().clear();
    let _ = std::fs::write(marker_path(), marker);
    emit("done", 100.0, "FFmpeg ready ✨");
    Ok(())
}

// ---------------------------------------------------------------------------
// command: check for an FFmpeg update (BtbN rolling build)
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn marker_path() -> PathBuf {
    bin_dir().join("ffmpeg_release.txt")
}

#[derive(Serialize)]
struct UpdateInfo {
    available: bool,
    current: String,
    latest: String,
}

/// The distro's package manager owns FFmpeg here, so Meowverter never has an
/// update to offer - it just reports the build it is using.
#[cfg(not(windows))]
#[tauri::command]
async fn check_ffmpeg_update(app: AppHandle) -> Result<UpdateInfo, String> {
    run_blocking(move || {
        let state = app.state::<AppState>();
        let current = stored_ffmpeg(&state)
            .ok()
            .and_then(|ff| new_cmd(&ff).arg("-version").output().ok())
            .and_then(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .next()
                    .map(|l| l.trim().to_string())
            })
            .unwrap_or_default();
        Ok(UpdateInfo {
            available: false,
            latest: current.clone(),
            current,
        })
    })
    .await
}

#[cfg(windows)]
#[tauri::command]
async fn check_ffmpeg_update() -> Result<UpdateInfo, String> {
    run_blocking(|| {
        let latest = tools::marker()?;
        let stored = std::fs::read_to_string(marker_path())
            .unwrap_or_default()
            .trim()
            .to_string();
        if stored.is_empty() {
            // pre-installed / first run: adopt the current build as the baseline, don't nag
            let _ = std::fs::write(marker_path(), &latest);
            return Ok(UpdateInfo {
                available: false,
                current: latest.clone(),
                latest,
            });
        }
        let available = !latest.is_empty() && latest != stored;
        Ok(UpdateInfo {
            available,
            current: stored,
            latest,
        })
    })
    .await
}

// ---------------------------------------------------------------------------
// command: probe media
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct MediaInfo {
    duration: f64,
    width: u32,
    height: u32,
    vcodec: String,
    acodec: String,
    fps: f64,
    has_audio: bool,
    has_video: bool,
    size_bytes: u64,
}

fn parse_fps(s: &str) -> f64 {
    if let Some((a, b)) = s.split_once('/') {
        let a: f64 = a.parse().unwrap_or(0.0);
        let b: f64 = b.parse().unwrap_or(1.0);
        if b != 0.0 {
            return a / b;
        }
    }
    s.parse().unwrap_or(0.0)
}

#[tauri::command]
async fn probe(app: AppHandle, path: String) -> Result<MediaInfo, String> {
    run_blocking(move || probe_media(&app.state::<AppState>(), &path)).await
}

fn probe_media(state: &AppState, path: &str) -> Result<MediaInfo, String> {
    local_media(path)?;
    let ffprobe = stored_ffprobe(state)?;
    let out = new_cmd(&ffprobe)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-protocol_whitelist", "file",
            "-show_entries",
            "format=duration,size:stream=codec_type,codec_name,width,height,avg_frame_rate,r_frame_rate:stream_disposition=attached_pic",
        ])
        .arg(path)
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "ffprobe failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;

    let mut info = MediaInfo {
        duration: 0.0,
        width: 0,
        height: 0,
        vcodec: String::new(),
        acodec: String::new(),
        fps: 0.0,
        has_audio: false,
        has_video: false,
        size_bytes: 0,
    };

    if let Some(fmt) = v.get("format") {
        info.duration = fmt
            .get("duration")
            .and_then(|d| d.as_str())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0);
        info.size_bytes = fmt
            .get("size")
            .and_then(|d| d.as_str())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
    }

    if let Some(streams) = v.get("streams").and_then(|s| s.as_array()) {
        for s in streams {
            match s.get("codec_type").and_then(|c| c.as_str()) {
                Some("video") if !info.has_video && s["disposition"]["attached_pic"] != 1 => {
                    info.has_video = true;
                    info.width = s.get("width").and_then(|w| w.as_u64()).unwrap_or(0) as u32;
                    info.height = s.get("height").and_then(|h| h.as_u64()).unwrap_or(0) as u32;
                    info.vcodec = s
                        .get("codec_name")
                        .and_then(|c| c.as_str())
                        .unwrap_or("")
                        .to_string();
                    let fr = s
                        .get("avg_frame_rate")
                        .and_then(|c| c.as_str())
                        .filter(|x| *x != "0/0")
                        .or_else(|| s.get("r_frame_rate").and_then(|c| c.as_str()))
                        .unwrap_or("0/1");
                    info.fps = parse_fps(fr);
                }
                Some("audio") if !info.has_audio => {
                    info.has_audio = true;
                    info.acodec = s
                        .get("codec_name")
                        .and_then(|c| c.as_str())
                        .unwrap_or("")
                        .to_string();
                }
                _ => {}
            }
        }
    }
    Ok(info)
}

// ---------------------------------------------------------------------------
// command: thumbnail (single frame at a timestamp, for the trim preview)
// ---------------------------------------------------------------------------

/// `height` is the preview's on-screen height in device pixels. The frame is
/// scaled to it (never above the source) so the big preview stays sharp
/// instead of stretching a small frame; without it, frames are 480 wide.
#[tauri::command]
async fn thumbnail(
    app: AppHandle,
    path: String,
    time: f64,
    height: Option<u32>,
) -> Result<String, String> {
    run_blocking(move || grab_frame(&app.state::<AppState>(), &path, time, height)).await
}

fn thumbnail_scale(height: Option<u32>) -> String {
    match height {
        Some(h) if h >= 16 => format!(
            "scale=-2:'trunc(min(ih,{})/2)*2':flags=lanczos",
            h.min(2160)
        ),
        _ => "scale=480:-2:flags=lanczos".to_string(),
    }
}

fn grab_frame(
    state: &AppState,
    path: &str,
    time: f64,
    height: Option<u32>,
) -> Result<String, String> {
    let ff = stored_ffmpeg(state)?;
    local_media(path)?;
    let t = time.max(0.0);
    let out = new_cmd(&ff)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-ss",
            &format!("{t:.3}"),
            "-protocol_whitelist",
            "file",
            "-i",
            path,
            "-an",
            "-sn",
            "-frames:v",
            "1",
            "-vf",
            &thumbnail_scale(height),
            "-q:v",
            "5",
            "-f",
            "image2",
            "-c:v",
            "mjpeg",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err(format!(
            "thumbnail failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&out.stdout);
    Ok(format!("data:image/jpeg;base64,{b64}"))
}

// ---------------------------------------------------------------------------
// command: estimate GIF size (encode a short sample, scale by frame count)
// ---------------------------------------------------------------------------

/// GIF filtergraph. Quality 1..5 trades palette colours + dithering for file size.
fn gif_vf(fps: f64, h: i32, quality: i64) -> String {
    let q = if quality == 0 { 3 } else { quality.clamp(1, 5) };
    let colors = match q {
        1 => 64,
        2 => 128,
        3 => 192,
        4 => 256,
        _ => 256,
    };
    let dither = match q {
        1 => "none",
        2 => "bayer:bayer_scale=4",
        3 => "bayer:bayer_scale=3",
        4 => "bayer:bayer_scale=2",
        _ => "sierra2_4a",
    };
    format!(
        "fps={fps},scale=-2:{h}:flags=lanczos,split[a][b];[a]palettegen=max_colors={colors}:stats_mode=diff[p];[b][p]paletteuse=dither={dither}"
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GifEstOpts {
    input: String,
    #[serde(default)]
    resolution: String,
    #[serde(default)]
    fps: f64,
    #[serde(default)]
    start: f64,
    #[serde(default)]
    duration: f64,
    #[serde(default)]
    gif_quality: i64,
}

#[tauri::command]
async fn estimate_gif(app: AppHandle, opts: GifEstOpts) -> Result<u64, String> {
    run_blocking(move || gif_estimate(&app.state::<AppState>(), &opts)).await
}

fn gif_estimate(state: &AppState, opts: &GifEstOpts) -> Result<u64, String> {
    let ff = stored_ffmpeg(state)?;
    local_media(&opts.input)?;
    let fps = if opts.fps > 0.0 {
        opts.fps.clamp(5.0, 50.0)
    } else {
        15.0
    };
    let full = opts.duration.max(0.1);
    let sample = full.min(2.0);
    let h = match opts.resolution.as_str() {
        "source" | "" => 360,
        q => q.parse::<i32>().unwrap_or(360).clamp(16, 480),
    };
    let vf = gif_vf(fps, h, opts.gif_quality);
    let tmp = tempfile::Builder::new()
        .suffix(".gif")
        .tempfile()
        .map_err(|e| e.to_string())?
        .into_temp_path();
    let out = new_cmd(&ff)
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-ss",
            &format!("{:.3}", opts.start.max(0.0)),
            "-t",
            &format!("{:.3}", sample),
            "-protocol_whitelist",
            "file",
            "-i",
            &opts.input,
            "-vf",
            &vf,
            "-loop",
            "0",
            "-an",
        ])
        .arg(&tmp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "gif estimate failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let sample_bytes = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
    let _ = std::fs::remove_file(&tmp);
    if sample_bytes == 0 {
        return Err("gif estimate produced no output".into());
    }
    // subtract the fixed header/palette overhead before scaling, add it back once
    let overhead: u64 = 1024;
    let per = sample_bytes.saturating_sub(overhead) as f64;
    let est = (per * (full / sample)).round() as u64 + overhead;
    Ok(est)
}

// ---------------------------------------------------------------------------
// command: VMAF quality score (output vs source)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VmafOpts {
    reference: String, // source file
    distorted: String, // converted output
    #[serde(default)]
    ref_start: f64, // where the output begins in the source (trim start)
    #[serde(default)]
    seconds: f64, // sample length cap
}

#[tauri::command]
async fn vmaf(app: AppHandle, opts: VmafOpts) -> Result<f64, String> {
    run_blocking(move || vmaf_score(&app.state::<AppState>(), &opts)).await
}

fn vmaf_score(state: &AppState, opts: &VmafOpts) -> Result<f64, String> {
    let ff = stored_ffmpeg(state)?;
    local_media(&opts.reference)?;
    local_media(&opts.distorted)?;
    let fp = stored_ffprobe(state)?;
    // output dimensions - reference is scaled to match so VMAF can compare frame-for-frame
    let dout = new_cmd(&fp)
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
        ])
        .arg(&opts.distorted)
        .stderr(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    let dims = String::from_utf8_lossy(&dout.stdout);
    let mut it = dims.trim().split(',');
    let w: i64 = it.next().and_then(|x| x.trim().parse().ok()).unwrap_or(0);
    let h: i64 = it.next().and_then(|x| x.trim().parse().ok()).unwrap_or(0);
    if w == 0 || h == 0 {
        return Err("couldn't read output dimensions".into());
    }
    let sample = if opts.seconds > 0.0 {
        opts.seconds
    } else {
        20.0
    };
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let lavfi = format!(
        "[0:v]setpts=PTS-STARTPTS[d];[1:v]scale={w}:{h}:flags=bicubic,setpts=PTS-STARTPTS[r];[d][r]libvmaf=n_threads={threads}"
    );
    let out = new_cmd(&ff)
        .args([
            "-hide_banner",
            "-ss",
            "0",
            "-t",
            &format!("{sample:.3}"),
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(&opts.distorted)
        .args([
            "-ss",
            &format!("{:.3}", opts.ref_start.max(0.0)),
            "-t",
            &format!("{sample:.3}"),
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(&opts.reference)
        .args(["-lavfi", &lavfi, "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| e.to_string())?;
    let s = String::from_utf8_lossy(&out.stderr);
    for line in s.lines() {
        if let Some(p) = line.split("VMAF score:").nth(1) {
            if let Ok(v) = p.trim().parse::<f64>() {
                return Ok(v);
            }
        }
    }
    Err("VMAF couldn't be computed for this file".into())
}

// ---------------------------------------------------------------------------
// command: convert
// ---------------------------------------------------------------------------

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ConvertOpts {
    input: String,
    output: String,
    mode: String, // "video" | "audio" | "gif" | "discord"
    #[serde(default)]
    resolution: String, // "source" | "2160" | "1440" | "1080" | "720" | "480" | "360"
    #[serde(default)]
    format: String, // "mp4_h264" | "mp4_h265" | "webm" | "mkv"
    #[serde(default)]
    quality: String, // "high" | "balanced" | "small"
    #[serde(default)]
    target_size_mb: Option<f64>,
    #[serde(default)]
    trim_start: Option<f64>,
    #[serde(default)]
    trim_end: Option<f64>,
    #[serde(default)]
    fps: Option<f64>,
    #[serde(default)]
    audio_format: String, // "mp3" | "m4a" | "wav"
    #[serde(default)]
    gif_quality: i64, // 1..5 (palette colours + dither)
    #[serde(default)]
    total_duration: f64, // duration (after trim) for progress %, seconds
    #[serde(default)]
    silent: bool, // suppress the per-file done notification (batch)
    #[serde(default)]
    delete_original: bool, // on success: original -> Recycle Bin, output takes its name
    /// Set by `apply_discord_mode`, never by the UI: a size-capped clip made
    /// to play inline in Discord.
    #[serde(skip)]
    discord: bool,
}

/// How far under the chosen size a Discord clip aims. Two-pass x264 lands
/// within a percent or two and MP4 adds a little on top; a clip that ends up
/// even a byte over Discord's limit can't be posted at all.
const DISCORD_SIZE_MARGIN: f64 = 0.95;

/// Discord mode is a video convert with everything but the size decided:
/// H.264 + AAC in an MP4 with faststart (the one combination that plays
/// inline in the desktop app, on phones and in the browser), the source's own
/// resolution and frame rate, and a two-pass encode to the chosen size.
fn apply_discord_mode(o: &mut ConvertOpts) {
    if o.mode != "discord" {
        return;
    }
    let mb = o.target_size_mb.filter(|mb| *mb > 0.0).unwrap_or(10.0);
    o.mode = "video".into();
    o.discord = true;
    o.format = "mp4_h264".into();
    o.resolution = "source".into();
    o.fps = None;
    o.target_size_mb = Some(mb * DISCORD_SIZE_MARGIN);
}

/// Audio bitrate for a Discord clip: a tight size goes to the picture first.
fn discord_audio_kbps(total_kbps: f64) -> f64 {
    if total_kbps >= 2000.0 {
        128.0
    } else if total_kbps >= 600.0 {
        96.0
    } else {
        64.0
    }
}

struct Codec {
    venc: &'static str,
    aenc: &'static str,
    pix: bool, // force yuv420p
    faststart: bool,
    pass_fmt: &'static str,
    extra: Vec<&'static str>,
}

fn codec_for(format: &str) -> Codec {
    match format {
        "mp4_h265" => Codec {
            venc: "libx265",
            aenc: "aac",
            pix: true,
            faststart: true,
            pass_fmt: "mp4",
            extra: vec!["-tag:v", "hvc1"],
        },
        "mp4_av1" => Codec {
            venc: "libsvtav1",
            aenc: "aac",
            pix: true,
            faststart: true,
            pass_fmt: "mp4",
            extra: vec![],
        },
        "webm" => Codec {
            venc: "libvpx-vp9",
            aenc: "libopus",
            pix: false,
            faststart: false,
            pass_fmt: "webm",
            // row-mt + a practical speed level - VP9 defaults to cpu-used 0 (glacial)
            extra: vec!["-row-mt", "1", "-deadline", "good", "-cpu-used", "4"],
        },
        "mkv" => Codec {
            venc: "libx265",
            aenc: "aac",
            pix: true,
            faststart: false,
            pass_fmt: "matroska",
            extra: vec![],
        },
        _ => Codec {
            venc: "libx264",
            aenc: "aac",
            pix: true,
            faststart: true,
            pass_fmt: "mp4",
            extra: vec![],
        },
    }
}

fn crf_for(format: &str, quality: &str) -> &'static str {
    match (format, quality) {
        ("webm", "high") => "24",
        ("webm", "small") => "37",
        ("webm", _) => "31",
        ("mp4_h265", "high") => "21",
        ("mp4_h265", "small") => "30",
        ("mp4_h265", _) => "26",
        ("mp4_av1", "high") => "28",
        ("mp4_av1", "small") => "45",
        ("mp4_av1", _) => "35",
        (_, "high") => "18",
        (_, "small") => "27",
        (_, _) => "22",
    }
}

fn input_args(o: &ConvertOpts, gpu_decode: bool) -> Vec<String> {
    let mut a: Vec<String> = vec!["-y".into(), "-hide_banner".into(), "-nostdin".into()];
    if gpu_decode {
        a.extend(
            ["-hwaccel", "cuda", "-hwaccel_output_format", "cuda"]
                .iter()
                .map(|s| s.to_string()),
        );
    }
    if let Some(s) = o.trim_start {
        if s > 0.0 {
            a.push("-ss".into());
            a.push(format!("{s:.3}"));
        }
    }
    a.extend(["-protocol_whitelist".into(), "file".into()]);
    a.push("-i".into());
    a.push(o.input.clone());
    match (o.trim_start, o.trim_end) {
        (Some(s), Some(e)) if e > s => {
            a.push("-t".into());
            a.push(format!("{:.3}", e - s));
        }
        (None, Some(e)) if e > 0.0 => {
            a.push("-t".into());
            a.push(format!("{e:.3}"));
        }
        _ => {}
    }
    // Tag the output so other tools/AIs can tell the file was optimized by
    // Meowverter. `comment` survives every container (incl. MP4); the custom
    // `meowverter` tag additionally survives WebM/MKV/MP3. These are output
    // options (they sit after -i), so they apply to the converted file.
    // Discard input author, comment, location and other media tags.
    a.extend([
        "-map_metadata".into(),
        "-1".into(),
        "-map_metadata:s".into(),
        "-1".into(),
        "-map_chapters".into(),
        "-1".into(),
    ]);
    let ver = env!("CARGO_PKG_VERSION");
    a.push("-metadata".into());
    a.push(format!("comment=Optimized with Meowverter {ver}"));
    a.push("-metadata".into());
    a.push(format!("meowverter={ver}"));
    a
}

/// A first pass only needs its stats file; its video goes to the null device.
/// (A literal "NUL" elsewhere is an ordinary file name, so pass 1 would write
/// a full-size throwaway video into the working directory.)
#[cfg(windows)]
const NULL_OUTPUT: &str = "NUL";
#[cfg(not(windows))]
const NULL_OUTPUT: &str = "/dev/null";

// Each job owns a private temporary directory including all codec stats.
fn passlog_base(output: &str) -> PathBuf {
    Path::new(output).with_file_name("stats")
}

fn scale_filter(res: &str) -> Option<String> {
    scale_filter_named(res, "scale")
}
fn scale_filter_named(res: &str, name: &str) -> Option<String> {
    if res.is_empty() || res == "source" {
        None
    } else {
        Some(format!("{name}=-2:{res}"))
    }
}

/// Build one or more passes (each a full ffmpeg arg vector).
fn build_passes(
    o: &ConvertOpts,
    venc: VideoEnc,
    gpu_decode: bool,
) -> Result<Vec<Vec<String>>, String> {
    if !valid_resolution(&o.resolution) {
        return Err("Unsupported resolution".into());
    }
    let progress = ["-progress", "pipe:1", "-nostats"];

    match o.mode.as_str() {
        "audio" => {
            let mut a = input_args(o, false);
            a.push("-vn".into());
            match o.audio_format.as_str() {
                "wav" => {
                    a.push("-c:a".into());
                    a.push("pcm_s16le".into());
                }
                "m4a" => {
                    a.extend(
                        ["-c:a", "aac", "-b:a", "192k"]
                            .iter()
                            .map(|s| s.to_string()),
                    );
                }
                _ => {
                    a.extend(
                        ["-c:a", "libmp3lame", "-b:a", "192k"]
                            .iter()
                            .map(|s| s.to_string()),
                    );
                }
            }
            a.extend(progress.iter().map(|s| s.to_string()));
            a.push(o.output.clone());
            Ok(vec![a])
        }

        "gif" => {
            let fps = o.fps.unwrap_or(15.0).clamp(5.0, 50.0);
            let h = match o.resolution.as_str() {
                "source" | "" => 360,
                other => other.parse::<i32>().unwrap_or(360).clamp(16, 480),
            };
            let vf = gif_vf(fps, h, o.gif_quality);
            let mut a = input_args(o, false);
            a.push("-vf".into());
            a.push(vf);
            a.push("-loop".into());
            a.push("0".into());
            a.push("-an".into());
            a.extend(progress.iter().map(|s| s.to_string()));
            a.push(o.output.clone());
            Ok(vec![a])
        }

        _ => {
            // video
            let c = codec_for(&o.format);
            let vf = scale_filter(&o.resolution);
            let hw = venc.vendor != Vendor::Cpu;
            // full NVDEC -> scale_cuda -> NVENC pipeline (NVIDIA only)
            let use_cuda = venc.vendor == Vendor::Nvenc && gpu_decode;
            let svtav1 = venc.name == "libsvtav1";

            if let Some(mb) = o.target_size_mb {
                // compress-to-size with a computed bitrate
                let dur = o.total_duration.max(0.1);
                let total_kbps = mb * 8192.0 / dur;
                let audio_kbps = if o.discord {
                    discord_audio_kbps(total_kbps)
                } else if c.aenc == "libopus" {
                    96.0
                } else {
                    128.0
                };
                let video_kbps = (total_kbps - audio_kbps).max(80.0);
                let vk = video_kbps.round() as i64;
                let vb = format!("{vk}k");

                if hw {
                    // single-pass hardware VBR to the target bitrate
                    let mut a = input_args(o, use_cuda);
                    let sc = if use_cuda {
                        scale_filter_named(&o.resolution, "scale_cuda")
                    } else {
                        vf.clone()
                    };
                    if let Some(f) = &sc {
                        a.push("-vf".into());
                        a.push(f.clone());
                    }
                    a.extend(hw_bitrate_args(&venc, vk));
                    a.extend(c.extra.iter().map(|s| s.to_string())); // container tag (hvc1 for hevc)
                    if !use_cuda {
                        a.push("-pix_fmt".into());
                        a.push("yuv420p".into());
                    }
                    a.push("-c:a".into());
                    a.push(c.aenc.into());
                    a.push("-b:a".into());
                    a.push(format!("{}k", audio_kbps as i64));
                    if c.faststart {
                        a.extend(["-movflags", "+faststart"].iter().map(|s| s.to_string()));
                    }
                    a.extend(progress.iter().map(|s| s.to_string()));
                    a.push(o.output.clone());
                    return Ok(vec![a]);
                }

                if svtav1 {
                    // CPU AV1: single-pass VBR (svtav1 two-pass is finicky)
                    let mut a = input_args(o, false);
                    if let Some(f) = &vf {
                        a.push("-vf".into());
                        a.push(f.clone());
                    }
                    a.extend(
                        ["-c:v", "libsvtav1", "-preset", "8", "-b:v"]
                            .iter()
                            .map(|s| s.to_string()),
                    );
                    a.push(vb);
                    a.extend(
                        ["-pix_fmt", "yuv420p", "-c:a"]
                            .iter()
                            .map(|s| s.to_string()),
                    );
                    a.push(c.aenc.into());
                    a.push("-b:a".into());
                    a.push(format!("{}k", audio_kbps as i64));
                    a.extend(["-movflags", "+faststart"].iter().map(|s| s.to_string()));
                    a.extend(progress.iter().map(|s| s.to_string()));
                    a.push(o.output.clone());
                    return Ok(vec![a]);
                }

                let logf = passlog_base(&o.output).to_string_lossy().to_string();

                let mut p1 = input_args(o, false);
                if let Some(f) = &vf {
                    p1.push("-vf".into());
                    p1.push(f.clone());
                }
                p1.push("-c:v".into());
                p1.push(c.venc.into());
                p1.push("-b:v".into());
                p1.push(vb.clone());
                p1.extend(c.extra.iter().map(|s| s.to_string()));
                p1.extend(["-pass", "1", "-passlogfile"].iter().map(|s| s.to_string()));
                p1.push(logf.clone());
                if c.pix {
                    p1.extend(["-pix_fmt".into(), "yuv420p".into()]);
                }
                p1.push("-an".into());
                p1.push("-f".into());
                p1.push(c.pass_fmt.into());
                p1.extend(progress.iter().map(|s| s.to_string()));
                p1.push(NULL_OUTPUT.into());

                let mut p2 = input_args(o, false);
                if let Some(f) = &vf {
                    p2.push("-vf".into());
                    p2.push(f.clone());
                }
                p2.push("-c:v".into());
                p2.push(c.venc.into());
                p2.push("-b:v".into());
                p2.push(vb);
                if c.pix {
                    p2.push("-pix_fmt".into());
                    p2.push("yuv420p".into());
                }
                p2.extend(c.extra.iter().map(|s| s.to_string()));
                p2.extend(["-pass", "2", "-passlogfile"].iter().map(|s| s.to_string()));
                p2.push(logf);
                p2.push("-c:a".into());
                p2.push(c.aenc.into());
                p2.push("-b:a".into());
                p2.push(format!("{}k", audio_kbps as i64));
                if c.faststart {
                    p2.push("-movflags".into());
                    p2.push("+faststart".into());
                }
                p2.extend(progress.iter().map(|s| s.to_string()));
                p2.push(o.output.clone());

                Ok(vec![p1, p2])
            } else {
                if hw {
                    // hardware constant-quality encode
                    let mut a = input_args(o, use_cuda);
                    let sc = if use_cuda {
                        scale_filter_named(&o.resolution, "scale_cuda")
                    } else {
                        vf.clone()
                    };
                    if let Some(f) = &sc {
                        a.push("-vf".into());
                        a.push(f.clone());
                    }
                    a.extend(hw_quality_args(&venc, &o.quality));
                    a.extend(c.extra.iter().map(|s| s.to_string())); // container tag (hvc1 for hevc)
                    if !use_cuda {
                        a.push("-pix_fmt".into());
                        a.push("yuv420p".into());
                    }
                    a.push("-c:a".into());
                    a.push(c.aenc.into());
                    a.push("-b:a".into());
                    a.push("160k".into());
                    if c.faststart {
                        a.extend(["-movflags", "+faststart"].iter().map(|s| s.to_string()));
                    }
                    a.extend(progress.iter().map(|s| s.to_string()));
                    a.push(o.output.clone());
                    return Ok(vec![a]);
                }
                // CPU quality (CRF) single pass
                let crf = crf_for(&o.format, &o.quality);
                let mut a = input_args(o, false);
                if let Some(f) = &vf {
                    a.push("-vf".into());
                    a.push(f.clone());
                }
                a.push("-c:v".into());
                a.push(c.venc.into());
                if c.venc == "libvpx-vp9" {
                    a.extend(["-b:v", "0"].iter().map(|s| s.to_string()));
                } else if svtav1 {
                    a.extend(["-preset", "8"].iter().map(|s| s.to_string()));
                } else {
                    a.extend(["-preset", "medium"].iter().map(|s| s.to_string()));
                }
                a.push("-crf".into());
                a.push(crf.into());
                if c.pix {
                    a.push("-pix_fmt".into());
                    a.push("yuv420p".into());
                }
                a.extend(c.extra.iter().map(|s| s.to_string()));
                a.push("-c:a".into());
                a.push(c.aenc.into());
                a.push("-b:a".into());
                a.push(if c.aenc == "libopus" {
                    "128k".into()
                } else {
                    "160k".into()
                });
                if c.faststart {
                    a.push("-movflags".into());
                    a.push("+faststart".into());
                }
                a.extend(progress.iter().map(|s| s.to_string()));
                a.push(o.output.clone());
                Ok(vec![a])
            }
        }
    }
}

/// Settles which encoder `format` will use while the user is still choosing
/// settings. The first hardware probe spins up the GPU (~0.4 s on NVENC), and
/// doing it here means Convert starts right away; the answer is cached.
#[tauri::command]
async fn prepare_encoder(app: AppHandle, format: String) -> Result<(), String> {
    run_blocking(move || {
        let state = app.state::<AppState>();
        let ffmpeg = stored_ffmpeg(&state)?;
        pick_encoder(&state, &ffmpeg, &format);
        Ok(())
    })
    .await
}

#[tauri::command]
fn cancel_convert(state: State<AppState>) {
    request_cancel(&state);
}

fn request_cancel(state: &AppState) {
    *state.cancel.lock().unwrap() = true;
    if let Some(child) = state.child.lock().unwrap().as_mut() {
        kill_tree(child);
    }
}

fn available_output_path(requested: &str) -> String {
    let path = Path::new(requested);
    if !path.exists() {
        return requested.to_string();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    for n in 2..10_000 {
        let name = if ext.is_empty() {
            format!("{stem}_{n}")
        } else {
            format!("{stem}_{n}.{ext}")
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate.to_string_lossy().to_string();
        }
    }
    requested.to_string()
}

fn stage_output(opts: &ConvertOpts) -> Result<(tempfile::TempDir, PathBuf), String> {
    let path = Path::new(&opts.output);
    let ext = match opts.mode.as_str() {
        "video" => match opts.format.as_str() {
            "webm" => "webm",
            "mkv" => "mkv",
            "mp4_h265" | "mp4_h264" | "mp4_av1" | "" => "mp4",
            _ => return Err("Unknown video format".into()),
        },
        "gif" => "gif",
        "audio" => match opts.audio_format.as_str() {
            "mp3" | "" => "mp3",
            "wav" => "wav",
            "m4a" => "m4a",
            _ => return Err("Unknown audio format".into()),
        },
        _ => return Err("Unknown mode".into()),
    };
    if !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case(ext))
    {
        return Err(format!("Choose a destination ending in .{ext}"));
    }
    let folder = path.parent().ok_or("Missing destination folder")?;
    std::fs::create_dir_all(folder).map_err(|e| format!("Cannot create destination: {e}"))?;
    let dir = tempfile::Builder::new()
        .prefix(".meowverter-")
        .tempdir_in(folder)
        .map_err(|e| e.to_string())?;
    let partial = dir.path().join(format!("output.part.{ext}"));
    Ok((dir, partial))
}

/// Deletes the unfinished output when a convert ends without `keep()` -
/// whichever way it ends: cancelled, failed, or a panic on the worker thread.
struct PartialOutput<'a> {
    state: &'a AppState,
    path: PathBuf,
    armed: bool,
}

impl<'a> PartialOutput<'a> {
    fn new(state: &'a AppState, path: PathBuf) -> Self {
        *state.partial.lock().unwrap() = Some(path.clone());
        PartialOutput {
            state,
            path,
            armed: true,
        }
    }

    fn keep(&mut self) {
        self.armed = false;
    }
}

impl Drop for PartialOutput<'_> {
    fn drop(&mut self) {
        *self.state.partial.lock().unwrap() = None;
        if self.armed {
            if self.path.is_dir() {
                let _ = std::fs::remove_dir_all(&self.path);
            } else {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

#[tauri::command]
async fn start_convert(app: AppHandle, opts: ConvertOpts) -> Result<(), String> {
    // probing a hardware encoder takes a moment, so this runs off the async workers too
    run_blocking(move || begin_convert(app, opts)).await
}

fn begin_convert<R: tauri::Runtime>(
    app: AppHandle<R>,
    mut opts: ConvertOpts,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    claim_job(&state)?;
    let reservation = ActiveJob(&state);
    let ffmpeg = stored_ffmpeg(&state)?;
    apply_discord_mode(&mut opts);
    if Path::new(&opts.input) == Path::new(&opts.output) {
        return Err("The output file must be different from the original.".into());
    }
    if !Path::new(&opts.input).is_file() {
        return Err(
            "The original file can't be found any more. Was it moved or renamed, or is its drive unplugged?"
                .into(),
        );
    }
    local_media(&opts.input)?;
    let source_stamp = file_stamp(Path::new(&opts.input)).ok();
    let (staging, partial) = stage_output(&opts)?;
    if opts
        .target_size_mb
        .is_some_and(|mb| !(0.0 < mb && mb <= 1_000_000.0))
    {
        return Err("Choose a valid target size.".into());
    }
    // Convert was pressed before the file's details arrived (or they couldn't
    // be read): find the length here. Without it the progress ring is
    // meaningless, and a target size would be spread over a tenth of a second.
    if opts.total_duration <= 0.11 {
        let full = probe_media(&state, &opts.input)
            .map(|info| info.duration)
            .unwrap_or(0.0);
        if full > 0.0 {
            let start = opts.trim_start.unwrap_or(0.0).max(0.0);
            let end = opts
                .trim_end
                .filter(|e| *e > start)
                .unwrap_or(full)
                .min(full);
            opts.total_duration = (end - start).max(0.1);
        }
    }
    let requested = available_output_path(&opts.output);
    let dur = opts.total_duration.max(0.1);

    // Pick the fastest working encoder for this machine, with a fallback chain:
    // hardware + GPU decode -> hardware + CPU decode (NVIDIA) -> CPU encoder.
    // If a "supported" hardware encoder still errors mid-encode, we step down.
    let cpu = cpu_encoder(&opts.format);
    let attempts: Vec<(VideoEnc, bool)> = if opts.mode != "video" {
        // audio/gif don't use the video encoder, so don't spend a GPU probe on it
        vec![(cpu, false)]
    } else {
        let chosen = pick_encoder(&state, &ffmpeg, &opts.format);
        if chosen.vendor == Vendor::Nvenc {
            vec![(chosen, true), (chosen, false), (cpu, false)]
        } else if chosen.vendor != Vendor::Cpu {
            vec![(chosen, false), (cpu, false)]
        } else {
            vec![(cpu, false)]
        }
    };

    // ffmpeg writes to the partial name; the real name appears only at the end

    let mut work = opts.clone();
    work.output = partial.to_string_lossy().to_string();

    // validate the first attempt builds before spawning
    build_passes(&work, attempts[0].0, attempts[0].1)?;
    // Transfer the reservation to the conversion thread. Cancellation during
    // probing must survive until the first pass.
    std::mem::forget(reservation);
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let active_job = ActiveJob(&state);
        let run = || -> serde_json::Value {
            // declared after the job guard so the stats files are gone before the
            // next job can start and write its own
            let _staging = staging;
            let mut unfinished = PartialOutput::new(&state, partial.clone());
            let fail = |message: String| serde_json::json!({"stage":"error","message":message});
            let mut attempt = 0;
            let mut size_round = 0;
            // Discord's limit in MB: the size picked, before the safety margin
            let discord_limit_mb = work
                .target_size_mb
                .filter(|_| work.discord)
                .map(|t| t / DISCORD_SIZE_MARGIN);
            let out_size = 'size: loop {
                loop {
                    let (venc, gpu_decode) = attempts[attempt];
                    let passes = match build_passes(&work, venc, gpu_decode) {
                        Ok(p) => p,
                        Err(e) => return fail(e),
                    };
                    let mut idx = 0;
                    let mut retry = false;
                    while idx < passes.len() {
                        if *state.cancel.lock().unwrap() {
                            return serde_json::json!({"stage":"cancelled"});
                        }
                        match run_pass(&app, &state, &ffmpeg, &passes[idx], dur, idx, passes.len())
                        {
                            Ok(true) => {
                                idx += 1;
                            } // finished this pass
                            Ok(false) => {
                                return serde_json::json!({"stage":"cancelled"});
                            }
                            Err(e) => {
                                // a hardware encoder that isn't truly usable fails here ->
                                // step down to the next attempt (which ends at the CPU
                                // encoder). Not for trouble another encoder would hit
                                // just the same: a vanished original, a full disk.
                                if idx == 0
                                    && e.retry
                                    && attempt + 1 < attempts.len()
                                    && Path::new(&work.input).is_file()
                                    && !*state.cancel.lock().unwrap()
                                {
                                    attempt += 1;
                                    retry = true;
                                    break;
                                }
                                return fail(e.message);
                            }
                        }
                    }
                    if retry {
                        continue;
                    }
                    break;
                }
                let out_size = std::fs::metadata(&partial).map(|m| m.len()).unwrap_or(0);
                if out_size == 0 {
                    return fail("FFmpeg finished without creating a usable output file.".into());
                }
                // A Discord clip over the limit can't be posted at all. Very busy
                // footage (grain, foliage, confetti) can push the encoder past its
                // target, so aim lower by the amount it missed and encode again.
                if let (Some(limit_mb), Some(target)) = (discord_limit_mb, work.target_size_mb) {
                    let limit = limit_mb * 1024.0 * 1024.0;
                    if out_size as f64 > limit {
                        if size_round >= 2 {
                            return fail(format!(
                            "This clip is too detailed to squeeze into {limit_mb:.0} MB at its full resolution. Try a bigger size or a shorter trim."
                        ));
                        }
                        size_round += 1;
                        work.target_size_mb = Some(target * limit / out_size as f64 * 0.95);
                        continue 'size;
                    }
                }
                break 'size out_size;
            };
            // The file is complete: get it onto the disk, then give it its real
            // name. The name is picked again here in case something else appeared
            // under it while the convert ran - nothing is ever overwritten.
            if let Err(e) = std::fs::OpenOptions::new()
                .write(true)
                .open(&partial)
                .and_then(|f| f.sync_all())
            {
                return fail(format!("Could not flush the converted file: {e}"));
            }
            if *state.cancel.lock().unwrap() {
                return serde_json::json!({"stage":"cancelled"});
            }
            let final_out = available_output_path(&requested);
            if let Err(e) = publish(&partial, Path::new(&final_out)) {
                return fail(format!(
                    "Could not save the converted file: {e}. Original kept."
                ));
            }
            unfinished.keep();
            let mut done = opts.clone();
            done.output = final_out.clone();
            if done.delete_original && source_stamp.is_some() {
                let valid = probe_media(&state, &final_out).is_ok_and(|info| {
                    let media = if done.mode == "audio" {
                        info.has_audio
                    } else {
                        info.has_video
                    };
                    media
                        && info.duration > 0.0
                        && (info.duration - dur).abs() <= (dur * 0.005).clamp(0.25, 1.0)
                });
                if valid && file_stamp(Path::new(&done.input)).ok() == source_stamp {
                    finish_delete_original(&done, out_size);
                }
            }
            let mut result =
                serde_json::json!({ "stage": "done", "output": final_out, "outputSize": out_size });
            if done.delete_original && Path::new(&done.input).exists() {
                result["warning"] = serde_json::json!(
                    "Original kept. The safety checks or the move to Trash did not succeed."
                );
            }
            result
        };
        let result = run();
        drop(active_job);
        let _ = app.emit("convert", &result);
        if !opts.silent && result["stage"] == "done" {
            notify(
                &app,
                "Conversion done",
                &leaf(result["output"].as_str().unwrap_or("")),
            );
        }
    });

    Ok(())
}

/// "Delete original" epilogue: after a VERIFIED successful convert, move the
/// source to the Recycle Bin (recoverable, never a hard delete). The converted
/// file KEEPS its "_Meowverter" name so you can always tell which files are
/// converted. Returns the (unchanged) output path.
fn finish_delete_original(opts: &ConvertOpts, out_size: u64) -> String {
    if opts.delete_original && out_size > 0 && opts.input != opts.output {
        let _ = trash::delete(&opts.input);
    }
    opts.output.clone()
}

/// File name only, for notifications.
fn leaf(path: &str) -> String {
    path.replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .to_string()
}

fn notify<R: tauri::Runtime>(app: &AppHandle<R>, title: &str, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    let _ = app.notification().builder().title(title).body(body).show();
}

/// Waits for the running child to exit and clears its slot. The slot is only
/// locked for an instant at a time: Cancel locks it from the main thread, and
/// a blocking wait here would freeze the window (and make the job impossible
/// to cancel) for as long as the child takes to finish up after its last
/// progress line. None = there was no child.
fn wait_for_child(state: &AppState) -> Result<Option<std::process::ExitStatus>, String> {
    loop {
        {
            let mut slot = state.child.lock().unwrap();
            let Some(child) = slot.as_mut() else {
                return Ok(None);
            };
            match child.try_wait() {
                Ok(Some(status)) => {
                    *slot = None;
                    return Ok(Some(status));
                }
                Ok(None) => {}
                Err(e) => {
                    *slot = None;
                    return Err(e.to_string());
                }
            }
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Why a pass failed, and whether a different encoder could do any better.
#[derive(Debug)]
struct PassError {
    message: String,
    /// false for trouble no encoder can fix (a missing file, a full disk...),
    /// so the convert stops there instead of grinding through the CPU encoder
    /// only to hit the same wall
    retry: bool,
}

/// Turns the end of ffmpeg's log into one line a person can act on. ffmpeg's
/// own last line is usually a summary ("Conversion failed!", "Error opening
/// output files: Invalid argument") with the real reason a few lines up.
fn explain_ffmpeg_error(tail: &str) -> PassError {
    let lower = tail.to_lowercase();
    let has = |needle: &str| lower.contains(needle);
    let input = has("error opening input");
    let output = has("error opening output");
    let fatal = |message: &str| PassError {
        message: message.to_string(),
        retry: false,
    };

    if has("no space left on device") || has("disk quota exceeded") {
        return fatal("The disk is full. Free up some space and try again.");
    }
    if input {
        if has("no such file or directory") {
            return fatal(
                "The original file can't be found any more. Was it moved or renamed, or is its drive unplugged?",
            );
        }
        if has("permission denied") {
            return fatal("Meowverter isn't allowed to read that file.");
        }
        if has("moov atom not found") {
            return fatal(
                "That file is incomplete or damaged (its index is missing), so it can't be read.",
            );
        }
        if has("invalid data found") {
            return fatal("That file is damaged, or isn't a kind of media FFmpeg can read.");
        }
    }
    if has("output file does not contain any stream") || has("matches no streams") {
        return fatal("There's nothing in that file to convert this way - it has no matching video or audio track.");
    }
    if output {
        if has("permission denied") || has("read-only file system") {
            return fatal(
                "Meowverter isn't allowed to save into that folder. Pick another place to save to.",
            );
        }
        if has("no such file or directory") {
            return fatal("The folder to save into can't be found. Pick another place to save to.");
        }
        if has("file name too long") {
            return fatal(
                "That file name is too long for the folder. Save it under a shorter name.",
            );
        }
    }

    // anything else: the last line that says something, without ffmpeg's
    // "[component @ 0x55d0...] " prefix
    const SUMMARIES: &[&str] = &[
        "conversion failed",
        "terminating thread",
        "task finished with error",
        "nothing was written into output file",
        "error opening output files",
        "error opening input files",
        "qavg:",
    ];
    let line = tail
        .lines()
        .rev()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .find(|l| {
            let l = l.to_lowercase();
            !SUMMARIES.iter().any(|s| l.contains(s))
        })
        .or_else(|| tail.lines().rev().map(str::trim).find(|l| !l.is_empty()))
        .unwrap_or("FFmpeg stopped without saying why.");
    let mut message = line;
    while message.starts_with('[') {
        match message.find("] ") {
            Some(end) => message = message[end + 2..].trim_start(),
            None => break,
        }
    }
    PassError {
        message: if message.is_empty() {
            line.to_string()
        } else {
            message.to_string()
        },
        retry: true,
    }
}

/// Runs one ffmpeg pass, streaming progress. Ok(true)=done, Ok(false)=cancelled.
fn run_pass<R: tauri::Runtime>(
    app: &AppHandle<R>,
    state: &AppState,
    ffmpeg: &Path,
    args: &[String],
    dur: f64,
    pass_index: usize,
    total_passes: usize,
) -> Result<bool, PassError> {
    let other = |message: String| PassError {
        message,
        retry: false,
    };
    let mut child = new_cmd(ffmpeg)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| other(format!("Couldn't start FFmpeg: {e}")))?;

    let stdout = child.stdout.take().unwrap();
    // drain stderr on a side thread, keeping the tail for error messages
    let err_thread = drain_tail(child.stderr.take().unwrap(), 6000);

    *state.child.lock().unwrap() = Some(child);
    if *state.cancel.lock().unwrap() {
        request_cancel(state);
    }

    let reader = BufReader::new(stdout);
    let mut last = Instant::now();
    let mut speed = String::new();
    let mut fps = String::new();
    for line in reader.lines() {
        if *state.cancel.lock().unwrap() {
            if let Some(c) = state.child.lock().unwrap().as_mut() {
                kill_tree(c);
            }
            break;
        }
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        if let Some(v) = line.strip_prefix("out_time_us=") {
            if let Ok(us) = v.trim().parse::<f64>() {
                let secs = us / 1_000_000.0;
                let frac = (secs / dur).clamp(0.0, 1.0);
                let overall = (pass_index as f64 + frac) / total_passes as f64 * 100.0;
                if last.elapsed() > Duration::from_millis(90) {
                    let _ = app.emit(
                        "convert",
                        serde_json::json!({
                            "stage": "progress",
                            "percent": overall,
                            "pass": pass_index + 1,
                            "passes": total_passes,
                            "speed": speed,
                            "fps": fps,
                        }),
                    );
                    last = Instant::now();
                }
            }
        } else if let Some(v) = line.strip_prefix("speed=") {
            speed = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("fps=") {
            fps = v.trim().to_string();
        }
    }

    let status = wait_for_child(state).map_err(other)?;
    let Some(status) = status else {
        return Ok(false);
    };
    let tail = err_thread.join().unwrap_or_default();

    if *state.cancel.lock().unwrap() {
        return Ok(false);
    }
    if !status.success() {
        return Err(explain_ffmpeg_error(&tail));
    }
    Ok(true)
}

// ---------------------------------------------------------------------------
// commands: file dialogs + reveal
// ---------------------------------------------------------------------------

const MEDIA_EXTS: &[&str] = &[
    "mp4", "mkv", "mov", "avi", "webm", "flv", "wmv", "m4v", "ts", "mpg", "mpeg", "mp3", "wav",
    "flac", "aac", "ogg", "m4a", "gif",
];

// The dialogs block until they close, so they wait on the blocking pool.
#[tauri::command]
async fn pick_inputs() -> Vec<String> {
    tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .add_filter("Media", MEDIA_EXTS)
            .add_filter("All files", &["*"])
            .pick_files()
            .map(|v| {
                v.into_iter()
                    .map(|p| p.to_string_lossy().to_string())
                    .collect()
            })
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
async fn pick_folder() -> Option<String> {
    tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .pick_folder()
            .map(|p| p.to_string_lossy().to_string())
    })
    .await
    .ok()
    .flatten()
}

#[tauri::command]
async fn pick_output(default_name: String, ext: String) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || {
        rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter(ext.to_uppercase(), &[ext.as_str()])
            .save_file()
            .map(|p| p.to_string_lossy().to_string())
    })
    .await
    .ok()
    .flatten()
}

#[tauri::command]
fn notify_done(app: AppHandle, title: String, body: String) {
    notify(&app, &title, &body);
}

#[tauri::command]
fn reveal(path: String) {
    let p = PathBuf::from(&path);
    #[cfg(windows)]
    {
        let _ = new_cmd("explorer").arg("/select,").arg(&p).spawn();
    }
    #[cfg(not(windows))]
    {
        if let Some(dir) = p.parent() {
            if let Ok(mut child) = new_cmd("xdg-open").arg(dir).spawn() {
                // reap it, or it lingers as a zombie until Meowverter exits
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
        }
    }
}

// ---------------------------------------------------------------------------
// commands: YouTube download (yt-dlp)
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn ytdlp_path() -> Option<PathBuf> {
    let local = bin_dir().join(tool_name("yt-dlp"));
    local.exists().then_some(local)
}

/// Prefer a bundled copy, then fall back to the package manager's yt-dlp.
#[cfg(not(windows))]
fn ytdlp_path() -> Option<PathBuf> {
    let local = bin_dir().join(tool_name("yt-dlp"));
    if local.exists() {
        return Some(local);
    }
    which("yt-dlp")
}

#[cfg(windows)]
fn obtain_ytdlp() -> Result<PathBuf, String> {
    match ytdlp_path() {
        Some(path) => Ok(path),
        None => install_ytdlp(),
    }
}

#[cfg(not(windows))]
fn obtain_ytdlp() -> Result<PathBuf, String> {
    ytdlp_path()
        .ok_or_else(|| "Install yt-dlp with your package manager, then try again.".to_string())
}

fn deno_path() -> Option<PathBuf> {
    let local = bin_dir().join(tool_name("deno"));
    if local.exists() {
        return Some(local);
    }
    #[cfg(not(windows))]
    return which("deno");
    #[cfg(windows)]
    None
}

#[cfg(windows)]
fn install_ytdlp() -> Result<PathBuf, String> {
    tools::install(&bin_dir(), tools::YTDLP, |_| {})?;
    Ok(bin_dir().join("yt-dlp.exe"))
}

#[cfg(windows)]
fn ensure_deno() -> Result<PathBuf, String> {
    if let Some(path) = deno_path() {
        return Ok(path);
    }
    install_deno_bundled()
}

/// yt-dlp needs a JavaScript runtime for YouTube only, and takes any of
/// several. Demanding deno here turned every link away - SoundCloud and
/// TikTok included - on a system that has node instead, so off Windows this
/// never fails: `js_runtime_args` hands yt-dlp whatever runtime exists.
#[cfg(not(windows))]
fn ensure_deno() -> Result<PathBuf, String> {
    Ok(deno_path().unwrap_or_default())
}

/// Extra yt-dlp arguments naming the JavaScript runtime to use. Empty when
/// deno is there (yt-dlp's own default; always the case on Windows, where
/// Meowverter installs it), otherwise the first of node / bun / QuickJS found
/// on PATH. With none at all yt-dlp still handles every site but YouTube.
fn js_runtime_args() -> Vec<String> {
    if deno_path().is_some() {
        return Vec::new();
    }
    #[cfg(not(windows))]
    for (runtime, exe) in [("node", "node"), ("bun", "bun"), ("quickjs", "qjs")] {
        if let Some(path) = which(exe) {
            return vec![
                "--js-runtimes".into(),
                format!("{runtime}:{}", path.to_string_lossy()),
            ];
        }
    }
    Vec::new()
}

#[cfg(windows)]
fn install_deno_bundled() -> Result<PathBuf, String> {
    tools::install(&bin_dir(), tools::DENO, |_| {})?;
    Ok(bin_dir().join("deno.exe"))
}

/// For the quick look-ups (link info, size, song search): give up on a server
/// that stops answering instead of leaving "Reading video…" up forever.
const LOOKUP_ARGS: [&str; 6] = [
    "--ignore-config",
    "--no-plugin-dirs",
    "--socket-timeout",
    "20",
    "--retries",
    "2",
];

fn ensure_download_tools(state: &AppState) -> Result<PathBuf, String> {
    let _setup = state.tool_setup.lock().unwrap();
    let yt = obtain_ytdlp()?;
    ensure_deno()?;
    Ok(yt)
}

fn parse_percent(line: &str) -> Option<f64> {
    for tok in line.split_whitespace() {
        if let Some(num) = tok.strip_suffix('%') {
            if let Ok(p) = num.parse::<f64>() {
                return Some(p);
            }
        }
    }
    None
}

/// Places one file's percent on the whole download. yt-dlp fetches video and
/// audio as separate files, one after the other, each counting 0-100%. The
/// video is by far the bigger one, so it fills 90% of the ring and any later
/// files share the rest - instead of the ring falling back to 0 for the audio.
fn download_percent(file: usize, files: usize, pct: f64) -> f64 {
    let pct = pct.clamp(0.0, 100.0);
    if files <= 1 {
        return pct;
    }
    const FIRST: f64 = 90.0;
    if file == 0 {
        return pct * FIRST / 100.0;
    }
    let each = (100.0 - FIRST) / (files - 1) as f64;
    let before = (file - 1).min(files - 2) as f64 * each;
    (FIRST + before + pct * each / 100.0).min(100.0)
}

/// What one line of yt-dlp's output means for the progress ring.
#[derive(Debug, PartialEq)]
enum DownloadLine {
    Progress(f64),  // overall percent while files download
    Finishing(f64), // merging / converting after the download
    Other,
}

/// Follows yt-dlp's output across the files it downloads and turns it into
/// one percent for the whole download that never moves backwards.
struct DownloadProgress {
    files: usize, // how many files yt-dlp fetches (video + audio = 2)
    file: usize,  // which of them is downloading now
    started: bool,
    shown: f64,
}

impl DownloadProgress {
    fn new() -> Self {
        DownloadProgress {
            files: 1,
            file: 0,
            started: false,
            shown: 0.0,
        }
    }

    fn line(&mut self, line: &str) -> DownloadLine {
        if let Some(list) = line
            .strip_prefix("[info] ")
            .and_then(|l| l.split("format(s): ").nth(1))
        {
            // "[info] <id>: Downloading 1 format(s): 399+251"
            self.files = list.trim().split('+').count().max(1);
        } else if line.starts_with("[download] Destination:") {
            // checked before "Merging" below: it carries the video's title
            if self.started {
                self.file += 1;
            }
            self.started = true;
        } else if line.contains("[download]") && line.contains('%') {
            if let Some(pct) = parse_percent(line) {
                self.shown = self.shown.max(download_percent(self.file, self.files, pct));
                return DownloadLine::Progress(self.shown);
            }
        } else if line.contains("[Merger]")
            || line.contains("Merging")
            || line.contains("[ExtractAudio]")
            || line.contains("[VideoConvertor]")
        {
            self.shown = self.shown.max(99.0);
            return DownloadLine::Finishing(self.shown);
        }
        DownloadLine::Other
    }
}

/// Name (before the process id) of the folder a download's pieces go into.
const DOWNLOAD_PIECES: &str = ".meowverter-dl-";

/// The line under the ring, from one of yt-dlp's progress lines:
/// "[download]  58.1% of  218.53KiB at  688.59KiB/s ETA 00:12".
fn download_status(line: &str) -> String {
    let mut words = line.split_whitespace();
    let mut speed = "";
    let mut eta = "";
    while let Some(word) = words.next() {
        if word.ends_with("/s") && word.starts_with(|c: char| c.is_ascii_digit()) {
            speed = word;
        } else if word == "ETA" {
            eta = words.next().unwrap_or("");
        }
    }
    let mut status = String::from("Downloading…");
    if !speed.is_empty() {
        status.push(' ');
        status.push_str(speed);
    }
    // "00:12" -> "0:12 left"; yt-dlp says "Unknown" until it has a rate
    if eta.contains(':') && eta.bytes().all(|b| b.is_ascii_digit() || b == b':') {
        let eta = eta
            .strip_prefix('0')
            .filter(|rest| !rest.starts_with(':'))
            .unwrap_or(eta);
        status.push_str(&format!(" · {eta} left"));
    }
    status
}

#[derive(Serialize)]
struct YtInfo {
    title: String,
    duration: f64,
    thumbnail: String,
    width: u32,
    height: u32,
    sizes: std::collections::HashMap<String, u64>,
}

/// Approximate download size per quality (best video ≤ cap + best audio) straight
/// from the info JSON's formats - avoids extra yt-dlp calls per link, since rapid
/// repeat requests are exactly what trips YouTube's bot checks.
fn sizes_from_formats(v: &serde_json::Value) -> std::collections::HashMap<String, u64> {
    let mut out = std::collections::HashMap::new();
    let formats = match v.get("formats").and_then(|f| f.as_array()) {
        Some(f) => f,
        None => return out,
    };
    let fsize = |f: &serde_json::Value| -> u64 {
        f.get("filesize")
            .and_then(|x| x.as_u64())
            .or_else(|| f.get("filesize_approx").and_then(|x| x.as_u64()))
            .unwrap_or(0)
    };
    // best audio-only track
    let mut audio: (f64, u64) = (0.0, 0);
    for f in formats {
        let vc = f.get("vcodec").and_then(|x| x.as_str()).unwrap_or("none");
        let ac = f.get("acodec").and_then(|x| x.as_str()).unwrap_or("none");
        if vc == "none" && ac != "none" {
            let tbr = f.get("tbr").and_then(|x| x.as_f64()).unwrap_or(0.0);
            let s = fsize(f);
            if s > 0 && tbr >= audio.0 {
                audio = (tbr, s);
            }
        }
    }
    for (key, cap) in [
        ("best", u64::MAX),
        ("2160", 2160),
        ("1440", 1440),
        ("1080", 1080),
        ("720", 720),
        ("480", 480),
        ("360", 360),
    ] {
        let mut best: (u64, f64, u64) = (0, 0.0, 0); // (height, tbr, size)
        for f in formats {
            let vc = f.get("vcodec").and_then(|x| x.as_str()).unwrap_or("none");
            if vc == "none" {
                continue;
            }
            let h = f.get("height").and_then(|x| x.as_u64()).unwrap_or(0);
            if h == 0 || h > cap {
                continue;
            }
            let tbr = f.get("tbr").and_then(|x| x.as_f64()).unwrap_or(0.0);
            let s = fsize(f);
            if s == 0 {
                continue;
            }
            if h > best.0 || (h == best.0 && tbr > best.1) {
                best = (h, tbr, s);
            }
        }
        if best.2 > 0 {
            out.insert(key.to_string(), best.2 + audio.1);
        }
    }
    out
}

/// Pull the content of a `<meta property="PROP" content="...">` tag.
fn meta_content(html: &str, prop: &str) -> Option<String> {
    let needle = format!("property=\"{prop}\"");
    let i = html.find(&needle)?;
    let after = &html[i + needle.len()..];
    let c = after.find("content=\"")?;
    let rest = &after[c + "content=\"".len()..];
    let end = rest.find('"')?;
    Some(html_unescape(rest[..end].trim()))
}

fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MusicResolved {
    youtube_url: String,
    title: String,
    thumbnail: String,
    duration: f64,
    // the match's full info, read by the same yt-dlp call that found it, so the
    // UI doesn't need a second youtube_info round trip (~2 s) for music links
    info: Option<YtInfo>,
}

// Streaming pages serve a metadata-less JS stub to browser UAs but the full
// server-rendered page (with og: tags) to link-preview crawlers.
const CRAWLER_UA: &str =
    "facebookexternalhit/1.1 (+http://www.facebook.com/externalhit_uatext.php)";

fn web_link(raw: &str) -> Result<reqwest::Url, String> {
    let bad = "Enter an HTTP or HTTPS link without embedded credentials.";
    if raw.len() > 8192 || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(bad.into());
    }
    let url = reqwest::Url::parse(raw).map_err(|_| bad)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(bad.into());
    }
    Ok(url)
}

fn music_domain(url: &reqwest::Url) -> Option<&'static str> {
    let host = url.domain()?;
    ["spotify.com", "music.apple.com", "tidal.com", "deezer.com"]
        .into_iter()
        .find(|domain| {
            host == *domain || host.strip_suffix(domain).is_some_and(|s| s.ends_with('.'))
        })
}

fn http_text(url: &str) -> Result<String, String> {
    let mut url = web_link(url)?;
    let domain = music_domain(&url).ok_or("Unsupported music site")?;
    let client = reqwest::blocking::Client::builder()
        .user_agent(CRAWLER_UA)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    for _ in 0..5 {
        if music_domain(&url) != Some(domain)
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("Unexpected music redirect".into());
        }
        url.set_scheme("https").map_err(|_| "Unsupported link")?;
        let res = client
            .get(url.clone())
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.without_url().to_string())?;
        if res.status().is_redirection() {
            let next = res
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or("Missing redirect")?;
            url = url.join(next).map_err(|e| e.to_string())?;
            continue;
        }
        const LIMIT: u64 = 8 * 1024 * 1024;
        let mut bytes = Vec::new();
        res.take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > LIMIT {
            return Err("Music page too large".into());
        }
        return Ok(String::from_utf8_lossy(&bytes).into_owned());
    }
    Err("Too many redirects".into())
}

fn deezer_track_id(url: &str) -> Option<String> {
    let after = url.split("/track/").nth(1)?;
    let id: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    if id.is_empty() {
        None
    } else {
        Some(id)
    }
}

/// Streaming audio (Spotify, Apple Music, Tidal, Deezer) is DRM-locked and can't
/// be downloaded. Instead we read the track + artist from the public page/API
/// (no login involved) and find the same song on YouTube, which the downloader
/// then grabs. Returns the matching YouTube URL + display info.
#[tauri::command]
async fn resolve_music(app: AppHandle, url: String) -> Result<MusicResolved, String> {
    run_blocking(move || find_music(&app.state::<AppState>(), url)).await
}

fn find_music(state: &AppState, url: String) -> Result<MusicResolved, String> {
    let u = music_domain(&web_link(&url)?).ok_or("Unsupported music link")?;

    // 1) build a "artist track" search query + a clean display title + cover art
    let (query, title, thumbnail) = if u.contains("deezer.com") {
        // Deezer has a free public API - cleaner than scraping
        let id = deezer_track_id(&url).ok_or("Couldn't read that Deezer link.")?;
        let body = http_text(&format!("https://api.deezer.com/track/{id}"))?;
        let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        let track = v
            .get("title")
            .and_then(|x| x.as_str())
            .ok_or("Couldn't read that Deezer link.")?
            .to_string();
        let artist = v
            .get("artist")
            .and_then(|a| a.get("name"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let thumb = v
            .get("album")
            .and_then(|a| a.get("cover_medium"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        (
            format!("{artist} {track}"),
            format!("{artist} - {track}"),
            thumb,
        )
    } else {
        // scrape the og: tags (Spotify / Apple Music / Tidal)
        let html = http_text(&url)?;
        let og_title = meta_content(&html, "og:title").ok_or("Couldn't read that music link.")?;
        let thumb = meta_content(&html, "og:image").unwrap_or_default();
        if u.contains("music.apple.com") {
            // og:title = "Track by Artist on Apple Music" (note: nbsp between Apple & Music,
            // so split on " on Apple" to be safe)
            let core = og_title
                .split(" on Apple")
                .next()
                .unwrap_or(og_title.as_str())
                .trim();
            match core.rsplit_once(" by ") {
                Some((track, artist)) => (
                    format!("{artist} {track}"),
                    format!("{artist} - {track}"),
                    thumb,
                ),
                None => (core.to_string(), core.to_string(), thumb),
            }
        } else if u.contains("tidal.com") {
            // og:title = "Artist - Track" (already a good query + display)
            (og_title.clone(), og_title, thumb)
        } else {
            // Spotify: og:title = track, og:description = "Artist · Album · Song · Year"
            let desc = meta_content(&html, "og:description").unwrap_or_default();
            let artist = desc.split('·').next().unwrap_or("").trim().to_string();
            if artist.is_empty() {
                (og_title.clone(), og_title, thumb)
            } else {
                (
                    format!("{artist} {og_title}"),
                    format!("{artist} - {og_title}"),
                    thumb,
                )
            }
        }
    };

    // 2) find the best match on YouTube. --dump-json reads the match's full
    //    info in the same call, so the UI can skip its own youtube_info.
    let yt = ensure_download_tools(state)?;
    let bin = ffmpeg_dir(state);
    let path_env = tool_path_env(&bin);
    let out = new_cmd(&yt)
        .args(["--dump-json", "--no-warnings", "--no-playlist"])
        .args(LOOKUP_ARGS)
        .args(js_runtime_args())
        .arg("--")
        .arg(format!("ytsearch1:{query}"))
        .env("PATH", path_env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("Couldn't find that song to download.".into());
    }
    let s = String::from_utf8_lossy(&out.stdout);
    let v: serde_json::Value = s
        .lines()
        .find(|l| !l.trim().is_empty())
        .and_then(|l| serde_json::from_str(l).ok())
        .ok_or("Couldn't find that song to download.")?;
    let youtube_url = v
        .get("webpage_url")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if youtube_url.is_empty() {
        return Err("Couldn't find that song to download.".into());
    }
    let info = yt_info_from(&v);
    Ok(MusicResolved {
        youtube_url,
        title,
        thumbnail,
        duration: info.duration,
        info: Some(info),
    })
}

#[tauri::command]
async fn youtube_info(app: AppHandle, url: String) -> Result<YtInfo, String> {
    run_blocking(move || {
        web_link(&url)?;
        let state = app.state::<AppState>();
        let yt = ensure_download_tools(&state)?;
        let bin = ffmpeg_dir(&state);
        let path_env = tool_path_env(&bin);
        let out = new_cmd(&yt)
            .args(["--dump-single-json", "--no-playlist", "--no-warnings"])
            .args(LOOKUP_ARGS)
            .args(js_runtime_args())
            .arg("--")
            .arg(&url)
            .env("PATH", path_env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(err
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("couldn't read that video")
                .to_string());
        }
        let v: serde_json::Value =
            serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
        Ok(yt_info_from(&v))
    })
    .await
}

/// What the UI shows for a link, from one entry of yt-dlp's info JSON.
fn yt_info_from(v: &serde_json::Value) -> YtInfo {
    YtInfo {
        title: v
            .get("title")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        duration: v.get("duration").and_then(|x| x.as_f64()).unwrap_or(0.0),
        thumbnail: v
            .get("thumbnail")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        width: v.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
        height: v.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
        sizes: sizes_from_formats(v),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct YtSizeOpts {
    url: String,
    #[serde(default)]
    quality: String,
}

/// Approx combined (video+audio) download size for the chosen quality, via a
/// no-download yt-dlp simulate. Returns 0 if YouTube doesn't report a size.
#[tauri::command]
async fn youtube_size(app: AppHandle, opts: YtSizeOpts) -> Result<u64, String> {
    run_blocking(move || youtube_size_blocking(&app.state::<AppState>(), &opts)).await
}

fn youtube_size_blocking(state: &AppState, opts: &YtSizeOpts) -> Result<u64, String> {
    web_link(&opts.url)?;
    if opts.quality != "best" && !valid_resolution(&opts.quality) {
        return Err("Invalid download resolution".into());
    }
    let yt = ensure_download_tools(state)?;
    let bin = ffmpeg_dir(state);
    let path_env = tool_path_env(&bin);
    let h = match opts.quality.as_str() {
        "" | "best" | "source" => String::new(),
        q => format!("[height<={q}]"),
    };
    let sel = format!("bv*{h}+ba/b{h}");
    let out = new_cmd(&yt)
        .args([
            "--simulate",
            "--no-playlist",
            "--no-warnings",
            "-f",
            &sel,
            "--print",
            "%(filesize_approx)s",
        ])
        .args(LOOKUP_ARGS)
        .args(js_runtime_args())
        .arg("--")
        .arg(&opts.url)
        .env("PATH", path_env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr)
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("size lookup failed")
            .to_string());
    }
    let s = String::from_utf8_lossy(&out.stdout);
    let bytes = s
        .lines()
        .find_map(|l| l.trim().parse::<u64>().ok())
        .unwrap_or(0);
    Ok(bytes)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct YtDownloadOpts {
    url: String,
    #[serde(default)]
    quality: String,
    #[serde(default)]
    format: String,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    trim_start: Option<f64>,
    #[serde(default)]
    trim_end: Option<f64>,
}

#[tauri::command]
fn download_youtube(app: AppHandle, opts: YtDownloadOpts) -> Result<(), String> {
    let state = app.state::<AppState>();
    claim_job(&state)?;
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let _active_job = ActiveJob(&state);
        if let Err(e) = do_youtube(&app, &opts) {
            let _ = app.emit("yt", serde_json::json!({ "stage": "error", "message": e }));
        }
    });
    Ok(())
}

fn do_youtube<R: tauri::Runtime>(app: &AppHandle<R>, opts: &YtDownloadOpts) -> Result<(), String> {
    let url = opts.url.as_str();
    web_link(url)?;
    if opts.quality != "best" && !valid_resolution(&opts.quality) {
        return Err("Invalid download resolution".into());
    }
    let state = app.state::<AppState>();
    let emit = |v: serde_json::Value| {
        let _ = app.emit("yt", v);
    };

    // only Windows fetches its own tools; elsewhere there is nothing to set up
    let needs_setup = cfg!(windows) && (ytdlp_path().is_none() || deno_path().is_none());
    if needs_setup {
        emit(serde_json::json!({ "stage": "setup", "status": "Setting up the downloader…" }));
    }
    let yt = ensure_download_tools(&state)?;

    let bin = ffmpeg_dir(&state);
    let out_dir = dirs::download_dir()
        .or_else(dirs::home_dir)
        .ok_or("Downloads folder unavailable")?;
    download_to(app, opts, &out_dir, &yt, &bin)
}

fn download_to<R: tauri::Runtime>(
    app: &AppHandle<R>,
    opts: &YtDownloadOpts,
    out_dir: &Path,
    yt: &Path,
    bin: &Path,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    let url = opts.url.as_str();
    let emit = |v: serde_json::Value| {
        let _ = app.emit("yt", v);
    };
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let staging = tempfile::Builder::new()
        .prefix(DOWNLOAD_PIECES)
        .tempdir_in(out_dir)
        .map_err(|e| e.to_string())?;
    let pieces = staging.path();
    let pathfile = pieces.join("result.txt");
    let _partial = PartialOutput::new(&state, pieces.to_owned());
    let mut args: Vec<String> = vec![
        "--ignore-config".into(),
        "--no-plugin-dirs".into(),
        "--no-overwrites".into(),
        "--socket-timeout".into(),
        "30".into(),
        "--no-playlist".into(),
        "--newline".into(),
        "--no-warnings".into(),
        "--no-simulate".into(),
        "--retries".into(), // ride out transient network/CDN hiccups
        "3".into(),
        "--fragment-retries".into(),
        "3".into(),
        "--concurrent-fragments".into(), // parallel fragment download = much faster
        "4".into(),
        "--ffmpeg-location".into(),
        bin.to_string_lossy().to_string(),
        "--print-to-file".into(),
        "after_move:filepath".into(),
        pathfile.to_string_lossy().to_string(),
        "-P".into(),
        format!("home:{}", pieces.to_string_lossy()),
        "-P".into(),
        format!("temp:{}", pieces.to_string_lossy()),
        "-o".into(),
        // cap the title at 120 bytes: some sites (Facebook especially) use the
        // whole video description as the "title", which blows past Windows' 260
        // char path limit and the download fails to write
        "%(title).120B [%(id)s].%(ext)s".into(),
        "--trim-filenames".into(), // extra safety for deep download folders
        "200".into(),
    ];
    args.extend(js_runtime_args());
    if opts.mode == "audio" {
        args.extend(
            ["-x", "--audio-format", "mp3", "--audio-quality", "0"]
                .iter()
                .map(|s| s.to_string()),
        );
    } else {
        let h = match opts.quality.as_str() {
            "" | "best" | "source" => String::new(),
            q => format!("[height<={q}]"),
        };
        let container = if opts.format == "webm" { "webm" } else { "mp4" };
        args.push("-f".into());
        args.push(format!("bv*{h}+ba/b{h}"));
        args.push("--merge-output-format".into());
        args.push(container.to_string());
    }

    // trim a section if both ends are set
    if let (Some(s), Some(e)) = (opts.trim_start, opts.trim_end) {
        if e > s {
            args.push("--download-sections".into());
            args.push(format!("*{s:.2}-{e:.2}"));
            args.push("--force-keyframes-at-cuts".into());
        }
    }

    // put our bin on PATH so yt-dlp finds deno (JS runtime) + ffmpeg
    let path_env = tool_path_env(bin);

    let mut command = new_cmd(yt);
    command
        .args(&args)
        .arg("--")
        .arg(url)
        .env("PATH", path_env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // yt-dlp starts ffmpeg; Cancel has to reach that too
    own_process_group(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            return Err(format!("failed to launch yt-dlp: {e}"));
        }
    };

    let stdout = child.stdout.take().unwrap();
    let err_thread = drain_tail(child.stderr.take().unwrap(), 4000);

    *state.child.lock().unwrap() = Some(child);
    if *state.cancel.lock().unwrap() {
        request_cancel(&state);
    }
    emit(serde_json::json!({ "stage": "progress", "percent": 0.0, "status": "Starting…" }));

    let reader = BufReader::new(stdout);
    let mut last = Instant::now();
    let mut progress = DownloadProgress::new();
    for line in reader.lines() {
        if *state.cancel.lock().unwrap() {
            if let Some(c) = state.child.lock().unwrap().as_mut() {
                kill_tree(c);
            }
            break;
        }
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        match progress.line(&line) {
            DownloadLine::Progress(pct) => {
                if last.elapsed() > Duration::from_millis(80) {
                    emit(serde_json::json!({
                        "stage": "progress",
                        "percent": pct,
                        "status": download_status(&line),
                    }));
                    last = Instant::now();
                }
            }
            DownloadLine::Finishing(pct) => {
                emit(
                    serde_json::json!({ "stage": "progress", "percent": pct, "status": "Finishing up…" }),
                );
            }
            DownloadLine::Other => {}
        }
    }

    let status = wait_for_child(&state);
    let tail = err_thread.join().unwrap_or_default();

    if *state.cancel.lock().unwrap() {
        let _ = std::fs::remove_file(&pathfile);
        emit(serde_json::json!({ "stage": "cancelled" }));
        return Ok(());
    }
    let status = match status {
        Ok(Some(status)) => status,
        Ok(None) => {
            return Ok(());
        }
        Err(e) => {
            return Err(e);
        }
    };
    if !status.success() {
        let _ = std::fs::remove_file(&pathfile);
        let msg = tail
            .lines()
            .rev()
            .find(|l| l.to_lowercase().contains("error"))
            .or_else(|| tail.lines().rev().find(|l| !l.trim().is_empty()))
            .unwrap_or("yt-dlp failed")
            .trim()
            .to_string();
        return Err(msg);
    }

    let result =
        std::fs::read_to_string(&pathfile).map_err(|_| "Could not locate the downloaded file")?;
    let source = Path::new(result.trim_end());
    if source.parent() != Some(pieces)
        || source == pathfile
        || !source
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 0)
    {
        return Err("Unexpected download location or empty file".into());
    }
    let dest = out_dir.join(source.file_name().ok_or("Missing download name")?);
    let path = available_output_path(&dest.to_string_lossy());
    publish(source, Path::new(&path)).map_err(|e| format!("Cannot save download: {e}"))?;
    emit(serde_json::json!({ "stage": "done", "path": path.clone() }));
    #[cfg(not(test))]
    notify(app, "Download done", &leaf(&path));
    Ok(())
}

// ---------------------------------------------------------------------------
// command: in-app self-update (Tauri updater plugin)
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct AppUpdateInfo {
    available: bool,
    version: String, // the newer version, if any
    notes: String,
    current: String,
}

/// Ask the update endpoint whether a newer signed release exists.
#[tauri::command]
async fn check_app_update(app: AppHandle) -> Result<AppUpdateInfo, String> {
    // The release feed carries Windows installers, so there is nothing here to
    // install over a build compiled from source.
    #[cfg(not(windows))]
    {
        let current = app.package_info().version.to_string();
        Ok(AppUpdateInfo {
            available: false,
            version: current.clone(),
            notes: String::new(),
            current,
        })
    }
    #[cfg(windows)]
    {
        use tauri_plugin_updater::UpdaterExt;
        let current = app.package_info().version.to_string();
        if app.config().plugins.0["updater"]["endpoints"]
            .as_array()
            .is_none_or(Vec::is_empty)
        {
            return Ok(AppUpdateInfo {
                available: false,
                version: current.clone(),
                notes: String::new(),
                current,
            });
        }
        let updater = app.updater().map_err(|e| e.to_string())?;
        match updater.check().await {
            Ok(Some(update)) => Ok(AppUpdateInfo {
                available: true,
                version: update.version.clone(),
                notes: update.body.clone().unwrap_or_default(),
                current,
            }),
            Ok(None) => Ok(AppUpdateInfo {
                available: false,
                version: current.clone(),
                notes: String::new(),
                current,
            }),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Download + verify + install the update, streaming progress, then relaunch.
#[tauri::command]
async fn install_app_update(app: AppHandle) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        let _ = &app;
        Err("This build does not use a Windows update feed.".into())
    }
    #[cfg(windows)]
    {
        use tauri_plugin_updater::UpdaterExt;
        let updater = app.updater().map_err(|e| e.to_string())?;
        let update = updater
            .check()
            .await
            .map_err(|e| e.to_string())?
            .ok_or("No update is available.")?;

        let mut downloaded: u64 = 0;
        let app2 = app.clone();
        update
            .download_and_install(
                move |chunk, total| {
                    downloaded += chunk as u64;
                    let pct = total
                        .map(|t| (downloaded as f64 / t as f64) * 100.0)
                        .unwrap_or(0.0);
                    let _ = app2.emit(
                        "app-update",
                        serde_json::json!({ "stage": "progress", "percent": pct }),
                    );
                },
                || {},
            )
            .await
            .map_err(|e| e.to_string())?;

        // new version is installed - relaunch into it (this call never returns)
        app.restart()
    }
}

// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// commands: auto converter (the worker itself lives in auto.rs)
// ---------------------------------------------------------------------------

#[tauri::command]
async fn auto_status() -> Result<serde_json::Value, String> {
    run_blocking(|| Ok(auto::ui_status())).await
}

/// "pause_after" | "shutdown_after" | "cancel_request" | "resume"
#[tauri::command]
async fn auto_control(action: String) -> Result<serde_json::Value, String> {
    run_blocking(move || auto::ui_control(&action)).await
}

/// The window is closing with a convert or download still going. The worker
/// thread dies with the process, but ffmpeg / yt-dlp are processes of their
/// own: left alone they would run on unseen, finishing a file nobody asked
/// to keep. Stop them and remove what they were writing.
fn stop_running_job(state: &AppState) {
    *state.cancel.lock().unwrap() = true;
    if let Some(child) = state.child.lock().unwrap().as_mut() {
        kill_tree(child);
        let _ = child.wait(); // Windows can't delete a file ffmpeg still holds
    }
    if let Some(partial) = state.partial.lock().unwrap().take() {
        if partial.is_dir() {
            let _ = std::fs::remove_dir_all(&partial);
        } else {
            let _ = std::fs::remove_file(&partial);
        }
    }
}

fn main() {
    // `meowverter --auto-convert`: the window-less batch worker
    #[cfg(target_os = "linux")]
    if std::env::args().any(|a| a == "--auto-convert") {
        std::process::exit(auto::run());
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            check_ffmpeg,
            check_ffmpeg_update,
            download_ffmpeg,
            probe,
            thumbnail,
            estimate_gif,
            vmaf,
            prepare_encoder,
            start_convert,
            cancel_convert,
            pick_inputs,
            pick_folder,
            pick_output,
            notify_done,
            reveal,
            resolve_music,
            youtube_info,
            youtube_size,
            download_youtube,
            check_app_update,
            install_app_update,
            auto_status,
            auto_control,
        ])
        .setup(|app| {
            // Tool installs are explicit. Never run executables or sweep the
            // user's download directory just because the window opened.
            // forward dropped files to the UI as a "dropped" event
            let handle = app.handle().clone();
            if let Some(win) = app.get_webview_window("main") {
                win.on_window_event(move |ev| {
                    if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop {
                        paths, ..
                    }) = ev
                    {
                        let list: Vec<String> = paths
                            .iter()
                            .map(|p| p.to_string_lossy().to_string())
                            .collect();
                        if !list.is_empty() {
                            let _ = handle.emit("dropped", list);
                        }
                    }
                });
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while running Meowverter")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                stop_running_job(&app.state::<AppState>());
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    // Mirrors exactly what the UI sends (camelCase keys).
    fn from_js(json: &str) -> ConvertOpts {
        serde_json::from_str(json).expect("deserialize ConvertOpts")
    }

    #[test]
    fn camelcase_fields_actually_land() {
        let o = from_js(
            r#"{"input":"a.mp4","output":"b.mp4","mode":"video","resolution":"720",
                "format":"mp4_h264","quality":"balanced","targetSizeMb":25.0,
                "trimStart":2.0,"trimEnd":5.0,"fps":15.0,"audioFormat":"mp3",
                "totalDuration":3.5}"#,
        );
        // these are the fields that were silently defaulting before the rename_all fix
        assert_eq!(
            o.total_duration, 3.5,
            "totalDuration must reach total_duration"
        );
        assert_eq!(o.target_size_mb, Some(25.0));
        assert_eq!(o.trim_start, Some(2.0));
        assert_eq!(o.trim_end, Some(5.0));
        assert_eq!(o.audio_format, "mp3");
    }

    #[test]
    fn target_size_builds_two_passes() {
        let o = from_js(
            r#"{"input":"a.mp4","output":"b.mp4","mode":"video","resolution":"source",
                "format":"mp4_h264","quality":"balanced","targetSizeMb":10.0,"totalDuration":60.0}"#,
        );
        assert_eq!(
            build_passes(&o, cpu_encoder("mp4_h264"), false)
                .unwrap()
                .len(),
            2,
            "compress-to-size = two passes"
        );
    }

    #[test]
    fn discord_mode_is_h264_at_source_size_under_the_limit() {
        let mut o = from_js(
            r#"{"input":"a.mov","output":"b.mp4","mode":"discord","resolution":"720",
                "format":"webm","fps":15.0,"targetSizeMb":10.0,"totalDuration":30.0}"#,
        );
        apply_discord_mode(&mut o);
        assert_eq!(o.mode, "video");
        assert_eq!(o.format, "mp4_h264");
        assert_eq!(
            o.resolution, "source",
            "Discord keeps the source resolution"
        );
        assert_eq!(o.fps, None, "and the source frame rate");
        assert!(o.target_size_mb.unwrap() < 10.0, "aims under the limit");

        let passes = build_passes(&o, cpu_encoder(&o.format), false).unwrap();
        assert_eq!(passes.len(), 2, "two passes for an exact size");
        let last = passes[1].join(" ");
        assert!(last.contains("-c:v libx264"), "{last}");
        assert!(last.contains("-pix_fmt yuv420p"), "{last}");
        assert!(last.contains("-c:a aac"), "{last}");
        assert!(last.contains("+faststart"), "{last}");
        assert!(!last.contains("-vf"), "no scaling or fps filter: {last}");

        // a tight size gives the picture the bits, not the audio
        assert_eq!(discord_audio_kbps(5000.0), 128.0);
        assert_eq!(discord_audio_kbps(300.0), 64.0);
    }

    #[test]
    fn quality_builds_single_pass() {
        let o = from_js(
            r#"{"input":"a.mp4","output":"b.mp4","mode":"video","resolution":"1080",
                "format":"mp4_h264","quality":"high","totalDuration":60.0}"#,
        );
        assert_eq!(
            build_passes(&o, cpu_encoder("mp4_h264"), false)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn trim_emits_ss_and_t() {
        let o = from_js(
            r#"{"input":"a.mp4","output":"b.mp4","mode":"video","resolution":"source",
                "format":"mp4_h264","quality":"balanced","trimStart":2.0,"trimEnd":5.0,"totalDuration":3.0}"#,
        );
        let a = input_args(&o, false);
        assert!(a.iter().any(|x| x == "-ss"), "trim start -> -ss");
        let t_idx = a.iter().position(|x| x == "-t").expect("trim -> -t");
        assert_eq!(a[t_idx + 1], "3.000", "duration = end - start");
    }

    #[test]
    fn output_is_tagged_meowverter() {
        let o = from_js(r#"{"input":"a.mp4","output":"b.mp4","mode":"video"}"#);
        let a = input_args(&o, false);
        assert!(
            a.iter()
                .any(|x| x.starts_with("comment=Optimized with Meowverter")),
            "comment tag"
        );
        assert!(
            a.iter().any(|x| x.starts_with("meowverter=")),
            "custom meowverter tag"
        );
    }

    #[test]
    fn delete_original_recycles_and_keeps_marked_name() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path();
        let input = dir.join("orig.mkv");
        let output = dir.join("orig_Meowverter.mp4");
        std::fs::write(&input, b"original").unwrap();
        std::fs::write(&output, b"converted").unwrap();
        let o = from_js(&format!(
            r#"{{"input":{:?},"output":{:?},"mode":"video","deleteOriginal":true}}"#,
            input.to_string_lossy(),
            output.to_string_lossy()
        ));
        let final_out = finish_delete_original(&o, 9);
        assert!(!input.exists(), "original should be recycled");
        assert_eq!(
            final_out,
            output.to_string_lossy(),
            "output keeps its _Meowverter name"
        );
        assert!(
            output.exists(),
            "converted file should still be there, marked"
        );
        let _ = std::fs::remove_file(&output);
    }

    #[test]
    fn nvenc_gpu_vs_cpu_decode_args() {
        let o = from_js(
            r#"{"input":"a.mp4","output":"b.mp4","mode":"video","resolution":"1080",
                "format":"mp4_h265","quality":"balanced","totalDuration":60.0}"#,
        );
        let nv = VideoEnc {
            vendor: Vendor::Nvenc,
            name: "hevc_nvenc",
            family: Family::Hevc,
        };
        // full-GPU pipeline: hwaccel + scale_cuda + nvenc, frames stay on GPU (no pix_fmt)
        let g = &build_passes(&o, nv, true).unwrap()[0];
        assert!(g.iter().any(|x| x == "-hwaccel"));
        assert!(g.iter().any(|x| x.contains("scale_cuda")));
        assert!(g.iter().any(|x| x == "hevc_nvenc"));
        assert!(
            !g.iter().any(|x| x == "yuv420p"),
            "gpu path must not force pix_fmt"
        );
        // CPU-decode fallback: no hwaccel, CPU scale, pix_fmt yuv420p
        let c = &build_passes(&o, nv, false).unwrap()[0];
        assert!(!c.iter().any(|x| x == "-hwaccel"));
        assert!(c.iter().any(|x| x.as_str() == "scale=-2:1080"));
        assert!(c.iter().any(|x| x == "hevc_nvenc"));
        assert!(c.iter().any(|x| x == "yuv420p"));
    }

    #[test]
    fn hardware_encoder_args_per_vendor() {
        let o = from_js(
            r#"{"input":"a.mp4","output":"b.mp4","mode":"video","resolution":"source",
                "format":"mp4_h265","quality":"balanced","totalDuration":60.0}"#,
        );
        // Intel QSV -> global_quality, keeps the hevc tag
        let qsv = &build_passes(
            &o,
            VideoEnc {
                vendor: Vendor::Qsv,
                name: "hevc_qsv",
                family: Family::Hevc,
            },
            false,
        )
        .unwrap()[0];
        assert!(qsv.iter().any(|x| x == "hevc_qsv"));
        assert!(qsv.iter().any(|x| x == "-global_quality"));
        assert!(qsv.iter().any(|x| x == "hvc1"));
        // AMD AMF -> constant QP
        let amf = &build_passes(
            &o,
            VideoEnc {
                vendor: Vendor::Amf,
                name: "hevc_amf",
                family: Family::Hevc,
            },
            false,
        )
        .unwrap()[0];
        assert!(amf.iter().any(|x| x == "hevc_amf"));
        assert!(amf.iter().any(|x| x == "-qp_p"));
        // AV1 in mp4: nvenc -> av1_nvenc + cq, no hevc tag
        let oav = from_js(
            r#"{"input":"a.mp4","output":"b.mp4","mode":"video","resolution":"source",
                "format":"mp4_av1","quality":"balanced","totalDuration":60.0}"#,
        );
        let nav = &build_passes(
            &oav,
            VideoEnc {
                vendor: Vendor::Nvenc,
                name: "av1_nvenc",
                family: Family::Av1,
            },
            false,
        )
        .unwrap()[0];
        assert!(nav.iter().any(|x| x == "av1_nvenc"));
        assert!(nav.iter().any(|x| x == "-cq"));
        assert!(!nav.iter().any(|x| x == "hvc1"), "av1 has no hevc tag");
        // AV1 CPU fallback -> libsvtav1 + crf
        let cav = &build_passes(&oav, cpu_encoder("mp4_av1"), false).unwrap()[0];
        assert!(cav.iter().any(|x| x == "libsvtav1"));
        assert!(cav.iter().any(|x| x == "-crf"));
    }

    #[test]
    fn first_pass_goes_to_the_null_device() {
        let o = from_js(
            r#"{"input":"a.mp4","output":"b.webm","mode":"video","resolution":"source",
                "format":"webm","quality":"balanced","targetSizeMb":10.0,"totalDuration":60.0}"#,
        );
        let passes = build_passes(&o, cpu_encoder("webm"), false).unwrap();
        assert_eq!(passes.len(), 2);
        assert_eq!(passes[0].last().unwrap(), NULL_OUTPUT);
        assert_eq!(passes[1].last().unwrap(), "b.webm");
        #[cfg(not(windows))]
        assert_eq!(
            NULL_OUTPUT, "/dev/null",
            "a literal NUL is a real file here"
        );
    }

    #[test]
    fn stats_stay_in_the_job_directory() {
        assert_eq!(passlog_base("/job/clip.mp4"), Path::new("/job/stats"));
    }

    #[test]
    fn download_progress_never_falls_back_for_the_audio_file() {
        // video + audio: the video fills 90% of the ring, the audio the rest
        assert_eq!(download_percent(0, 2, 0.0), 0.0);
        assert_eq!(download_percent(0, 2, 50.0), 45.0);
        assert_eq!(download_percent(0, 2, 100.0), 90.0);
        assert_eq!(download_percent(1, 2, 0.0), 90.0);
        assert_eq!(download_percent(1, 2, 100.0), 100.0);
        // one file uses the whole ring
        assert_eq!(download_percent(0, 1, 42.0), 42.0);
        // more files than announced, or junk percents, stay within 0-100
        assert!(download_percent(4, 2, 100.0) <= 100.0);
        assert_eq!(download_percent(0, 2, 250.0), 90.0);
        assert_eq!(download_percent(0, 1, -5.0), 0.0);
    }

    // Real `yt-dlp --newline` output (Meowverter's own arguments) for a
    // video+audio download, paths shortened.
    const YTDLP_MERGED: &str = r#"[youtube] Extracting URL: https://www.youtube.com/watch?v=jNQXAC9IVRw
[youtube] jNQXAC9IVRw: Downloading webpage
[info] jNQXAC9IVRw: Downloading 1 format(s): 395+251
[download] Destination: /dl/Me at the zoo [jNQXAC9IVRw].f395.mp4
[download]   0.5% of  218.53KiB at   17.35KiB/s ETA 00:12
[download]  58.1% of  218.53KiB at  688.59KiB/s ETA 00:00
[download] 100.0% of  218.53KiB at  695.67KiB/s ETA 00:00
[download] 100% of  218.53KiB in 00:00:00 at 279.34KiB/s
[download] Destination: /dl/Me at the zoo [jNQXAC9IVRw].f251.webm
[download]   0.4% of  246.27KiB at  122.56KiB/s ETA 00:02
[download]  51.6% of  246.27KiB at  311.26KiB/s ETA 00:00
[download] 100% of  246.27KiB in 00:00:01 at 181.79KiB/s
[Merger] Merging formats into "/dl/Me at the zoo [jNQXAC9IVRw].mp4"
Deleting original file /dl/Me at the zoo [jNQXAC9IVRw].f395.mp4 (pass -k to keep)
[info] Writing '%(filepath)s' to: /dl/path.txt"#;

    fn ring(log: &str) -> Vec<DownloadLine> {
        let mut p = DownloadProgress::new();
        log.lines()
            .map(|l| p.line(l))
            .filter(|l| *l != DownloadLine::Other)
            .collect()
    }

    #[test]
    fn merged_download_fills_the_ring_once() {
        use DownloadLine::*;
        let seen = ring(YTDLP_MERGED);
        let expected = [
            Progress(0.45),
            Progress(52.29),
            Progress(90.0),
            Progress(90.0),
            Progress(90.04),
            Progress(95.16),
            Progress(100.0),
            Finishing(100.0),
        ];
        assert_eq!(seen.len(), expected.len(), "{seen:?}");
        for (got, want) in seen.iter().zip(expected) {
            match (got, &want) {
                (Progress(a), Progress(b)) | (Finishing(a), Finishing(b)) => {
                    assert!((a - b).abs() < 1e-9, "{got:?} vs {want:?}")
                }
                _ => panic!("{got:?} vs {want:?}"),
            }
        }
    }

    #[test]
    fn single_file_download_uses_the_whole_ring() {
        let log = "[info] x: Downloading 1 format(s): 251\n\
                   [download] Destination: /dl/song.webm\n\
                   [download]  50.0% of  3.00MiB at  1.00MiB/s ETA 00:01\n\
                   [ExtractAudio] Destination: /dl/song.mp3";
        assert_eq!(
            ring(log),
            vec![DownloadLine::Progress(50.0), DownloadLine::Finishing(99.0)]
        );
    }

    #[test]
    fn a_title_saying_merging_is_not_the_merge_step() {
        let log = "[info] x: Downloading 1 format(s): 399+251\n\
                   [download] Destination: /dl/Merging Lanes [x].f399.mp4\n\
                   [download]  10.0% of  30.00MiB at  3.00MiB/s ETA 00:09";
        assert_eq!(ring(log), vec![DownloadLine::Progress(9.0)]);
    }

    #[test]
    fn preview_frames_fit_the_requested_height() {
        assert_eq!(thumbnail_scale(None), "scale=480:-2:flags=lanczos");
        assert_eq!(thumbnail_scale(Some(0)), "scale=480:-2:flags=lanczos");
        assert_eq!(
            thumbnail_scale(Some(750)),
            "scale=-2:'trunc(min(ih,750)/2)*2':flags=lanczos"
        );
        assert!(thumbnail_scale(Some(9999)).contains("min(ih,2160)"));
    }

    #[test]
    fn yt_dlp_json_becomes_link_info() {
        let v = serde_json::json!({
            "title": "Song", "duration": 213, "thumbnail": "t.jpg",
            "width": 1920, "height": 1080,
            "formats": [
                {"vcodec": "none", "acodec": "opus", "tbr": 130.0, "filesize": 3_000_000u64},
                {"vcodec": "vp9", "acodec": "none", "height": 1080, "tbr": 2500.0, "filesize": 60_000_000u64},
                {"vcodec": "vp9", "acodec": "none", "height": 720, "tbr": 1200.0, "filesize_approx": 30_000_000u64}
            ]
        });
        let info = yt_info_from(&v);
        assert_eq!(info.title, "Song");
        assert_eq!(info.duration, 213.0, "integer durations still parse");
        assert_eq!((info.width, info.height), (1920, 1080));
        assert_eq!(info.sizes.get("1080"), Some(&63_000_000));
        assert_eq!(info.sizes.get("720"), Some(&33_000_000));
    }

    #[test]
    fn staging_is_unique_and_keeps_the_extension() {
        let folder = tempfile::tempdir().unwrap();
        let mut o = from_js(r#"{"input":"a.mp4","output":"b.mp4","mode":"video"}"#);
        o.output = folder
            .path()
            .join(format!("{}.mp4", "x".repeat(245)))
            .to_string_lossy()
            .into();
        let (_a, first) = stage_output(&o).unwrap();
        let (_b, second) = stage_output(&o).unwrap();
        assert_ne!(first, second);
        assert_ne!(first, Path::new(&o.output));
        assert_eq!(first.extension().unwrap(), "mp4");
    }

    #[test]
    fn unfinished_output_is_removed_unless_kept() {
        let state = AppState::default();
        let dir = temp_path("meowverter_partial_test", "");
        std::fs::create_dir_all(&dir).unwrap();
        let dropped = dir.join(".a.part.mp4");
        let kept = dir.join(".b.part.mp4");
        std::fs::write(&dropped, b"half").unwrap();
        std::fs::write(&kept, b"whole").unwrap();
        {
            let _guard = PartialOutput::new(&state, dropped.clone());
            assert_eq!(
                state.partial.lock().unwrap().as_deref(),
                Some(dropped.as_path())
            );
        }
        assert!(
            !dropped.exists(),
            "a convert that didn't finish leaves nothing"
        );
        assert!(state.partial.lock().unwrap().is_none());
        {
            let mut guard = PartialOutput::new(&state, kept.clone());
            guard.keep();
        }
        assert!(kept.exists(), "a finished file is left alone");
        let _ = std::fs::remove_file(&kept);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn closing_the_app_removes_what_a_job_was_writing() {
        let state = AppState::default();
        let dir = temp_path("meowverter_exit_test", "");
        let pieces = dir.join(".meowverter-dl-1");
        std::fs::create_dir_all(&pieces).unwrap();
        std::fs::write(pieces.join("video.f399.mp4.part"), b"half").unwrap();
        *state.partial.lock().unwrap() = Some(pieces.clone());
        stop_running_job(&state);
        assert!(!pieces.exists());
        assert!(*state.cancel.lock().unwrap());

        let file = dir.join(".clip.part.mp4");
        std::fs::write(&file, b"half").unwrap();
        *state.partial.lock().unwrap() = Some(file.clone());
        stop_running_job(&state);
        assert!(!file.exists());
        let _ = std::fs::remove_dir(&dir);
    }

    // Real ffmpeg 9 output for each case.
    #[test]
    fn ffmpeg_errors_are_explained() {
        let missing = "[in#0 @ 0x56057aacb940] Error opening input: No such file or directory\n\
                       Error opening input file media/missing.mp4.\n\
                       Error opening input files: No such file or directory\n";
        let e = explain_ffmpeg_error(missing);
        assert!(e.message.contains("can't be found"), "{e:?}");
        assert!(!e.retry, "another encoder can't find the file either");

        let damaged = "[in#0 @ 0x55b993db3c40] moov atom not found\n\
                       [in#0 @ 0x55b993db3940] Error opening input: Invalid data found when processing input\n\
                       Error opening input file media/truncated.mp4.\n\
                       Error opening input files: Invalid data found when processing input\n";
        let e = explain_ffmpeg_error(damaged);
        assert!(e.message.contains("incomplete or damaged"), "{e:?}");
        assert!(!e.retry);

        let denied =
            "[out#0/mp4 @ 0x55d04f7fab00] Error opening output ro/o.mp4: Permission denied\n\
                      Error opening output file ro/o.mp4.\n\
                      Error opening output files: Permission denied\n";
        let e = explain_ffmpeg_error(denied);
        assert!(e.message.contains("isn't allowed to save"), "{e:?}");
        assert!(!e.retry);

        let full = "[out#0/mp4 @ 0x1] Error writing trailer: No space left on device\nConversion failed!\n";
        let e = explain_ffmpeg_error(full);
        assert!(e.message.contains("disk is full"), "{e:?}");
        assert!(!e.retry);

        let no_audio = "[out#0/mp3 @ 0x5634c91be840] Output file does not contain any stream\n\
                        Error opening output file o.mp3.\n\
                        Error opening output files: Invalid argument\n";
        let e = explain_ffmpeg_error(no_audio);
        assert!(e.message.contains("nothing in that file"), "{e:?}");
        assert!(!e.retry);
    }

    #[test]
    fn an_encoder_failure_still_steps_down_to_the_next_encoder() {
        let nvenc = "[vost#0:0/hevc_nvenc @ 0x5557ed864c00] [enc:hevc_nvenc @ 0x5557ed825100] Could not open encoder before EOF\n\
                     [vost#0:0/hevc_nvenc @ 0x5557ed864c00] Task finished with error code: -22 (Invalid argument)\n\
                     [vost#0:0/hevc_nvenc @ 0x5557ed864c00] Terminating thread with return code -22 (Invalid argument)\n\
                     [out#0/mp4 @ 0x5557ed857c80] Nothing was written into output file, because at least one of its streams received no packets.\n\
                     [aac @ 0x5557eec25080] Qavg: 102.903\n\
                     Conversion failed!\n";
        let e = explain_ffmpeg_error(nvenc);
        assert!(e.retry);
        // the line that says something, without the "[component @ address]" prefixes
        assert_eq!(e.message, "Could not open encoder before EOF");

        let unknown = "[vost#0:0 @ 0x5647e8d88a40] Unknown encoder 'hevc_nvenc'\n\
                       [vost#0:0 @ 0x5647e8d88a40] Error selecting an encoder\n\
                       Error opening output file o.mp4.\n\
                       Error opening output files: Encoder not found\n";
        let e = explain_ffmpeg_error(unknown);
        assert!(
            e.retry,
            "a missing encoder is exactly what the fallback is for"
        );

        // a library that can't be loaded mentions a missing file, but it is
        // not the user's file that is missing
        let lib =
            "[hevc_nvenc @ 0x1] Cannot load libnvidia-encode.so.1: No such file or directory\n\
                   Conversion failed!\n";
        assert!(explain_ffmpeg_error(lib).retry);

        assert_eq!(
            explain_ffmpeg_error("").message,
            "FFmpeg stopped without saying why."
        );
    }

    #[test]
    fn download_status_shows_speed_and_time_left() {
        assert_eq!(
            download_status("[download]  58.1% of  218.53KiB at  688.59KiB/s ETA 00:12"),
            "Downloading… 688.59KiB/s · 0:12 left"
        );
        assert_eq!(
            download_status(
                "[download]  12.0% of ~  1.20GiB at    3.20MiB/s ETA 01:05:09 (frag 3/90)"
            ),
            "Downloading… 3.20MiB/s · 1:05:09 left"
        );
        assert_eq!(
            download_status("[download]   0.0% of  218.53KiB at  Unknown B/s ETA Unknown"),
            "Downloading…"
        );
        assert_eq!(
            download_status("[download] 100% of  218.53KiB in 00:00:00 at 279.34KiB/s"),
            "Downloading… 279.34KiB/s"
        );
    }

    #[test]
    fn a_long_log_keeps_only_its_end() {
        let mut log = Vec::new();
        for i in 0..20_000 {
            log.extend_from_slice(format!("warning {i}\n").as_bytes());
        }
        log.extend_from_slice(b"caf\xff broke\nthe real error\n"); // not valid UTF-8
        let tail = drain_tail(std::io::Cursor::new(log), 4000).join().unwrap();
        assert!(tail.len() <= 4000 + 8);
        assert!(tail.ends_with("the real error\n"));
        assert!(tail.contains("broke"), "odd bytes don't lose the rest");
    }

    // ---- whole converts, run for real against the mock runtime (no window).
    // They need ffmpeg and are skipped on a machine without it.

    struct Rig {
        app: tauri::App<tauri::test::MockRuntime>,
        events: std::sync::mpsc::Receiver<serde_json::Value>,
        dir: PathBuf,
    }

    fn rig(name: &str) -> Option<Rig> {
        use tauri::Listener;
        let ffmpeg = on_path("ffmpeg")?;
        let app = tauri::test::mock_builder()
            .manage(AppState::default())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .ok()?;
        let (tx, events) = std::sync::mpsc::channel();
        app.listen("convert", move |event| {
            if let Ok(v) = serde_json::from_str(event.payload()) {
                let _ = tx.send(v);
            }
        });
        let dir = temp_path(&format!("meowverter_e2e_{name}"), "");
        std::fs::create_dir_all(&dir).ok()?;
        let _ = ffmpeg;
        Some(Rig { app, events, dir })
    }

    impl Rig {
        /// A synthetic clip: `secs` of test pattern, with or without a tone.
        fn clip(&self, name: &str, secs: u32, size: &str, audio: bool) -> String {
            let path = self.dir.join(name);
            let mut cmd = Command::new("ffmpeg");
            cmd.args(["-v", "error", "-y", "-f", "lavfi", "-i"])
                .arg(format!("testsrc2=s={size}:r=30:d={secs}"));
            if audio {
                cmd.args(["-f", "lavfi", "-i"])
                    .arg(format!("sine=f=440:d={secs}"));
            }
            cmd.args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ]);
            if audio {
                cmd.args(["-c:a", "aac", "-shortest"]);
            }
            assert!(cmd.arg(&path).status().unwrap().success(), "test clip");
            path.to_string_lossy().to_string()
        }

        fn opts(&self, input: &str, output: &str, mode: &str) -> ConvertOpts {
            let mut o = from_js(
                r#"{"input":"","output":"","mode":"video","resolution":"source",
                "format":"mp4_h264","quality":"small","audioFormat":"mp3","silent":true}"#,
            );
            o.input = input.to_string();
            o.output = self.dir.join(output).to_string_lossy().to_string();
            o.mode = mode.to_string();
            o
        }

        /// Waits for the convert to end; returns its last event.
        fn outcome(&self) -> serde_json::Value {
            loop {
                let v = self
                    .events
                    .recv_timeout(Duration::from_secs(120))
                    .expect("the convert never finished");
                if v["stage"] != "progress" {
                    return v;
                }
            }
        }

        fn files(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&self.dir)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect();
            names.sort();
            names
        }

        fn job_is_over(&self) {
            let state = self.app.state::<AppState>();
            for _ in 0..200 {
                if !*state.active_job.lock().unwrap() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the job never let go");
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_convert_ends_under_its_real_name_only() {
        let Some(rig) = rig("done") else { return };
        // spaces, quotes, brackets, a percent sign and non-Latin text
        let input = rig.clip("ünï 'q' [b] 100% – 日本語 #1.mp4", 2, "320x240", true);
        // totalDuration is left out, as when Convert is hit before the probe lands
        let opts = rig.opts(
            &input,
            "ünï 'q' [b] 100% – 日本語 #1_Meowverter.mp4",
            "video",
        );
        let wanted = opts.output.clone();
        begin_convert(rig.app.handle().clone(), opts).unwrap();
        let done = rig.outcome();
        assert_eq!(done["stage"], "done", "{done}");
        assert_eq!(done["output"], wanted.as_str());
        assert!(done["outputSize"].as_u64().unwrap() > 1000);
        rig.job_is_over();
        assert_eq!(
            rig.files(),
            vec![
                "ünï 'q' [b] 100% – 日本語 #1.mp4",
                "ünï 'q' [b] 100% – 日本語 #1_Meowverter.mp4"
            ],
            "no partial file is left"
        );
        // the length was found for it: the real file plays for ~2 s
        let state = rig.app.state::<AppState>();
        let info = probe_media(&state, &wanted).unwrap();
        assert!((info.duration - 2.0).abs() < 0.3, "{}", info.duration);
    }

    #[test]
    fn a_cancelled_convert_leaves_nothing_behind() {
        let Some(rig) = rig("cancel") else { return };
        let input = rig.clip("long.mp4", 40, "1280x720", true);
        let mut opts = rig.opts(&input, "long_Meowverter.webm", "video");
        opts.format = "webm".into(); // VP9 on the CPU: slow enough to catch mid-way
        opts.total_duration = 40.0;
        begin_convert(rig.app.handle().clone(), opts).unwrap();
        // the partial file shows up while ffmpeg runs, the real name doesn't
        let state = rig.app.state::<AppState>();
        let partial = || {
            state
                .partial
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|p| p.exists())
        };
        for _ in 0..300 {
            if partial() && state.child.lock().unwrap().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(partial(), "ffmpeg writes under the partial name");
        assert!(!rig.dir.join("long_Meowverter.webm").exists());
        // a second job is refused while this one runs
        let again = rig.opts(&input, "other.mp4", "video");
        assert!(begin_convert(rig.app.handle().clone(), again).is_err());

        request_cancel(&state);
        assert_eq!(rig.outcome()["stage"], "cancelled");
        rig.job_is_over();
        assert_eq!(rig.files(), vec!["long.mp4"]);
        assert!(state.child.lock().unwrap().is_none(), "ffmpeg was reaped");
    }

    #[test]
    fn a_failed_convert_explains_itself_and_leaves_nothing() {
        let Some(rig) = rig("fail") else { return };
        // ripping the audio of a clip that has none
        let silent = rig.clip("silent clip.mp4", 1, "320x240", false);
        let opts = rig.opts(&silent, "silent clip_Meowverter.mp3", "audio");
        begin_convert(rig.app.handle().clone(), opts).unwrap();
        let failed = rig.outcome();
        assert_eq!(failed["stage"], "error", "{failed}");
        assert!(
            failed["message"]
                .as_str()
                .unwrap()
                .contains("nothing in that file"),
            "{failed}"
        );
        rig.job_is_over();
        assert_eq!(rig.files(), vec!["silent clip.mp4"]);

        // not a media file at all
        let fake = rig.dir.join("fake.mp4");
        std::fs::write(&fake, b"not a video").unwrap();
        let opts = rig.opts(fake.to_str().unwrap(), "fake_Meowverter.mp4", "video");
        begin_convert(rig.app.handle().clone(), opts).unwrap();
        let failed = rig.outcome();
        assert!(
            failed["message"].as_str().unwrap().contains("damaged"),
            "{failed}"
        );
        rig.job_is_over();
        assert_eq!(rig.files(), vec!["fake.mp4", "silent clip.mp4"]);

        // an original that is gone is refused before anything starts
        let opts = rig.opts(
            rig.dir.join("gone.mp4").to_str().unwrap(),
            "gone_Meowverter.mp4",
            "video",
        );
        let refused = begin_convert(rig.app.handle().clone(), opts).unwrap_err();
        assert!(refused.contains("can't be found"), "{refused}");
    }

    #[test]
    fn a_discord_clip_fits_and_keeps_resolution_and_frame_rate() {
        let Some(rig) = rig("discord") else { return };
        // busy 720p60 footage, so the size target actually has to squeeze
        let input = rig.dir.join("game clip.mkv");
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc2=s=1280x720:r=60:d=8,noise=alls=40:allf=t")
            .args(["-f", "lavfi", "-i", "sine=f=440:d=8"])
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "10",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&input)
            .status()
            .unwrap();
        assert!(made.success());
        let mut opts = rig.opts(
            input.to_str().unwrap(),
            "game clip_Meowverter.mp4",
            "discord",
        );
        opts.target_size_mb = Some(2.0);
        opts.total_duration = 8.0;
        begin_convert(rig.app.handle().clone(), opts).unwrap();
        let done = rig.outcome();
        assert_eq!(done["stage"], "done", "{done}");
        rig.job_is_over();

        let out = rig.dir.join("game clip_Meowverter.mp4");
        let bytes = std::fs::metadata(&out).unwrap().len();
        assert!(bytes <= 2 * 1024 * 1024, "over the limit: {bytes} bytes");
        assert!(
            bytes > 1024 * 1024,
            "uses the room it was given: {bytes} bytes"
        );
        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=codec_name,width,height,r_frame_rate",
                "-of",
                "csv=p=0",
            ])
            .arg(&out)
            .output()
            .unwrap();
        let probe = String::from_utf8_lossy(&probe.stdout);
        assert_eq!(probe.trim(), "h264,1280,720,60/1");
    }

    #[test]
    fn a_convert_never_overwrites_and_can_make_its_folder() {
        let Some(rig) = rig("unique") else { return };
        let input = rig.clip("clip.mp4", 1, "320x240", true);
        std::fs::write(rig.dir.join("clip_Meowverter.gif"), b"keep me").unwrap();
        let mut opts = rig.opts(&input, "clip_Meowverter.gif", "gif");
        opts.fps = Some(10.0);
        begin_convert(rig.app.handle().clone(), opts).unwrap();
        let done = rig.outcome();
        assert_eq!(done["stage"], "done", "{done}");
        assert!(done["output"]
            .as_str()
            .unwrap()
            .ends_with("clip_Meowverter_2.gif"));
        assert_eq!(
            std::fs::read(rig.dir.join("clip_Meowverter.gif")).unwrap(),
            b"keep me"
        );
        rig.job_is_over();

        // a chosen output folder that doesn't exist yet (a deleted queue folder)
        let opts = rig.opts(&input, "new folder/clip_Meowverter.mp3", "audio");
        begin_convert(rig.app.handle().clone(), opts).unwrap();
        let done = rig.outcome();
        assert_eq!(done["stage"], "done", "{done}");
        assert!(rig.dir.join("new folder/clip_Meowverter.mp3").is_file());
        rig.job_is_over();
    }

    #[test]
    fn existing_output_gets_a_unique_name() {
        let dir = temp_path("meowverter_collision_test", "");
        std::fs::create_dir_all(&dir).unwrap();
        let existing = dir.join("clip_Meowverter.mp4");
        std::fs::write(&existing, b"keep me").unwrap();

        let picked = available_output_path(existing.to_str().unwrap());
        assert!(picked.ends_with("clip_Meowverter_2.mp4"));
        assert_eq!(std::fs::read(&existing).unwrap(), b"keep me");

        let _ = std::fs::remove_file(&existing);
        let _ = std::fs::remove_dir(&dir);
    }
    #[test]
    fn rejects_options_credentials_and_unrelated_music_hosts() {
        for raw in ["--version", "file:///tmp/test", "https://example.org/\n"] {
            assert!(web_link(raw).is_err());
        }
        let mut protected = reqwest::Url::parse("https://example.org").unwrap();
        protected.set_username("example").unwrap();
        assert!(web_link(protected.as_str()).is_err());
        let url = web_link("https://open.spotify.com/track/1").unwrap();
        assert_eq!(music_domain(&url), Some("spotify.com"));
        for raw in ["https://notspotify.com", "https://example.org/?spotify.com"] {
            assert!(music_domain(&web_link(raw).unwrap()).is_none());
        }
        assert!(!valid_resolution("360,scale=720"));
        assert!(!valid_resolution("-2"));
    }

    #[test]
    fn another_job_cannot_clobber_a_finished_file() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::write(&a, "new").unwrap();
        std::fs::write(&b, "existing").unwrap();
        assert!(publish(&a, &b).is_err());
        assert_eq!(std::fs::read_to_string(b).unwrap(), "existing");
    }

    #[test]
    fn changing_recording_invalidates_stamp() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let before = file_stamp(file.path()).unwrap();
        std::fs::write(file.path(), "new data").unwrap();
        assert_ne!(before, file_stamp(file.path()).unwrap());
    }

    #[test]
    fn ffmpeg_format_matrix_and_privacy() {
        let Some(rig) = rig("formats") else { return };
        let raw = rig.clip("raw.mp4", 2, "320x240", true);
        let source = rig.dir.join("tagged.mp4");
        assert!(Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-i",
                &raw,
                "-c",
                "copy",
                "-metadata",
                "artist=test_private_artist",
                "-metadata",
                "title=test_private_title"
            ])
            .arg(&source)
            .status()
            .unwrap()
            .success());
        let input = source.to_str().unwrap();
        let state = rig.app.state::<AppState>();
        let preview = grab_frame(&state, input, 0.2, Some(180)).unwrap();
        assert!(preview.starts_with("data:image/jpeg;base64,/9j/"));
        let estimate = gif_estimate(
            &state,
            &GifEstOpts {
                input: input.into(),
                resolution: "360".into(),
                fps: 10.,
                start: 0.,
                duration: 1.,
                gif_quality: 3,
            },
        )
        .unwrap();
        assert!(estimate > 1024);
        for (mode, fmt, ext, codec, target) in [
            ("video", "mp4_h265", "mp4", "hevc", false),
            ("video", "mp4_h265", "mp4", "hevc", true),
            ("video", "mp4_av1", "mp4", "av1", false),
            ("video", "webm", "webm", "vp9", false),
            ("video", "webm", "webm", "vp9", true),
            ("audio", "mp3", "mp3", "mp3", false),
            ("audio", "m4a", "m4a", "aac", false),
            ("audio", "wav", "wav", "pcm_s16le", false),
            ("gif", "gif", "gif", "gif", false),
        ] {
            let mut opts = rig.opts(input, &format!("{fmt}-{target}.{ext}"), mode);
            if mode == "audio" {
                opts.audio_format = fmt.into()
            } else {
                opts.format = fmt.into()
            }
            if target {
                opts.target_size_mb = Some(0.08);
            }
            opts.trim_start = Some(0.25);
            opts.trim_end = Some(1.25);
            opts.total_duration = 1.0;
            let output = opts.output.clone();
            begin_convert(rig.app.handle().clone(), opts).unwrap();
            let event = rig.outcome();
            rig.job_is_over();
            assert_eq!(event["stage"], "done", "{fmt}-{target}: {event}");
            let info = probe_media(&state, &output).unwrap();
            assert_eq!(
                if mode == "audio" {
                    info.acodec
                } else {
                    info.vcodec
                },
                codec
            );
            assert!(
                (info.duration - 1.0).abs() < 0.15,
                "{fmt}: {}",
                info.duration
            );
            let meta = Command::new("ffprobe")
                .args(["-v", "error", "-show_format", "-show_streams", &output])
                .output()
                .unwrap();
            assert!(!String::from_utf8_lossy(&meta.stdout).contains("test_private_"));
            if fmt == "mp4_h265" && !target {
                let filters = Command::new("ffmpeg")
                    .args(["-hide_banner", "-filters"])
                    .output()
                    .unwrap();
                if String::from_utf8_lossy(&filters.stdout).contains(" libvmaf ") {
                    let score = vmaf_score(
                        &state,
                        &VmafOpts {
                            reference: input.into(),
                            distorted: output,
                            ref_start: 0.25,
                            seconds: 1.0,
                        },
                    )
                    .unwrap();
                    assert!(score.is_finite());
                }
            }
        }
    }
    // Optional real yt-dlp test. A local HTTP server serves only a generated fixture.
    #[test]
    #[ignore = "requires loopback, Python and yt-dlp"]
    fn loopback_download() {
        use std::io::BufRead;
        let rig = rig("loopback").expect("FFmpeg and the mock app");
        let yt = which("yt-dlp").expect("yt-dlp");
        rig.clip("sample.mp4", 1, "320x240", true);
        let mut server = Command::new("python")
            .args([
                "-u",
                "-c",
                r#"
from http.server import HTTPServer,SimpleHTTPRequestHandler
server=HTTPServer(('localhost',0),SimpleHTTPRequestHandler)
print(server.server_port)
server.serve_forever()
"#,
            ])
            .current_dir(&rig.dir)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let port = BufReader::new(server.stdout.take().unwrap())
            .lines()
            .next()
            .unwrap()
            .unwrap();
        let url = format!("http://localhost:{port}/sample.mp4");
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let state = rig.app.state::<AppState>();
            let downloads = rig.dir.join("downloads");
            for mode in ["video", "video", "audio"] {
                let opts = YtDownloadOpts {
                    url: url.clone(),
                    mode: mode.into(),
                    quality: "best".into(),
                    format: "mp4".into(),
                    trim_start: None,
                    trim_end: None,
                };
                download_to(
                    rig.app.handle(),
                    &opts,
                    &downloads,
                    &yt,
                    &ffmpeg_dir(&state),
                )
                .unwrap();
            }
            let mut types: Vec<_> = std::fs::read_dir(downloads)
                .unwrap()
                .map(|item| {
                    item.unwrap()
                        .path()
                        .extension()
                        .unwrap()
                        .to_string_lossy()
                        .to_string()
                })
                .collect();
            types.sort();
            assert_eq!(types, ["mp3", "mp4", "mp4"]);
        }));
        let _ = server.kill();
        let _ = server.wait();
        result.unwrap();
    }
}
