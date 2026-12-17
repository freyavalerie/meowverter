# How Meowverter works

## Desktop app

Tauri embeds the static files in `ui/`. The frontend calls Rust commands in `src-tauri/src/main.rs`. FFprobe reads selected stream and format fields, while FFmpeg generates previews, estimates GIF size, measures VMAF when available and handles conversion. Encoder probes are cached. HEVC and AV1 can fall back to software if hardware fails.

Each job uses a unique staging directory on the destination filesystem. A conversion flushes its output before publishing without replacement. Failed or cancelled jobs discard their own staging files. After a crash, hidden staging folders may remain. Check that the worker and desktop app are stopped before manually reviewing these. Downloads restart from scratch after failure.

The main window uses a content security policy, and the backend validates media options, input paths and download links. Local FFmpeg inputs use the file protocol. The downloader ignores local yt-dlp configuration and plugins. The music resolver limits redirects to the original service. This does not isolate the network activity of third-party tools.

## Linux worker

Run `meowverter --auto-convert` for one headless batch. A user service may manage the process separately. By default, state lives under the platform local data directory in `Meowverter/autoconvert/`. Set `MEOWVERTER_AUTO_DIR` to use another directory. Store the following settings in `config.json`, with two distinct, absolute folder paths.

```json
{
  "source": "/media/input",
  "dest": "/media/output",
  "min_size_mb": 300,
  "format": "mp4_h265",
  "quality": "balanced",
  "resolution": "source",
  "max_ratio": 0.9,
  "delete_originals": false,
  "pause_while_gaming": true
}
```

The worker skips files under the threshold when keeping originals. It maps all audio tracks, checks the size ratio, checks audio count and duration, and decodes the copy before publishing. The journal tracks file identity, size and modification time to avoid repeating finished work. An older journal without these fields may cause an extra conversion on the first run. If settings change, use a separate state directory to reprocess previously completed jobs.

If explicitly enabled, `delete_originals` moves verified sources to Trash and moves already converted or insufficiently smaller files to the destination unchanged. Moving unchanged files requires the same filesystem. Trash can still occupy disk space. Keep independent backups. File identity checks reduce the chance of recycling a recording that changed during conversion. Only process completed recordings.

The local status and journal can contain file paths and errors. Keep them private. The window reads status and writes control requests for pause, resume or shutdown. Setting `MEOWVERTER_AUTO_DRY_RUN=1` suppresses system poweroff only. It does not simulate file operations.

## Distribution

Release builds use the production protocol by default. Keep the Cargo lockfile. On Linux, use the build script to remap the compiler's local paths. Inspect final binaries before distribution on other systems.

The Windows helper in `scripts/release.ps1` publishes a GitHub release. Only run it when publication is intended. Pass the repository through `-Repo` or `MEOWVERTER_REPO`. This adds the release endpoint to that build. The endpoint will identify the chosen account. Keep the signing private key outside this project, and supply any signing password through the environment. The configured public verification key is intentionally retained for signature verification.

Windows tool downloads use the upstream [GitHub release asset digest](https://docs.github.com/en/rest/releases/assets) and size. This detects mismatches with the published artifact. It still relies on the upstream release account and GitHub. See [Tauri CSP guidance](https://v2.tauri.app/security/csp/) for the webview policy.
