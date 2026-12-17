![Meowverter, a black cat playing with a rainbow film strip](docs/banner.png)

I love FFmpeg. I just don’t want to look up the same command every time I need to make a video smaller.

Most of the time I just want to cut ten seconds out of a recording and send it to someone on Discord. So I made Meowverter. Drop a video in, pick the bit you want, tell it how small it needs to be and hit **Convert**.

And yes, the rainbow buttons were absolutely necessary. 🏳️‍🌈

## Download

**[Windows setup](../../releases/download/v0.2.0/Meowverter_0.2.0_x64-setup.exe)** · **[Linux AppImage](../../releases/download/v0.2.0/Meowverter_0.2.0_amd64.AppImage)** · **[Debian / Ubuntu](../../releases/download/v0.2.0/Meowverter_0.2.0_amd64.deb)** · [Release notes and checksums](../../releases/latest)

These builds are for 64-bit Intel and AMD PCs. On Windows, run the setup EXE. You don’t need an older version. If prompted on first launch, click **Download FFmpeg** in Meowverter while connected to the internet. Windows may show an unknown publisher warning because the installer is unsigned.

On Linux, install FFmpeg with FFprobe. For downloads, install a recent yt-dlp and Deno too. If you picked the AppImage, make it executable in your file manager before opening it.

## That one bit I wanted to send

Pick **Discord**, set the size limit and drag the two handles. You can click either handle and tap <kbd>←</kbd> or <kbd>→</kbd> to move one frame at a time. Here I’m keeping the bit from 4 to 14 seconds.

![Meowverter trimming a 25-second video to a 10-second Discord clip with a 10 MB limit](docs/discord.png)

Discord mode makes an H.264 MP4 and checks the finished file against the limit. If it’s too big, Meowverter tries again. If the clip still won’t fit, it’ll tell you. Your original stays where it is by default.

## Sometimes I just want a GIF

Or I’ve got a whole folder of recordings and I really don’t want to do them one at a time.

| Make a GIF | Convert a queue |
| --- | --- |
| [![GIF editor showing a three-second selection, 480p resolution and 15 fps](docs/gif.png)](docs/gif.png) | [![Four files in the queue, with progress and time remaining on the first one](docs/queue.png)](docs/queue.png) |
| Change the frame rate, resolution or colours and watch the size estimate change. | Drop several files at once, pick the settings once and let the queue run. |

## A few other things it does

- **Video** — MP4 with HEVC or AV1, and WebM with VP9. It checks which hardware encoders work and can fall back to the CPU.
- **Audio** — save just the sound as MP3, M4A or WAV.
- **Downloads** — paste a supported link into the same window. Music links look for a matching recording on YouTube, so double-check the result.
- **Quality check** — compare the converted video with the original if your FFmpeg build includes VMAF.

Converted files get `_Meowverter` in the name so they’re easy to spot. If a name is taken, the next copy gets a number.

<details>
<summary><strong>Build it yourself</strong></summary>

Install Rust, the [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform and a recent FFmpeg with FFprobe. Linux uses system media tools. Install yt-dlp and Deno for downloads. The Windows build can fetch verified tool archives on demand.

On Linux, run these commands from the project root.

```sh
bash scripts/build-linux.sh
./src-tauri/target/release/meowverter
```

On Windows, run `build-release.bat` and then `run.bat`. The app uses Rust and a static web interface. No frontend package installation is required.

## Tests

From `src-tauri`, run `cargo test --locked` with FFmpeg and FFprobe on PATH. The optional download test needs Python, yt-dlp and a loopback socket. It serves a generated test clip locally.

```sh
cargo test --locked -- --ignored tests::loopback_download
python ../scripts/test_auto.py target/release/meowverter
```

The second command checks the Linux worker in a disposable directory. No live recordings are needed.

</details>

[How it works, privacy notes and the Linux auto converter](docs/HOW-MEOWVERTER-WORKS.md)
