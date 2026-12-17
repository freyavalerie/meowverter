//! Download Windows tools only from their upstream releases, and require the
//! SHA-256 digest published for the exact release asset before extraction.
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;
use tempfile::NamedTempFile;

pub const FFMPEG: (&str, &str) = (
    "BtbN/FFmpeg-Builds/releases/tags/latest",
    "ffmpeg-master-latest-win64-gpl.zip",
);
pub const YTDLP: (&str, &str) = ("yt-dlp/yt-dlp/releases/latest", "yt-dlp.exe");
pub const DENO: (&str, &str) = (
    "denoland/deno/releases/latest",
    "deno-x86_64-pc-windows-msvc.zip",
);

fn asset((release, name): (&str, &str)) -> Result<serde_json::Value, String> {
    let response = reqwest::blocking::Client::builder()
        .user_agent("Meowverter")
        .https_only(true)
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?
        .get(format!("https://api.github.com/repos/{release}"))
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?;
    let data: serde_json::Value =
        serde_json::from_reader(response.take(8 << 20)).map_err(|e| e.to_string())?;
    data["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|a| a["name"] == name))
        .cloned()
        .ok_or_else(|| format!("Release asset {name} not found"))
}

pub fn marker() -> Result<String, String> {
    asset(FFMPEG)?["updated_at"]
        .as_str()
        .map(String::from)
        .ok_or("Missing release timestamp".into())
}

fn verified_copy(
    mut stream: impl Read,
    mut file: impl Write,
    size: u64,
    digest: &str,
    progress: impl Fn(f64),
) -> Result<(), String> {
    let mut hash = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut done = 0u64;
    let mut last = std::time::Instant::now();
    if size == 0 || size > 512 << 20 || !digest.starts_with("sha256:") {
        return Err("Invalid release metadata".into());
    }
    loop {
        let n = stream.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        done += n as u64;
        if done > size {
            return Err("Unexpected download size".into());
        }
        hash.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        if last.elapsed() >= Duration::from_millis(120) {
            progress(done as f64 / size as f64 * 100.0);
            last = std::time::Instant::now();
        }
    }
    if done != size || format!("sha256:{:x}", hash.finalize()) != digest {
        return Err("Download failed integrity check".into());
    }
    Ok(())
}

pub fn install(dir: &Path, tool: (&str, &str), progress: impl Fn(f64)) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let meta = asset(tool)?;
    let link = meta["browser_download_url"]
        .as_str()
        .ok_or("Missing download URL")?;
    if !link.starts_with("https://github.com/") {
        return Err("Unexpected release URL".into());
    }
    let resp = reqwest::blocking::Client::builder()
        .user_agent("Meowverter")
        .https_only(true)
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| e.to_string())?
        .get(link)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.without_url().to_string())?;
    let mut file = NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    verified_copy(
        resp,
        &mut file,
        meta["size"].as_u64().unwrap_or(0),
        meta["digest"].as_str().unwrap_or(""),
        progress,
    )?;
    if tool == YTDLP {
        file.persist(dir.join("yt-dlp.exe"))
            .map_err(|e| e.to_string())?;
    } else {
        let mut archive = zip::ZipArchive::new(file.reopen().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        let expected: &[&str] = if tool == FFMPEG {
            &["ffprobe.exe", "ffmpeg.exe"]
        } else {
            &["deno.exe"]
        };
        let mut ready = Vec::new();
        for name in expected {
            let mut found = false;
            for i in 0..archive.len() {
                let entry = archive.by_index(i).map_err(|e| e.to_string())?;
                let path = entry.name().map_err(|e| e.to_string())?.replace('\\', "/");
                if path != *name && !path.ends_with(&format!("/{name}")) {
                    continue;
                }
                let size = entry.size();
                if size == 0 || size > 512 << 20 {
                    return Err("Invalid tool size".into());
                }
                let mut out = NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
                let n = std::io::copy(&mut entry.take(size + 1), &mut out)
                    .map_err(|e| e.to_string())?;
                if n != size {
                    return Err("Unexpected tool size".into());
                }
                ready.push((out, dir.join(name)));
                found = true;
                break;
            }
            if !found {
                return Err(format!("Missing {name} in release"));
            }
        }
        for (out, path) in ready {
            out.persist(path).map_err(|e| e.to_string())?;
        }
    }
    Ok(meta["updated_at"].as_str().unwrap_or_default().into())
}

#[test]
fn rejects_truncated_or_changed_downloads() {
    let digest = "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    for input in ["abc", "ab", "xyz", "abcd"] {
        assert_eq!(
            verified_copy(input.as_bytes(), std::io::sink(), 3, digest, |_| {}).is_ok(),
            input == "abc"
        );
    }
}
