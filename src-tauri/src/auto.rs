//! Auto converter. `meowverter --auto-convert` runs without a window (on Linux
//! as a systemd user service) and converts every big video in one folder, one
//! file at a time, with the same encoder choice as the Convert button.
//!
//! Originals stay in place by default. An explicit delete_originals setting
//! enables moving unchanged copies and recycling verified sources. A name,
//! duration or journal entry alone never authorizes removing a recording.
//!
//! The window talks to the worker through JSON files in its state folder:
//! the worker writes `status.json`, the window writes `control.json`.

#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

use super::*;
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

/// Copies are written here (inside the destination, so the final rename never
/// crosses a filesystem) and only renamed out once they are verified.
const STAGING: &str = ".meowverter-auto-tmp";
/// Below this the status is treated as stale: the worker writes at least every
/// few seconds in every state, including while it waits.
const FRESH_SECS: u64 = 30;
const MAX_ATTEMPTS: u32 = 2;
const MEDIA: &[&str] = &[
    "mp4", "mkv", "mov", "avi", "webm", "flv", "wmv", "m4v", "ts", "mpg", "mpeg",
];

pub fn state_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("MEOWVERTER_AUTO_DIR") {
        return PathBuf::from(d); // tests point this somewhere disposable
    }
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Meowverter")
        .join("autoconvert")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Config {
    pub source: String,
    pub dest: String,
    /// only files bigger than this many MiB are converted
    pub min_size_mb: f64,
    pub format: String,
    pub quality: String,
    pub resolution: String,
    /// a copy is kept only if it is smaller than this share of the original
    pub max_ratio: f64,
    pub delete_originals: bool,
    pub pause_while_gaming: bool,
    /// a running process whose command line contains one of these is a game
    pub game_patterns: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            source: String::new(),
            dest: String::new(),
            min_size_mb: 300.0,
            format: "mp4_h265".into(),
            quality: "balanced".into(),
            resolution: "source".into(),
            max_ratio: 0.9,
            delete_originals: false,
            pause_while_gaming: true,
            game_patterns: vec![
                "SteamLaunch AppId=".into(), // every Steam game runs under this
                "net.minecraft.".into(),
                "net.fabricmc.".into(),
                "org.quiltmc.".into(),
                "minecraft.launcher.brand".into(),
            ],
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Control {
    /// stay idle until the window resumes; survives reboots
    pub paused: bool,
    /// "" | "pause" | "shutdown" - acted on once the current file is finished
    pub after_current: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Status {
    pub pid: u32,
    pub updated: u64,
    /// converting | paused_for_game | waiting_game | paused | waiting_disk |
    /// waiting_drive | shutting_down | done
    pub state: String,
    pub detail: String,
    pub current: String,
    pub percent: f64,
    pub speed: String,
    pub eta_secs: f64,
    pub done: usize,
    pub remaining: usize,
    pub failed: usize,
    pub saved_bytes: u64,
    pub last_error: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Entry {
    /// converted | kept_original | moved_converted | failed
    outcome: String,
    attempts: u32,
    source_id: Option<FileStamp>,
    src_size: u64,
    out_size: u64,
    out: String,
    error: String,
    at: u64,
}

fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Writes through a temporary file and a rename, so a reader (or a power cut)
/// never sees half a file. `sync` also flushes it to disk first.
fn write_json<T: Serialize>(path: &Path, value: &T, sync: bool) -> std::io::Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    serde_json::to_writer(&mut tmp, value).map_err(std::io::Error::other)?;
    if sync {
        tmp.as_file().sync_all()?;
    }
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// window side (all platforms): read the worker's status, send it requests
// ---------------------------------------------------------------------------

/// What the window shows. `running` = the worker updated its status recently.
pub fn ui_status() -> serde_json::Value {
    let dir = state_dir();
    let path = dir.join("status.json");
    if !path.exists() {
        return serde_json::json!({ "available": false });
    }
    let status: Status = read_json(&path);
    let control: Control = read_json(&dir.join("control.json"));
    let running = now().saturating_sub(status.updated) <= FRESH_SECS;
    serde_json::json!({
        "available": true,
        "running": running,
        "status": status,
        "control": control,
    })
}

pub fn ui_control(action: &str) -> Result<serde_json::Value, String> {
    let dir = state_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("control.json");
    let mut c: Control = read_json(&path);
    match action {
        "pause_after" => c.after_current = "pause".into(),
        "shutdown_after" => c.after_current = "shutdown".into(),
        "cancel_request" => c.after_current.clear(),
        "resume" => {
            c.paused = false;
            c.after_current.clear();
        }
        other => return Err(format!("unknown action {other}")),
    }
    write_json(&path, &c, true).map_err(|e| e.to_string())?;
    // a stopped worker (finished, or never started this session) comes back
    #[cfg(target_os = "linux")]
    if action == "resume" {
        let _ = new_cmd("systemctl")
            .args(["--user", "start", "meowverter-auto.service"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok(ui_status())
}

// ---------------------------------------------------------------------------
// the worker (Linux)
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
pub use worker::run;

#[cfg(target_os = "linux")]
mod worker {
    use super::*;
    use std::sync::Arc;

    struct Probe {
        duration: f64,
        has_video: bool,
        audio: usize,
        meowverter: bool,
        /// made by HandBrake: already a converted copy
        preconverted: bool,
    }

    fn probe(ffprobe: &Path, path: &Path) -> Result<Probe, String> {
        let out = new_cmd(ffprobe)
            .args(["-v", "error", "-print_format", "json", "-protocol_whitelist", "file", "-show_entries", "format=duration:format_tags=encoder,comment,meowverter:stream=codec_type:stream_disposition=attached_pic"])
            .arg(path)
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!(
                "ffprobe: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let v: serde_json::Value =
            serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
        let format = v.get("format");
        let duration = format
            .and_then(|f| f.get("duration"))
            .and_then(|d| d.as_str())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0);
        let meowverter = format
            .and_then(|f| f.get("tags"))
            .and_then(|t| t.as_object())
            .map(|tags| {
                tags.iter().any(|(k, val)| {
                    k.eq_ignore_ascii_case("meowverter")
                        || (k.eq_ignore_ascii_case("comment")
                            && val
                                .as_str()
                                .is_some_and(|s| s.to_lowercase().contains("meowverter")))
                })
            })
            .unwrap_or(false);
        let preconverted = format
            .and_then(|f| f.get("tags"))
            .and_then(|t| t.as_object())
            .is_some_and(|tags| {
                tags.iter().any(|(k, val)| {
                    k.eq_ignore_ascii_case("encoder")
                        && val
                            .as_str()
                            .is_some_and(|s| s.to_lowercase().contains("handbrake"))
                })
            });
        let streams = v["streams"].as_array().ok_or("missing streams")?;
        let kind = |s: &serde_json::Value, k: &str| {
            s.get("codec_type").and_then(|c| c.as_str()) == Some(k)
        };
        Ok(Probe {
            duration,
            // cover art is a "video" stream too; it doesn't count
            has_video: streams.iter().any(|s| {
                kind(s, "video")
                    && s.get("disposition")
                        .and_then(|d| d.get("attached_pic"))
                        .and_then(|a| a.as_i64())
                        != Some(1)
            }),
            audio: streams.iter().filter(|s| kind(s, "audio")).count(),
            meowverter,
            preconverted,
        })
    }

    /// Checks a finished copy against its original: a video stream, every
    /// audio track, the same length, and a clean decode of every frame.
    fn verify(ff: &Path, fp: &Path, copy: &Path, original: &Probe) -> Result<(), String> {
        let p = probe(fp, copy)?;
        if !p.has_video {
            return Err("the copy has no video".into());
        }
        if p.audio != original.audio {
            return Err(format!(
                "the copy has {} audio track(s), the original {}",
                p.audio, original.audio
            ));
        }
        let tolerance = (original.duration * 0.005).clamp(0.1, 1.0);
        if !p.duration.is_finite()
            || p.duration <= 0.0
            || (p.duration - original.duration).abs() > tolerance
        {
            return Err(format!(
                "the copy is {:.1} s long, the original {:.1} s",
                p.duration, original.duration
            ));
        }
        let out = new_cmd(ff)
            .args([
                "-v",
                "error",
                "-nostdin",
                "-xerror",
                "-protocol_whitelist",
                "file",
                "-i",
            ])
            .arg(copy)
            .args(["-map", "0:V:0", "-map", "0:a?", "-f", "null", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| e.to_string())?;
        let errors = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() || !errors.trim().is_empty() {
            let first = errors
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("decode failed");
            return Err(format!("the copy doesn't decode cleanly: {first}"));
        }
        Ok(())
    }

    /// A command line of a running process that looks like a game.
    fn game_running(patterns: &[String]) -> Option<String> {
        if patterns.is_empty() {
            return None;
        }
        let me = std::process::id();
        for e in std::fs::read_dir("/proc").ok()?.flatten() {
            let name = e.file_name();
            let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            if pid == me {
                continue;
            }
            let Ok(raw) = std::fs::read(e.path().join("cmdline")) else {
                continue;
            };
            let cmd = String::from_utf8_lossy(&raw).replace('\0', " ");
            if let Some(p) = patterns
                .iter()
                .find(|p| !p.is_empty() && cmd.contains(p.as_str()))
            {
                return Some(game_label(&cmd, p));
            }
        }
        None
    }

    fn game_label(cmd: &str, pattern: &str) -> String {
        if pattern.starts_with("SteamLaunch") {
            let id = cmd
                .split("AppId=")
                .nth(1)
                .and_then(|s| s.split_whitespace().next())
                .unwrap_or("?");
            return format!("Steam game {id}");
        }
        "Minecraft".into()
    }

    fn free_bytes(dir: &Path) -> Option<u64> {
        let out = Command::new("df")
            .args(["--output=avail", "-B1"])
            .arg(dir)
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .nth(1)?
            .trim()
            .parse()
            .ok()
    }

    /// `dir/name`, or `dir/stem_2.ext`, `_3`... - never an existing file.
    fn unique_path(dir: &Path, name: &str) -> PathBuf {
        let first = dir.join(name);
        if !first.exists() {
            return first;
        }
        let p = Path::new(name);
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
        let ext = p.extension().and_then(|s| s.to_str());
        (2..100_000)
            .map(|n| match ext {
                Some(e) => dir.join(format!("{stem}_{n}.{e}")),
                None => dir.join(format!("{stem}_{n}")),
            })
            .find(|c| !c.exists())
            .unwrap_or(first)
    }

    /// Moves a file into `dest` without ever replacing something there. Both
    /// folders are on one filesystem, so this is a rename: no copying.
    fn move_into(src: &Path, dest: &Path) -> Result<PathBuf, String> {
        let name = src
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("bad file name")?;
        let target = unique_path(dest, name);
        // Only remove the source name after a no-clobber publish.
        publish(src, &target).map_err(|e| e.to_string())?;
        sync_dir(dest);
        Ok(target)
    }

    fn sync_dir(dir: &Path) {
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }

    fn signal(pid: u32, sig: &str) {
        let _ = Command::new("kill")
            .args([sig, &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    fn log(msg: &str) {
        eprintln!("{msg}"); // the systemd journal timestamps it
    }

    struct Worker {
        dir: PathBuf,
        cfg: Config,
        app: AppState,
        ff: PathBuf,
        fp: PathBuf,
        journal: HashMap<String, Entry>,
        st: Status,
        last_write: Instant,
    }

    enum Outcome {
        Converted,
        NoGain,
        Failed(String),
    }

    impl Worker {
        fn status(&mut self, state: &str, detail: &str) {
            self.st.state = state.into();
            self.st.detail = detail.into();
            self.write_status();
        }

        fn write_status(&mut self) {
            self.st.pid = std::process::id();
            self.st.updated = now();
            let _ = write_json(&self.dir.join("status.json"), &self.st, false);
            self.last_write = Instant::now();
        }

        fn save_journal(&self) {
            if let Err(e) = write_json(&self.dir.join("journal.json"), &self.journal, true) {
                log(&format!("couldn't save the journal: {e}"));
            }
        }

        fn record(&mut self, name: &str, mut e: Entry) {
            e.at = now();
            self.journal.insert(name.to_string(), e);
            self.save_journal();
        }

        fn counts(&mut self) {
            self.st.done = self
                .journal
                .values()
                .filter(|e| {
                    matches!(
                        e.outcome.as_str(),
                        "converted" | "kept_original" | "moved_converted"
                    )
                })
                .count();
            self.st.failed = self
                .journal
                .values()
                .filter(|e| e.outcome == "failed" && e.attempts >= MAX_ATTEMPTS)
                .count();
            self.st.saved_bytes = self
                .journal
                .values()
                .filter(|e| e.outcome == "converted")
                .map(|e| e.src_size.saturating_sub(e.out_size))
                .sum();
        }

        /// Sleeps in short steps so the status stays fresh.
        fn wait(&mut self, secs: u64) {
            for _ in 0..secs {
                std::thread::sleep(Duration::from_secs(1));
                if self.last_write.elapsed() > Duration::from_secs(5) {
                    self.write_status();
                }
            }
        }

        fn game(&self) -> Option<String> {
            if self.cfg.pause_while_gaming {
                game_running(&self.cfg.game_patterns)
            } else {
                None
            }
        }

        /// Runs one ffmpeg pass. Ok(true) = finished, Ok(false) = the copy is
        /// already too big to be worth it.
        fn run_pass(
            &mut self,
            args: &[String],
            part: &Path,
            src_size: u64,
            duration: f64,
        ) -> Result<bool, String> {
            let mut child = new_cmd(&self.ff)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("couldn't start ffmpeg: {e}"))?;
            let pid = child.id();
            let stdout = child.stdout.take().unwrap();
            let stderr = child.stderr.take().unwrap();
            let progress = Arc::new(Mutex::new((0.0f64, String::new())));
            let p2 = progress.clone();
            let reader = std::thread::spawn(move || {
                let mut speed = String::new();
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Some(v) = line.strip_prefix("out_time_us=") {
                        if let Ok(us) = v.trim().parse::<f64>() {
                            *p2.lock().unwrap() = (us / 1e6, speed.clone());
                        }
                    } else if let Some(v) = line.strip_prefix("speed=") {
                        speed = v.trim().to_string();
                    }
                }
            });
            let err_reader = drain_tail(stderr, 6000);
            let limit = src_size as f64 * self.cfg.max_ratio;
            let mut frozen: Option<String> = None;
            let mut too_big = false;
            let status = loop {
                if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
                    break s;
                }
                // a game started: freeze ffmpeg where it is, thaw it afterwards
                match (self.game(), &frozen) {
                    (Some(g), None) => {
                        signal(pid, "-STOP");
                        log(&format!("paused for {g}"));
                        self.st.detail = format!("Paused while {g} runs");
                        self.st.state = "paused_for_game".into();
                        frozen = Some(g);
                    }
                    (None, Some(_)) => {
                        signal(pid, "-CONT");
                        log("game closed, continuing");
                        self.st.state = "converting".into();
                        self.st.detail.clear();
                        frozen = None;
                    }
                    _ => {}
                }
                if frozen.is_none() {
                    let (secs, speed) = progress.lock().unwrap().clone();
                    let frac = (secs / duration.max(0.1)).clamp(0.0, 1.0);
                    self.st.percent = frac * 100.0;
                    self.st.speed = speed.clone();
                    let x: f64 = speed.trim_end_matches('x').parse().unwrap_or(0.0);
                    self.st.eta_secs = if x > 0.0 {
                        (duration - secs).max(0.0) / x
                    } else {
                        0.0
                    };
                    // stop early when the copy clearly won't end up smaller
                    let size = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0) as f64;
                    if size > limit || (frac >= 0.25 && size / frac > limit * 1.5) {
                        too_big = true;
                        let _ = child.kill();
                        break child.wait().map_err(|e| e.to_string())?;
                    }
                }
                if self.last_write.elapsed() >= Duration::from_secs(2) {
                    self.write_status();
                }
                std::thread::sleep(Duration::from_millis(500));
            };
            let _ = reader.join();
            let tail = err_reader.join().unwrap_or_default();
            if too_big {
                return Ok(false);
            }
            if !status.success() {
                let last = tail
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("ffmpeg failed");
                return Err(last.to_string());
            }
            Ok(true)
        }

        fn convert(&mut self, src: &Path, src_size: u64) -> Outcome {
            let name = src
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let stem = src
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or("video")
                .to_string();
            let dest = PathBuf::from(&self.cfg.dest);
            let Ok(stamp) = file_stamp(src) else {
                return Outcome::Failed("source unavailable".into());
            };
            if stamp.size != src_size {
                return Outcome::Failed("source changed during scan".into());
            }
            let original = match probe(&self.fp, src) {
                Ok(p) if p.has_video && p.duration.is_finite() && p.duration > 0.0 => p,
                Ok(_) => return Outcome::Failed("no video stream or unknown length".into()),
                Err(e) => return Outcome::Failed(e),
            };
            let ext = match self.cfg.format.as_str() {
                "webm" => "webm",
                "mkv" => "mkv",
                _ => "mp4",
            };
            let final_name = format!("{stem}_Meowverter.{ext}");
            // Never reopen an old partial, or infer provenance from similar metadata.
            let staging = match tempfile::Builder::new().prefix(STAGING).tempdir_in(&dest) {
                Ok(d) => d,
                Err(e) => return Outcome::Failed(e.to_string()),
            };
            let part = staging.path().join(format!("copy.{ext}"));
            let opts = ConvertOpts {
                input: src.to_string_lossy().to_string(),
                output: part.to_string_lossy().to_string(),
                mode: "video".into(),
                resolution: self.cfg.resolution.clone(),
                format: self.cfg.format.clone(),
                quality: self.cfg.quality.clone(),
                target_size_mb: None,
                trim_start: None,
                trim_end: None,
                fps: None,
                audio_format: String::new(),
                gif_quality: 0,
                total_duration: original.duration,
                silent: true,
                delete_original: false,
                discord: false,
            };
            // same fallback chain as the Convert button
            let cpu = cpu_encoder(&self.cfg.format);
            let chosen = pick_encoder(&self.app, &self.ff, &self.cfg.format);
            let attempts: Vec<(VideoEnc, bool)> = if chosen.vendor == Vendor::Nvenc {
                vec![(chosen, true), (chosen, false), (cpu, false)]
            } else if chosen.vendor != Vendor::Cpu {
                vec![(chosen, false), (cpu, false)]
            } else {
                vec![(cpu, false)]
            };
            let mut last_err = String::new();
            let mut done = false;
            'attempts: for (venc, gpu) in attempts {
                let passes = match build_passes(&opts, venc, gpu) {
                    Ok(p) => p,
                    Err(e) => return Outcome::Failed(e),
                };
                for mut args in passes {
                    keep_all_audio(&mut args, &opts.input);
                    match self.run_pass(&args, &part, src_size, original.duration) {
                        Ok(true) => {}
                        Ok(false) => {
                            let _ = std::fs::remove_file(&part);
                            return Outcome::NoGain;
                        }
                        Err(e) => {
                            log(&format!("{name}: {} failed: {e}", venc.name));
                            last_err = e;
                            let _ = std::fs::remove_file(&part);
                            continue 'attempts;
                        }
                    }
                }
                done = true;
                break;
            }
            if !done {
                return Outcome::Failed(last_err);
            }

            let out_size = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
            if out_size == 0 {
                return Outcome::Failed("empty output".into());
            }
            // Avoid a full decode of a file that cannot meet the size goal.
            if out_size as f64 > src_size as f64 * self.cfg.max_ratio {
                return Outcome::NoGain;
            }
            self.st.detail = "Checking the copy".into();
            self.write_status();
            if let Err(e) = verify(&self.ff, &self.fp, &part, &original) {
                let _ = std::fs::remove_file(&part);
                return Outcome::Failed(e);
            }
            // durable before it gets its real name
            if let Err(e) = std::fs::File::open(&part).and_then(|f| f.sync_all()) {
                let _ = std::fs::remove_file(&part);
                return Outcome::Failed(format!("couldn't flush the copy: {e}"));
            }
            let target = unique_path(&dest, &final_name);
            if let Err(e) = publish(&part, &target) {
                let _ = std::fs::remove_file(&part);
                return Outcome::Failed(format!("couldn't move the copy into place: {e}"));
            }
            if std::fs::File::open(&dest)
                .and_then(|f| f.sync_all())
                .is_err()
            {
                return Outcome::Failed("could not flush destination directory".into());
            }
            if file_stamp(src).ok().as_ref() != Some(&stamp) {
                return Outcome::Failed("recording changed while converting, original kept".into());
            }
            self.record(
                &name,
                Entry {
                    outcome: "converted".into(),
                    source_id: Some(stamp.clone()),
                    src_size,
                    out_size,
                    out: target.to_string_lossy().to_string(),
                    ..Default::default()
                },
            );
            if self.cfg.delete_originals
                && file_stamp(src).ok().as_ref() == Some(&stamp)
                && std::fs::metadata(&target).is_ok_and(|m| m.len() == out_size)
            {
                if let Err(e) = trash::delete(src) {
                    self.st.last_error = format!("{name}: original kept, couldn't recycle: {e}");
                    log(&self.st.last_error);
                }
            }
            Outcome::Converted
        }

        /// Applies a pause/shutdown request. Returns true when the worker
        /// should exit (shutting down).
        fn handle_requests(&mut self) -> bool {
            let path = self.dir.join("control.json");
            let mut c: Control = read_json(&path);
            match c.after_current.as_str() {
                "pause" => {
                    c.after_current.clear();
                    c.paused = true;
                    let _ = write_json(&path, &c, true);
                    log("paused on request");
                    false
                }
                "shutdown" => {
                    c.after_current.clear();
                    let _ = write_json(&path, &c, true);
                    self.st.current.clear();
                    self.status("shutting_down", "Shutting the PC down");
                    log("shutting down on request");
                    if std::env::var_os("MEOWVERTER_AUTO_DRY_RUN").is_some() {
                        log("(dry run: not powering off)");
                    } else {
                        let _ = Command::new("systemctl").arg("poweroff").status();
                    }
                    true
                }
                _ => false,
            }
        }

        fn run(&mut self) -> i32 {
            let mut checked: HashSet<String> = HashSet::new();
            // Skip previously encoded files, including those kept in the source folder.
            let mut preconverted: HashSet<String> = HashSet::new();

            loop {
                if self.handle_requests() {
                    return 0;
                }
                let src_dir = PathBuf::from(&self.cfg.source);
                let dest = PathBuf::from(&self.cfg.dest);
                if !src_dir.is_dir() || !dest.is_dir() {
                    self.status("waiting_drive", "Waiting for the recordings drive");
                    self.wait(30);
                    continue;
                }
                if std::fs::canonicalize(&src_dir).ok() == std::fs::canonicalize(&dest).ok() {
                    self.status("error", "Choose different source and destination folders");
                    return 1;
                }
                let control: Control = read_json(&self.dir.join("control.json"));
                if control.paused {
                    self.st.current.clear();
                    self.status("paused", "Paused");
                    self.wait(2);
                    continue;
                }

                let min = (self.cfg.min_size_mb * 1024.0 * 1024.0) as u64;
                let mut files: Vec<(PathBuf, u64)> = std::fs::read_dir(&src_dir)
                    .map(|rd| {
                        rd.flatten()
                            .filter_map(|e| {
                                let p = e.path();
                                p.file_name()?.to_str()?;
                                let ext = p.extension()?.to_str()?.to_lowercase();
                                let meta = e.metadata().ok()?;
                                (meta.is_file()
                                    && (self.cfg.delete_originals || meta.len() > min)
                                    && MEDIA.contains(&ext.as_str())
                                    && !e.file_name().to_string_lossy().starts_with('.'))
                                .then_some((p, meta.len()))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                files.sort();

                // copies already made by Meowverter belong in the destination.
                // The first look at a big folder reads every file's tags.
                let fresh = files
                    .iter()
                    .filter(|(p, _)| {
                        !checked.contains(p.file_name().and_then(|n| n.to_str()).unwrap_or(""))
                    })
                    .count();
                if fresh > 20 {
                    self.st.current.clear();
                    self.status("scanning", &format!("Checking {fresh} files"));
                }
                for (p, size) in &files {
                    let name = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_string();
                    if !self.cfg.delete_originals
                        && self.journal.get(&name).is_some_and(|e| {
                            e.source_id.is_some()
                                && e.source_id == file_stamp(p).ok()
                                && (e.outcome == "kept_original"
                                    || (e.outcome == "converted"
                                        && std::fs::metadata(&e.out)
                                            .is_ok_and(|m| m.len() == e.out_size)))
                        })
                    {
                        preconverted.insert(name);
                        continue;
                    }
                    if !checked.insert(name.clone()) {
                        continue;
                    }
                    if self.last_write.elapsed() > Duration::from_secs(5) {
                        self.write_status();
                    }
                    let by_name = name.to_lowercase().contains("_meowverter");
                    let tags = if by_name {
                        None
                    } else {
                        probe(&self.fp, p).ok()
                    };
                    let by_tag = tags.as_ref().is_some_and(|t| t.meowverter);
                    if by_name || by_tag || tags.as_ref().is_some_and(|t| t.preconverted) {
                        preconverted.insert(name.clone());
                        if !self.cfg.delete_originals {
                            continue;
                        }
                        match move_into(p, &dest) {
                            Ok(t) => {
                                log(&format!(
                                    "{name}: already converted, moved to {}",
                                    t.display()
                                ));
                                self.record(
                                    &name,
                                    Entry {
                                        outcome: "moved_converted".into(),
                                        src_size: *size,
                                        out: t.to_string_lossy().to_string(),
                                        ..Default::default()
                                    },
                                );
                            }
                            Err(e) => log(&format!("{name}: couldn't move it: {e}")),
                        }
                    }
                }

                let pending: Vec<(PathBuf, u64)> = files
                    .into_iter()
                    .filter(|(p, size)| {
                        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                        *size > min
                            && p.exists()
                            && !preconverted.contains(name)
                            && !self.journal.get(name).is_some_and(|e| {
                                let same =
                                    e.source_id.is_some() && e.source_id == file_stamp(p).ok();
                                same && match e.outcome.as_str() {
                                    "failed" => e.attempts >= MAX_ATTEMPTS,
                                    "converted" => std::fs::metadata(&e.out)
                                        .is_ok_and(|m| m.len() == e.out_size),
                                    "kept_original" => true,
                                    _ => false,
                                }
                            })
                    })
                    .collect();
                self.counts();
                self.st.remaining = pending.len();
                if pending.is_empty() {
                    self.st.current.clear();
                    self.st.percent = 0.0;
                    self.status(
                        "done",
                        if self.st.failed > 0 {
                            "Finished with errors"
                        } else {
                            "Finished"
                        },
                    );
                    log("nothing left to convert");
                    return 0;
                }
                if let Some(g) = self.game() {
                    self.st.current.clear();
                    self.status("waiting_game", &format!("Waiting while {g} runs"));
                    self.wait(10);
                    continue;
                }
                // a copy never grows past max_ratio of its original (it is
                // stopped first), so that plus a margin is what one file needs
                let free = free_bytes(&dest).unwrap_or(u64::MAX);
                let margin = 10u64 << 30;
                let Some((src, size)) = pending
                    .iter()
                    .find(|(_, s)| {
                        free >= ((*s as f64 * self.cfg.max_ratio) as u64).saturating_add(margin)
                    })
                    .cloned()
                else {
                    self.st.current.clear();
                    self.status("waiting_disk", "Waiting for free space on the drive");
                    self.wait(60);
                    continue;
                };

                let name = src
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
                self.st.current = name.clone();
                self.st.percent = 0.0;
                self.st.speed.clear();
                self.st.eta_secs = 0.0;
                self.status("converting", "");
                log(&format!("{name}: converting ({:.1} GB)", size as f64 / 1e9));
                let source_id = file_stamp(&src).ok();
                let result = self.convert(&src, size);
                let changed = source_id.is_none() || file_stamp(&src).ok() != source_id;
                if changed && !matches!(result, Outcome::Converted) {
                    self.status("error", "Source changed while encoding. Original kept.");
                    return 1;
                }
                match result {
                    Outcome::Converted => {}
                    Outcome::NoGain if !self.cfg.delete_originals => {
                        self.record(
                            &name,
                            Entry {
                                outcome: "kept_original".into(),
                                source_id,
                                src_size: size,
                                out_size: size,
                                out: src.to_string_lossy().to_string(),
                                ..Default::default()
                            },
                        );
                    }
                    Outcome::NoGain => match move_into(&src, &dest) {
                        Ok(t) => {
                            log(&format!(
                                "{name}: converting wouldn't make it smaller, moved as is"
                            ));
                            self.record(
                                &name,
                                Entry {
                                    outcome: "kept_original".into(),
                                    src_size: size,
                                    out_size: size,
                                    out: t.to_string_lossy().to_string(),
                                    ..Default::default()
                                },
                            );
                        }
                        Err(e) => {
                            let attempts =
                                self.journal.get(&name).map(|e| e.attempts).unwrap_or(0) + 1;
                            self.record(
                                &name,
                                Entry {
                                    outcome: "failed".into(),
                                    source_id,
                                    attempts,
                                    src_size: size,
                                    error: format!("couldn't move it: {e}"),
                                    ..Default::default()
                                },
                            );
                        }
                    },
                    Outcome::Failed(e) => {
                        let attempts = self.journal.get(&name).map(|x| x.attempts).unwrap_or(0) + 1;
                        log(&format!(
                            "{name}: FAILED (attempt {attempts}), original kept: {e}"
                        ));
                        self.st.last_error = format!("{name}: {e}");
                        self.record(
                            &name,
                            Entry {
                                outcome: "failed".into(),
                                source_id,
                                attempts,
                                src_size: size,
                                error: e,
                                ..Default::default()
                            },
                        );
                    }
                }
                self.st.current.clear();
                self.st.percent = 0.0;
            }
        }
    }

    /// The Convert button keeps ffmpeg's default stream pick (one audio track);
    /// recordings can carry more (game + mic), and all of them are kept here.
    fn keep_all_audio(args: &mut Vec<String>, input: &str) {
        if let Some(i) = args.iter().position(|a| a == input) {
            for (k, a) in ["-map", "0:V:0", "-map", "0:a?"].iter().enumerate() {
                args.insert(i + 1 + k, a.to_string());
            }
        }
    }

    pub fn run() -> i32 {
        let dir = state_dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            log(&format!("can't create {}: {e}", dir.display()));
            return 1;
        }
        let cfg_path = dir.join("config.json");
        let cfg: Config = match std::fs::read(&cfg_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
        {
            Some(c) => c,
            None => {
                log(&format!("no valid {} - nothing to do", cfg_path.display()));
                return 0;
            }
        };
        if !Path::new(&cfg.source).is_absolute()
            || !Path::new(&cfg.dest).is_absolute()
            || !(0.0 < cfg.max_ratio && cfg.max_ratio <= 1.0)
            || cfg.min_size_mb < 0.0
            || !matches!(
                cfg.format.as_str(),
                "mp4_h265" | "mp4_h264" | "mp4_av1" | "webm" | "mkv"
            )
            || !valid_resolution(&cfg.resolution)
        {
            log("invalid auto converter configuration");
            return 1;
        }
        // The kernel releases this lock even when a worker crashes.
        let Ok(lock) = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("worker.lock"))
        else {
            log("could not open worker lock");
            return 1;
        };
        if lock.try_lock().is_err() {
            log("worker already running or lock unavailable");
            return 1;
        }

        let app = AppState::default();
        let (ff, fp) = match (stored_ffmpeg(&app), stored_ffprobe(&app)) {
            (Ok(a), Ok(b)) => (a, b),
            _ => {
                log("ffmpeg/ffprobe not found");
                return 1;
            }
        };
        let journal: HashMap<String, Entry> = read_json(&dir.join("journal.json"));
        let mut w = Worker {
            dir,
            cfg,
            app,
            ff,
            fp,
            journal,
            st: Status::default(),
            last_write: Instant::now(),
        };
        log(&format!(
            "auto converter started: {} -> {}",
            w.cfg.source, w.cfg.dest
        ));
        w.run()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_round_trips_and_defaults() {
        let c: Control = serde_json::from_str("{}").unwrap();
        assert_eq!(c, Control::default());
        let c: Control = serde_json::from_str(r#"{"after_current":"shutdown"}"#).unwrap();
        assert_eq!(c.after_current, "shutdown");
        assert!(!c.paused);
    }

    #[test]
    fn config_fills_in_safe_defaults() {
        let c: Config = serde_json::from_str(r#"{"source":"/a","dest":"/b"}"#).unwrap();
        assert!(!c.delete_originals);
        assert_eq!(c.min_size_mb, 300.0);
        assert_eq!(
            (c.format.as_str(), c.quality.as_str(), c.resolution.as_str()),
            ("mp4_h265", "balanced", "source")
        );
        assert!(c.max_ratio < 1.0);
        assert!(c.game_patterns.iter().any(|p| p.contains("SteamLaunch")));
    }
}
