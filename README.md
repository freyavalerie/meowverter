# Meowverter

Meowverter is a desktop converter and downloader for Linux and Windows. Drop a file or a queue onto the window, or paste a video or music link.

- Convert to MP4 with HEVC or AV1, or to WebM with VP9.
- Trim a clip, make a GIF, extract audio to MP3, M4A or WAV, or compare video quality with VMAF.
- Make an H.264 Discord clip within the selected size budget. A regular target-size conversion is an estimate.
- Download with yt-dlp. Music links search for a public match, which may be a different recording.

## Build and run

Install Rust, the [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform and a recent FFmpeg with FFprobe. Linux uses system media tools. Install yt-dlp and Deno for downloads. The Windows build can fetch verified tool archives on demand.

On Linux, run these commands from the project root.

```sh
bash scripts/build-linux.sh
./src-tauri/target/release/meowverter
```

On Windows, run `build-release.bat` and then `run.bat`. The app uses Rust and a static web interface. No frontend package installation is required.

## Privacy and file safety

The default is to keep originals. The window asks before enabling recycling for the session. A trimmed clip, audio extraction or GIF can contain only part of the original, so leave this off for irreplaceable files. Meowverter removes imported media tags and chapters during conversion. It does not anonymize the picture, sound, file name or files fetched directly by the downloader.

Pasted links trigger network requests to the selected service, media hosts and possibly search providers. Do not paste private access links. Update system tools using the package manager. Plain builds have no app release feed. Signed release configuration is described in the [technical notes](docs/HOW-MEOWVERTER-WORKS.md).

## Tests

From `src-tauri`, run `cargo test --locked` with FFmpeg and FFprobe on PATH. The optional download test needs Python, yt-dlp and a loopback socket. It serves a generated test clip locally.

```sh
cargo test --locked -- --ignored tests::loopback_download
python ../scripts/test_auto.py target/release/meowverter
```

The second command checks the Linux worker in a disposable directory. No live recordings are needed.
