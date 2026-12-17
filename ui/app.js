// ============================================================
//  Meowverter UI logic
//  Works against the Tauri backend, or a mock layer in a plain
//  browser so the design can be previewed without compiling.
// ============================================================

const TAURI = window.__TAURI__;
const IS_TAURI = !!TAURI;

// ---- mock layer (browser preview) --------------------------
const mockBus = {};
let mockFfUpdated = false;
function mockListen(event, cb) {
  (mockBus[event] = mockBus[event] || []).push(cb);
  return Promise.resolve(() => {});
}
function mockEmit(event, payload) {
  (mockBus[event] || []).forEach((cb) => cb({ payload }));
}
function mockThumb(t) {
  const label = `${Math.floor(t / 60)}:${String(Math.floor(t % 60)).padStart(2, "0")}`;
  const svg = `<svg xmlns='http://www.w3.org/2000/svg' width='480' height='270'><defs><linearGradient id='g' x1='0' y1='0' x2='1' y2='1'><stop offset='0' stop-color='#7c5cff'/><stop offset='1' stop-color='#00e5ff'/></linearGradient></defs><rect width='480' height='270' fill='#0a0a0c'/><rect width='480' height='270' fill='url(#g)' opacity='0.3'/><text x='240' y='150' fill='white' font-family='sans-serif' font-size='34' text-anchor='middle'>${label}</text></svg>`;
  return "data:image/svg+xml;base64," + btoa(svg);
}
async function mockInvoke(cmd, args) {
  await new Promise((r) => setTimeout(r, 120));
  switch (cmd) {
    case "check_ffmpeg":
      return { present: true, on_path: false, ffmpeg: "(mock)" };
    case "check_ffmpeg_update":
      return { available: !mockFfUpdated, current: "20260101", latest: "20260619" };
    case "download_ffmpeg": {
      let p = 0;
      const t = setInterval(() => {
        p += 20;
        if (p >= 100) {
          clearInterval(t);
          mockEmit("setup", { stage: "extract", percent: 100, message: "Unpacking…" });
          setTimeout(() => { mockFfUpdated = true; mockEmit("setup", { stage: "done", percent: 100, message: "ready" }); }, 400);
        } else {
          mockEmit("setup", { stage: "download", percent: p, message: "Downloading…" });
        }
      }, 200);
      return null;
    }
    case "probe":
      return {
        duration: 213.4, width: 1920, height: 1080, vcodec: "h264",
        acodec: "aac", fps: 30, has_audio: true, has_video: true,
        size_bytes: 168_000_000,
      };
    case "pick_inputs":
      return ["D:\\Media\\Videos\\my cool clip.mp4"];
    case "pick_folder":
      return "D:\\Converted";
    case "notify_done":
      return null;
    case "pick_output":
      return "D:\\Media\\Videos\\" + args.defaultName;
    case "thumbnail":
      return mockThumb(args.time || 0);
    case "estimate_gif": {
      await new Promise((r) => setTimeout(r, 250));
      const o = args.opts || {};
      const h = o.resolution === "source" ? 360 : Math.min(+o.resolution || 360, 480);
      const w = (h * 16) / 9;
      const qf = { 1: 0.4, 2: 0.6, 3: 0.8, 4: 1.0, 5: 1.35 }[o.gifQuality || 3] || 0.8;
      return Math.round(w * h * (o.fps || 15) * (o.duration || 1) * 0.18 * qf);
    }
    case "resolve_music":
      await new Promise((r) => setTimeout(r, 500));
      return { youtubeUrl: "https://youtube.com/watch?v=dQw4w9WgXcQ", title: "Rick Astley - Never Gonna Give You Up", thumbnail: mockThumb(0), duration: 213 };
    case "youtube_info":
      await new Promise((r) => setTimeout(r, 500));
      return {
        title: "Cool Demo Video - 4K HDR Test Footage", duration: 213.4, thumbnail: mockThumb(0), width: 1920, height: 1080,
        sizes: { best: 168_000_000, "1080": 43_000_000, "720": 19_000_000, "480": 9_500_000, "360": 5_200_000 },
      };
    case "vmaf":
      await new Promise((r) => setTimeout(r, 700));
      return 92.4;
    case "check_app_update":
      return { available: true, version: "0.2.0", notes: "• Instant file drops\n• Keeps the _Meowverter name", current: "0.1.0" };
    case "install_app_update":
      for (let p = 0; p <= 100; p += 25) { mockEmit("app-update", { stage: "progress", percent: p }); await new Promise((r) => setTimeout(r, 120)); }
      return;
    case "youtube_size": {
      await new Promise((r) => setTimeout(r, 300));
      const q = (args.opts || {}).quality;
      const map = { best: 168_000_000, "2160": 168_000_000, "1440": 92_000_000, "1080": 43_000_000, "720": 19_000_000, "480": 9_500_000, "360": 5_200_000 };
      return map[q] || 43_000_000;
    }
    case "download_youtube": {
      let p = 0;
      const t = setInterval(() => {
        p += Math.random() * 12;
        if (p >= 100) {
          clearInterval(t);
          mockEmit("yt", { stage: "progress", percent: 100, status: "Finishing up…" });
          setTimeout(() => mockEmit("yt", { stage: "done", path: "D:\\Media\\Downloads\\Cool Video [abc123].mp4" }), 450);
        } else {
          mockEmit("yt", { stage: "progress", percent: p, status: "Downloading… 3.2MiB/s" });
        }
      }, 250);
      return null;
    }
    case "start_convert": {
      let p = 0;
      const t = setInterval(() => {
        p += Math.random() * 9;
        if (p >= 100) {
          clearInterval(t);
          mockEmit("convert", { stage: "progress", percent: 100, pass: 1, passes: 1, speed: "3.2x", fps: "240" });
          setTimeout(() => mockEmit("convert", { stage: "done", output: args.opts.output, outputSize: 23_000_000 }), 350);
        } else {
          mockEmit("convert", { stage: "progress", percent: p, pass: 1, passes: 1, speed: "3.2x", fps: "" + Math.round(120 + Math.random() * 200) });
        }
      }, 280);
      return null;
    }
    default:
      return null;
  }
}

const invoke = IS_TAURI ? TAURI.core.invoke : mockInvoke;
const listen = IS_TAURI ? TAURI.event.listen : mockListen;
const winMod = IS_TAURI ? TAURI.window : null;
const appWin = winMod ? winMod.getCurrentWindow() : null;

// ---- keep the window at least as tall as the content ----------
// Coalesces the many fitWindow() calls a single load triggers into ONE
// resize on the next frame, and skips the resize entirely when the height
// hasn't changed - WebView2 briefly blanks the page on every real resize, so
// fewer/smaller resizes = no "blank flash" when files show up.
const MINW = 760;
let fitTimer, fitRaf = 0, fitWantResize = false, lastFitH = 0;
let fitBusy = false, fitPending = false;
function fitWindow(resize) {
  if (!appWin || !winMod) return;
  if (resize) fitWantResize = true;
  if (fitBusy) { fitPending = true; return; }
  if (fitRaf) return;
  fitRaf = requestAnimationFrame(async () => {
    fitRaf = 0;
    const doResize = fitWantResize; fitWantResize = false;
    const main = document.querySelector("main");
    if (!main) return;
    const padB = parseFloat(getComputedStyle($("app")).paddingBottom) || 26;
    const needed = Math.ceil(main.offsetTop + main.scrollHeight + padB);
    if (needed === lastFitH) return; // height unchanged → no resize, no flash
    fitBusy = true;
    try {
      await appWin.setMinSize(new winMod.LogicalSize(MINW, needed));
      const needsGrow = doResize && window.innerHeight + 2 < needed;
      if (needsGrow) {
        const curW = Math.max(MINW, Math.round(window.innerWidth));
        await appWin.setSize(new winMod.LogicalSize(curW, needed));
      }
      lastFitH = needed;
    } catch (e) {
      console.warn("fitWindow failed", e);
    } finally {
      fitBusy = false;
      if (fitPending) {
        fitPending = false;
        fitWindow(false);
      }
    }
  });
}
// user-driven resizes: just keep the min in sync with current wrapping
window.addEventListener("resize", () => {
  clearTimeout(fitTimer);
  fitTimer = setTimeout(() => fitWindow(false), 180);
});

// ---- helpers -----------------------------------------------
const $ = (id) => document.getElementById(id);

function fmtTime(s) {
  s = Math.max(0, Math.round(s));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  if (h) return `${h}:${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}`;
  return `${m}:${String(sec).padStart(2, "0")}`;
}
function fmtTimeFine(s) {
  s = Math.max(0, s);
  const m = Math.floor(s / 60);
  const sec = (s % 60).toFixed(2);
  return `${m}:${sec.padStart(5, "0")}`;
}
function fmtBytes(b) {
  if (!b) return "-";
  const u = ["B", "KB", "MB", "GB"];
  let i = 0;
  while (b >= 1024 && i < u.length - 1) { b /= 1024; i++; }
  return `${b.toFixed(b < 10 && i > 0 ? 1 : 0)} ${u[i]}`;
}
function splitPath(p) {
  const sep = !p.startsWith("/") && p.includes("\\") ? "\\" : "/";
  const i = p.lastIndexOf(sep);
  const dir = i >= 0 ? p.slice(0, i) : "";
  const name = i >= 0 ? p.slice(i + 1) : p;
  const dot = name.lastIndexOf(".");
  const base = dot > 0 ? name.slice(0, dot) : name;
  return { dir, name, base, sep };
}

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}
// write text only when it changed: an unchanged status that is re-set every
// poll would still be laid out and painted again each time
function setText(el, text) {
  if (el.textContent !== text) el.textContent = text;
}

// ---- in-app messages ---------------------------------------
// Errors and questions show in the app's own card instead of the system's
// alert/confirm boxes, which look foreign, block the whole webview while
// they are up, and can't carry a details line.
let dialogResolve = null, dialogReturnFocus = null, dialogCancelValue = null;
function showDialog({ title, message, detail = "", kind = "error", buttons }) {
  if (dialogResolve) closeDialog(dialogCancelValue); // one at a time: the newer one wins
  buttons = buttons || [{ label: "OK", value: true, primary: true }];
  $("dialogOverlay").dataset.kind = kind;
  $("dialogMark").textContent = kind === "ask" ? "?" : "!";
  $("dialogTitle").textContent = title;
  $("dialogMessage").textContent = message;
  $("dialogDetail").textContent = detail;
  $("dialogDetail").classList.toggle("hidden", !detail);
  const actions = $("dialogActions");
  actions.textContent = "";
  let first = null;
  dialogCancelValue = null;
  for (const b of buttons) {
    const el = document.createElement("button");
    el.className = b.primary ? "btn-primary" : b.danger ? "ghost danger" : "ghost";
    el.textContent = b.label;
    el.addEventListener("click", () => closeDialog(b.value));
    actions.appendChild(el);
    if (b.primary || !first) first = el;
    if (b.cancel) dialogCancelValue = b.value;
  }
  if (buttons.length === 1) dialogCancelValue = buttons[0].value;
  dialogReturnFocus = document.activeElement;
  $("dialogOverlay").classList.remove("hidden");
  if (first) first.focus();
  return new Promise((resolve) => { dialogResolve = resolve; });
}
function closeDialog(value) {
  $("dialogOverlay").classList.add("hidden");
  const resolve = dialogResolve;
  dialogResolve = null;
  if (dialogReturnFocus && dialogReturnFocus.isConnected) dialogReturnFocus.focus();
  dialogReturnFocus = null;
  if (resolve) resolve(value);
}
function showError(title, message, detail) {
  return showDialog({ title, message: String(message || ""), detail });
}
function askUser(title, message, yesLabel) {
  return showDialog({
    title, message, kind: "ask",
    buttons: [
      { label: yesLabel, value: true, primary: true },
      { label: "Not now", value: false, cancel: true },
    ],
  });
}

// ---- state -------------------------------------------------
const state = {
  appMode: "convert",  // "convert" | "youtube"
  input: null,
  info: null,
  ytInfo: null,
  batch: false,
  queue: [],
  ytInfoFailed: false,
  dlUrl: null, // the URL we actually download (= the pasted link, or a Spotify→YouTube match)
  deleteOriginal: false,
  batchOutDir: localStorage.getItem("meowverter_batchoutdir") || "", // "" = same folder as each file
  mode: "video",
  resolution: "source",
  format: "mp4_h265",
  quality: "balanced",
  sizeMode: "quality",
  targetMb: 25,
  discordMb: Math.min(500, Math.max(1, +localStorage.getItem("meowverter_discordmb") || 10)),
  audioFormat: "mp3",
  fps: 15,
  gifQuality: 3,
  trimStart: 0,   // seconds
  trimEnd: 0,     // seconds
  trimEnabled: false,
  output: null,
  userOutput: false,
};
let sourceGeneration = 0;

// ---- ffmpeg availability + auto-update ---------------------
let ffUpdating = false;
async function checkFfmpeg() {
  try {
    const st = await invoke("check_ffmpeg");
    const badge = $("ffBadge");
    if (st.present) {
      badge.classList.add("ok");
      badge.classList.remove("warn", "update", "updating");
      $("ffText").textContent = "ffmpeg ready";
      badge.title = "";
      checkFfmpegUpdate();
    } else {
      badge.classList.add("warn");
      badge.classList.remove("ok", "update", "updating");
      $("ffText").textContent = "ffmpeg needed";
      showSetup();
    }
  } catch (e) {
    $("ffText").textContent = "ffmpeg ?";
  }
}
async function checkFfmpegUpdate() {
  if (ffUpdating) return;
  try {
    const u = await invoke("check_ffmpeg_update");
    if (u.available && !ffUpdating) {
      const badge = $("ffBadge");
      badge.classList.remove("ok");
      badge.classList.add("update");
      $("ffText").textContent = "Update ffmpeg";
      badge.title = `Newer FFmpeg build available (${(u.latest || "").slice(0, 10)}) - click to update`;
    }
  } catch (e) {
    /* offline or rate-limited - just leave it as "ready" */
  }
}
$("ffBadge").addEventListener("click", () => {
  const badge = $("ffBadge");
  if (!badge.classList.contains("update")) return;
  ffUpdating = true;
  badge.classList.remove("update");
  badge.classList.add("updating");
  badge.title = "";
  $("ffText").textContent = "Updating… 0%";
  invoke("download_ffmpeg");
});

// ---- app self-update ---------------------------------------
let appUpdating = false;
async function checkAppUpdate() {
  if (appUpdating) return;
  try {
    const u = await invoke("check_app_update");
    if (u && u.available) {
      const pill = $("appUpdatePill");
      $("appUpdateText").textContent = `Update to ${u.version}`;
      pill.title = u.notes ? `What's new in ${u.version}:\n${u.notes}` : `Version ${u.version} is available`;
      pill.classList.remove("hidden");
    }
  } catch (e) {
    /* no release yet, offline, or rate-limited - just no pill */
  }
}
$("appUpdatePill").addEventListener("click", async () => {
  const pill = $("appUpdatePill");
  if (appUpdating) return;
  if (!(await askUser("Update Meowverter now?", "It'll download, install, and reopen by itself.", "Update"))) return;
  if (appUpdating) return;
  appUpdating = true;
  pill.classList.add("busy");
  $("appUpdateText").textContent = "Updating… 0%";
  try {
    await invoke("install_app_update"); // on success the app relaunches (never returns)
  } catch (e) {
    appUpdating = false;
    pill.classList.remove("busy");
    $("appUpdateText").textContent = "Update";
    showError("Couldn't install the update", "You can also grab the latest installer from the releases page.", String(e));
  }
});
listen("app-update", ({ payload }) => {
  if (payload && payload.stage === "progress") {
    $("appUpdateText").textContent = `Updating… ${Math.round(payload.percent || 0)}%`;
  }
});

function showSetup() {
  $("setupOverlay").classList.remove("hidden");
}
$("dlBtn").addEventListener("click", async () => {
  $("dlBtn").disabled = true;
  $("dlBtn").textContent = "Downloading…";
  $("setupBarWrap").classList.remove("hidden");
  $("setupSub").textContent = "Downloading FFmpeg…";
  await invoke("download_ffmpeg");
});
listen("setup", ({ payload }) => {
  // updating in place via the badge (not the first-install overlay)
  if (ffUpdating) {
    if (payload.stage === "error") {
      $("ffText").textContent = "Update failed";
      ffUpdating = false;
      setTimeout(checkFfmpeg, 1800);
    } else if (payload.stage === "done") {
      ffUpdating = false;
      $("ffBadge").classList.remove("updating");
      $("ffText").textContent = "Updated ✨";
      setTimeout(checkFfmpeg, 1200);
    } else if (payload.stage === "extract") {
      $("ffText").textContent = "Unpacking…";
    } else if (typeof payload.percent === "number") {
      $("ffText").textContent = "Updating… " + Math.round(payload.percent) + "%";
    }
    return;
  }
  if (payload.stage === "error") {
    $("setupSub").textContent = "Hmm, that failed: " + payload.message;
    $("dlBtn").disabled = false;
    $("dlBtn").textContent = "Download FFmpeg";
    return;
  }
  if (payload.stage === "done") {
    $("setupFill").style.width = "100%";
    $("setupSub").textContent = "FFmpeg ready ✨";
    setTimeout(() => {
      $("setupOverlay").classList.add("hidden");
      checkFfmpeg();
    }, 700);
    return;
  }
  if (typeof payload.percent === "number") {
    $("setupFill").style.width = payload.percent + "%";
  }
  if (payload.message) $("setupSub").textContent = payload.message;
});

// ---- loading a file ----------------------------------------
async function pickFile() {
  if (batchRunning) return;
  const paths = await invoke("pick_inputs");
  if (!paths || !paths.length) return;
  if (paths.length === 1) loadFile(paths[0]);
  else loadQueue(paths);
}
async function loadFile(path) {
  const generation = ++sourceGeneration;
  state.input = path;
  state.userOutput = false;
  state.batch = false;
  state.queue = [];
  state.info = null;
  document.body.dataset.batch = "off";

  // paint the card shell right away so the drop feels instant - ffprobe on a
  // big file (or a sleeping drive) can take a moment, and we don't make the
  // user stare at a blank page while it runs
  setAppModeVisuals("convert");
  const { name } = splitPath(path);
  $("fileName").textContent = name;
  $("fileName").title = path;
  $("metaChips").innerHTML = `<span class="chip chip-loading">reading…</span>`;
  updateControlsVisibility();
  updateConvertLabel(); // Convert waits for the file's details
  fitWindow(true);

  let info;
  try {
    info = await invoke("probe", { path });
  } catch (e) {
    if (generation !== sourceGeneration || state.input !== path) return;
    state.input = null;
    setAppModeVisuals("landing"); // back to the start instead of an empty page
    updateControlsVisibility();
    fitWindow(true);
    showError("Couldn't read that file", "It may be damaged, still being written, or not a video or audio file.", String(e));
    return;
  }
  if (generation !== sourceGeneration || state.input !== path) return;
  state.info = info;
  state.trimStart = 0;
  state.trimEnd = info.duration;
  state.trimEnabled = false;
  // fresh caches for this file; stand-in preview frames may be up to half of
  // 1/120th of its length away while the exact one loads
  thumbCache.clear(); thumbChars = 0;
  gifEstCache.clear();
  thumbGrid = Math.max(0.5, (info.duration || 10) / 120);

  // default content mode: if no video, jump to audio
  setMode(info.has_video ? "video" : "audio");

  const chips = [];
  if (info.has_video) chips.push(`${info.width}×${info.height}`);
  if (info.fps) chips.push(`${info.fps.toFixed(info.fps % 1 ? 2 : 0)} fps`);
  if (info.duration) chips.push(fmtTime(info.duration));
  if (info.vcodec) chips.push(info.vcodec.toUpperCase());
  if (info.has_audio && info.acodec) chips.push("🔊 " + info.acodec.toUpperCase());
  if (info.size_bytes) chips.push(fmtBytes(info.size_bytes));
  $("metaChips").innerHTML = chips.map((c) => `<span class="chip">${escapeHtml(c)}</span>`).join("");
  updateConvertLabel();

  // hide upscale presets above the source resolution
  refreshResPills();

  initTrim();
  // trim starts collapsed for each new file
  $("trimToggle").classList.remove("active");
  $("trimToggle").setAttribute("aria-expanded", "false");
  $("trimPanel").classList.add("hidden");
  // match the preview frame to the real video aspect ratio
  if (info.has_video && info.width && info.height) {
    document.querySelector(".frame-wrap.big").style.setProperty("--ar", `${info.width} / ${info.height}`);
  }
  updateTrimStageVisibility();
  recomputeOutput();
  updateEstimate();
  fitWindow(true);
}

// ---- mode + pill wiring ------------------------------------
function setMode(mode) {
  state.mode = mode;
  document.querySelectorAll("#modes .modebtn").forEach((b) => b.classList.toggle("active", b.dataset.mode === mode));
  const idx = ["video", "audio", "gif", "discord"].indexOf(mode);
  $("modeGlow").style.transform = `translateX(${idx * 100}%)`;

  $("panel-video").classList.toggle("hidden", mode !== "video");
  $("panel-audio").classList.toggle("hidden", mode !== "audio");
  $("panel-gif").classList.toggle("hidden", mode !== "gif");
  $("panel-discord").classList.toggle("hidden", mode !== "discord");
  $("resGroup").classList.toggle("hidden", mode === "audio" || mode === "discord");
  recomputeOutput();
  updateEstimate();
  updateTrimStageVisibility();
  warmEncoder();
  syncPressed();
  fitWindow(true);
}

// Settle the video encoder (a GPU probe the first time) while settings are
// being picked, so Convert starts encoding straight away.
function warmEncoder() {
  if (state.appMode !== "convert" || state.mode !== "video") return; // Discord always encodes on the CPU
  invoke("prepare_encoder", { format: state.format }).catch(() => {});
}

document.querySelectorAll("#modes .modebtn").forEach((b) =>
  b.addEventListener("click", () => setMode(b.dataset.mode))
);

function wirePills(containerId, attr, key, after) {
  $(containerId).querySelectorAll(".pill").forEach((b) =>
    b.addEventListener("click", () => {
      $(containerId).querySelectorAll(".pill").forEach((x) => x.classList.remove("active"));
      b.classList.add("active");
      state[key] = b.dataset[attr];
      if (after) after();
    })
  );
}
wirePills("resPills", "res", "resolution", () => { recomputeOutput(); updateEstimate(); });
wirePills("fmtPills", "fmt", "format", () => { recomputeOutput(); updateEstimate(); warmEncoder(); });
wirePills("qualityRow", "q", "quality", updateEstimate);
wirePills("audioPills", "af", "audioFormat", () => { recomputeOutput(); updateEstimate(); });

// size mode segmented
document.querySelectorAll("#sizeMode .pill").forEach((b) =>
  b.addEventListener("click", () => {
    document.querySelectorAll("#sizeMode .pill").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    state.sizeMode = b.dataset.size;
    const target = state.sizeMode === "target";
    $("qualityRow").classList.toggle("hidden", target);
    $("targetRow").classList.toggle("hidden", !target);
    updateEstimate();
    fitWindow(true);
  })
);

// target size chips + slider
$("targetRow").querySelectorAll(".pill").forEach((b) =>
  b.addEventListener("click", () => {
    $("targetRow").querySelectorAll(".pill").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    state.targetMb = +b.dataset.mb;
    $("mbSlider").value = state.targetMb;
    $("mbValue").textContent = state.targetMb;
    updateEstimate();
  })
);
$("mbSlider").addEventListener("input", (e) => {
  state.targetMb = +e.target.value;
  $("mbValue").textContent = state.targetMb;
  $("targetRow").querySelectorAll(".pill").forEach((x) => x.classList.remove("active"));
  updateEstimate();
});

// Discord max size: the slider runs 1-500 MB on a log scale, so the small
// sizes that matter most (10 MB) get most of the travel.
const DISCORD_MAX_MB = 500;
const discordMbFromPos = (pos) => Math.max(1, Math.round(Math.exp((pos / 1000) * Math.log(DISCORD_MAX_MB))));
const discordPosFromMb = (mb) => Math.round((Math.log(mb) / Math.log(DISCORD_MAX_MB)) * 1000);
$("discordMbSlider").value = discordPosFromMb(state.discordMb);
$("discordMbValue").textContent = state.discordMb;
$("discordMbSlider").addEventListener("input", (e) => {
  state.discordMb = discordMbFromPos(+e.target.value);
  $("discordMbValue").textContent = state.discordMb;
  localStorage.setItem("meowverter_discordmb", state.discordMb);
  updateEstimate();
});

// How the picture will hold up at this size, from bits per pixel per frame
// (same budget the encoder gets: 95% of the size minus the audio).
function updateDiscordHint() {
  const el = $("discordHint");
  const info = state.info;
  if (!el || !info || !info.width || !info.height || state.batch) {
    if (el) el.textContent = "Plays right in the chat. Same resolution and frame rate as the original, always under the size you pick.";
    return;
  }
  const dur = Math.max(0.1, state.trimEnabled ? (state.trimEnd - state.trimStart) : info.duration);
  const totalKbps = (state.discordMb * 0.95 * 8192) / dur;
  const audioKbps = !info.has_audio ? 0 : totalKbps >= 2000 ? 128 : totalKbps >= 600 ? 96 : 64;
  const videoKbps = Math.max(80, totalKbps - audioKbps);
  const fps = info.fps > 0 ? info.fps : 30;
  const bpp = (videoKbps * 1000) / (info.width * info.height * fps);
  const look = bpp >= 0.1 ? "looks great" : bpp >= 0.05 ? "looks good" : bpp >= 0.025 ? "looks okay" : "will look blocky, try a bigger size or a shorter trim";
  const mbps = videoKbps >= 1000 ? `${(videoKbps / 1000).toFixed(1)} Mbps` : `${Math.round(videoKbps)} kbps`;
  el.textContent = `${info.width}×${info.height} at ${Math.round(fps)} fps, ${mbps}: ${look}.`;
}

// fps slider
$("fpsSlider").addEventListener("input", (e) => {
  state.fps = +e.target.value;
  $("fpsValue").textContent = state.fps;
  updateEstimate();
});

// gif quality slider
const GIF_Q_LABELS = { 1: "Low", 2: "Medium", 3: "Balanced", 4: "High", 5: "Best" };
$("gifQSlider").addEventListener("input", (e) => {
  state.gifQuality = +e.target.value;
  $("gifQValue").textContent = GIF_Q_LABELS[state.gifQuality] || "Balanced";
  updateEstimate();
});

// ---- trim --------------------------------------------------
// sliders work in whole frames so each arrow press = exactly 1 frame
function initTrim() {
  const frames = curFrames();
  for (const id of ["trimStart", "trimEnd"]) {
    $(id).min = 0;
    $(id).max = frames;
    $(id).step = 1;
  }
  $("trimStart").value = 0;
  $("trimEnd").value = frames;
  updateTrim();
}
function updateTrim(which) {
  const fps = curFps();
  const frames = curFrames();
  let a = Math.round(+$("trimStart").value);
  let b = Math.round(+$("trimEnd").value);
  if (a > b - 1) {
    // keep at least a 1-frame gap; push whichever handle didn't just move
    if (which === "start") a = Math.max(0, b - 1);
    else b = Math.min(frames, a + 1);
    $("trimStart").value = a;
    $("trimEnd").value = b;
  }
  state.trimStart = a / fps;
  state.trimEnd = b / fps;
  const pa = frames ? (a / frames) * 100 : 0;
  const pb = frames ? (b / frames) * 100 : 0;
  $("trackFill").style.left = pa + "%";
  $("trackFill").style.width = (pb - pa) + "%";
  $("trimStartLabel").textContent = fmtTimeFine(state.trimStart);
  $("trimEndLabel").textContent = fmtTimeFine(state.trimEnd);
  const trimmed = a > 0 || b < frames;
  $("trimReadout").textContent = trimmed ? `${fmtTime(state.trimEnd - state.trimStart)} clip` : "";
  if (state.trimEnabled) scheduleThumb(which || "start");
  updateEstimate();
}

// Frames for the big preview. One ffmpeg grab runs at a time, always for the
// newest handle position: dragging never stacks up processes, and a slow older
// frame can't land on top of a newer one. Frames are exact; while one loads,
// the nearest frame already grabbed stands in.
const THUMB_CACHE_MAX = 150;
const THUMB_CHAR_LIMIT = 12 * 1024 * 1024;
let thumbChars = 0;
const THUMB_TIMEOUT_MS = 10000; // a stalled grab (sleeping/network drive) mustn't freeze the preview
const thumbCache = new Map();   // time (ms) -> data URL, cleared per source, oldest first
let thumbGrid = 1;              // seconds; a stand-in may be half of this away (set on load)
let thumbWant = null;           // newest position asked for: { ms, source, seq }
let thumbBusy = false;
let thumbSeq = 0;               // bumps with every request
let thumbShownSeq = 0;          // request whose frame is on screen

function showThumb(url, seq) {
  if (seq < thumbShownSeq) return; // a newer position is already showing
  thumbShownSeq = seq;
  $("thumbView").src = url;
}
function rememberThumb(ms, url) {
  thumbChars -= thumbCache.get(ms)?.length || 0;
  thumbCache.delete(ms);           // re-inserting marks it most recently used
  thumbCache.set(ms, url);
  thumbChars += url.length;
  while (thumbCache.size > THUMB_CACHE_MAX || thumbChars > THUMB_CHAR_LIMIT) {
    const oldest = thumbCache.keys().next().value;
    thumbChars -= thumbCache.get(oldest).length;
    thumbCache.delete(oldest);
  }
}
function nearestThumb(ms) {
  let best = null, bestGap = thumbGrid * 500;
  for (const [key, url] of thumbCache) {
    const gap = Math.abs(key - ms);
    if (gap <= bestGap) { bestGap = gap; best = url; }
  }
  return best;
}
// grab frames at the preview's real size (device pixels) so it stays sharp
function thumbHeight() {
  const h = $("thumbView").getBoundingClientRect().height || 375;
  return Math.round(h * (window.devicePixelRatio || 1));
}

// Show whichever point is being adjusted in the single big preview.
function scheduleThumb(which) {
  const w = which === "end" ? "end" : "start";
  const t = w === "end" ? Math.max(0, state.trimEnd - 0.05) : state.trimStart;
  $("thumbTag").textContent = (w === "end" ? "OUT · " : "IN · ") + fmtTimeFine(t);
  // YouTube: no local file to grab frames from - show the video's poster
  if (state.appMode === "youtube") {
    if (state.ytInfo && state.ytInfo.thumbnail) $("thumbView").src = state.ytInfo.thumbnail;
    return;
  }
  if (!state.input || !(state.info && state.info.has_video)) return;
  const seq = ++thumbSeq;
  const ms = Math.round(t * 1000);
  const hit = thumbCache.get(ms);
  if (hit) {                            // already grabbed → show instantly, no ffmpeg
    rememberThumb(ms, hit);
    thumbWant = null;
    showThumb(hit, seq);
    return;
  }
  const near = nearestThumb(ms);
  if (near) showThumb(near, seq);
  thumbWant = { ms, source: state.input, seq };
  if (!thumbBusy) pumpThumbs();
}
async function pumpThumbs() {
  thumbBusy = true;
  try {
    while (thumbWant) {
      const { ms, source, seq } = thumbWant;
      thumbWant = null;
      if (source !== state.input) continue;
      let url = thumbCache.get(ms);
      if (!url) {
        try {
          let timeout;
          url = await Promise.race([
            invoke("thumbnail", { path: source, time: ms / 1000, height: thumbHeight() }),
            new Promise((resolve) => { timeout = setTimeout(() => resolve(null), THUMB_TIMEOUT_MS); }),
          ]).finally(() => clearTimeout(timeout));
        } catch (e) {
          url = null; // a failed frame grab shouldn't break anything
        }
        if (!url || source !== state.input) continue;
        rememberThumb(ms, url);
      }
      showThumb(url, seq);
    }
  } finally {
    thumbBusy = false;
  }
}
function curDuration() {
  if (state.appMode === "youtube") return state.ytInfo ? state.ytInfo.duration : 0;
  return state.info ? state.info.duration : 0;
}
function curFps() {
  if (state.appMode === "convert" && state.info && state.info.fps > 0) return state.info.fps;
  return 30; // YouTube (fps unknown; trims by time) or missing fps
}
function curFrames() {
  return Math.max(1, Math.round(curDuration() * curFps()));
}
function curHasPreview() {
  if (state.appMode === "youtube") return !!state.ytInfo;
  return !!(state.info && state.info.has_video);
}
function updateTrimStageVisibility() {
  $("trimStage").style.display = curHasPreview() ? "flex" : "none";
}
$("trimStart").addEventListener("input", () => updateTrim("start"));
$("trimEnd").addEventListener("input", () => updateTrim("end"));
$("trimReset").addEventListener("click", initTrim);

// Click a handle, then ←/→ nudge it 1 frame at a time. Hold to accelerate.
let trimHold = 0;
function onTrimKey(e, id, which) {
  if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
  e.preventDefault();
  trimHold = e.repeat ? trimHold + 1 : 0;
  const step = trimHold < 8 ? 1 : trimHold < 20 ? 5 : trimHold < 45 ? 20 : 60;
  const dir = e.key === "ArrowRight" ? 1 : -1;
  const input = $(id);
  let v = Math.round(+input.value) + dir * step;
  v = Math.max(+input.min, Math.min(+input.max, v));
  input.value = v;
  updateTrim(which);
}
$("trimStart").addEventListener("keydown", (e) => onTrimKey(e, "trimStart", "start"));
$("trimEnd").addEventListener("keydown", (e) => onTrimKey(e, "trimEnd", "end"));
$("trimStart").addEventListener("keyup", () => { trimHold = 0; });
$("trimEnd").addEventListener("keyup", () => { trimHold = 0; });
$("trimToggle").addEventListener("click", () => {
  state.trimEnabled = !state.trimEnabled;
  $("trimToggle").classList.toggle("active", state.trimEnabled);
  $("trimToggle").setAttribute("aria-expanded", String(state.trimEnabled));
  $("trimPanel").classList.toggle("hidden", !state.trimEnabled);
  if (state.trimEnabled) {
    updateTrimStageVisibility();
    scheduleThumb("start");
  }
  updateEstimate();
  fitWindow(true);
});

// ---- output path -------------------------------------------
function currentExt() {
  if (state.mode === "audio") return state.audioFormat;
  if (state.mode === "gif") return "gif";
  if (state.mode === "discord") return "mp4";
  return { mp4_h264: "mp4", mp4_h265: "mp4", mp4_av1: "mp4", webm: "webm", mkv: "mkv" }[state.format] || "mp4";
}
let lastOutDir = localStorage.getItem("meowverter_outdir") || "";
function recomputeOutput() {
  if (state.userOutput && state.output) {
    const {dir,sep,base} = splitPath(state.output);
    state.output = dir + sep + base + "." + currentExt();
  }
  if (!state.input || state.userOutput) {
    updateOutLabel();
    return;
  }
  const { dir, base, sep } = splitPath(state.input);
  // delete-original mode always saves next to the original (it replaces it)
  const outDir = state.deleteOriginal ? dir : (lastOutDir || dir);
  state.output = `${outDir}${sep}${base}_Meowverter.${currentExt()}`;
  updateOutLabel();
}
function updateOutLabel() {
  if (!state.output) { $("outName").textContent = "-"; return; }
  const { name } = splitPath(state.output);
  $("outName").textContent = name;
  $("outName").title = state.output;
}
$("changeOut").addEventListener("click", async () => {
  const { base } = splitPath(state.input || "output");
  const ext = currentExt();
  const chosen = await invoke("pick_output", { defaultName: `${base}_Meowverter.${ext}`, ext });
  if (chosen) {
    state.output = chosen; state.userOutput = true; updateOutLabel();
    lastOutDir = splitPath(chosen).dir;          // remember this folder for next time
    localStorage.setItem("meowverter_outdir", lastOutDir);
  }
});

// ---- size estimate -----------------------------------------
// Rough H.265/VP9 video bitrate (kbps) by output height, "balanced" baseline.
function bitrateKbps(h) {
  if (h >= 2160) return 14000;
  if (h >= 1440) return 8000;
  if (h >= 1080) return 4500;
  if (h >= 720) return 2500;
  if (h >= 480) return 1200;
  return 700;
}
function estimateBytes() {
  const info = state.info;
  if (!info) return null;
  const dur = Math.max(0.1, state.trimEnabled ? (state.trimEnd - state.trimStart) : info.duration);
  const KBPS = 125; // kbps -> bytes/sec (×1000 ÷ 8)

  if (state.mode === "audio") {
    const kbps = state.audioFormat === "wav" ? 1411 : 192;
    return kbps * KBPS * dur;
  }
  // gif is handled separately (sample-encoded) in updateEstimate
  if (state.mode === "discord") return state.discordMb * 1024 * 1024;
  // video
  if (state.sizeMode === "target") return state.targetMb * 1024 * 1024;
  const h = state.resolution === "source" ? (info.height || 1080) : +state.resolution;
  const qf = { high: 1.7, balanced: 1.0, small: 0.55 }[state.quality] || 1;
  const codecF = state.format === "webm" ? 1.05 : 1.0;
  const videoKbps = bitrateKbps(h) * qf * codecF;
  const audioKbps = info.has_audio ? 160 : 0;
  return (videoKbps + audioKbps) * KBPS * dur;
}
function updateEstimate() {
  if (state.appMode === "youtube") { updateYtEstimate(); return; }
  const el = $("sizeEstimate");
  if (!el) return;
  // GIF: too content-dependent for a formula - encode a short sample and scale it
  if (state.appMode === "convert" && state.mode === "gif" && state.input) {
    scheduleGifEstimate();
    return;
  }
  if (state.mode === "discord") updateDiscordHint();
  const bytes = estimateBytes();
  if (bytes == null) { el.textContent = "-"; return; }
  const isTarget = (state.mode === "video" && state.sizeMode === "target") || state.mode === "discord";
  el.textContent = (isTarget ? "≤ " : "≈ ") + fmtBytes(bytes);
}

let gifEstTimer;
const gifEstCache = new Map();
function gifEstKey() {
  const dur = state.trimEnabled ? Math.max(0.1, state.trimEnd - state.trimStart) : (state.info ? state.info.duration : 0.1);
  const start = state.trimEnabled ? state.trimStart : 0;
  const input = state.input;
  return { key: `${input}|${state.resolution}|${state.fps}|${state.gifQuality}|${Math.round(start)}|${Math.round(dur)}`, input, start, dur };
}
function scheduleGifEstimate() {
  const el = $("sizeEstimate");
  const { key, input, start, dur } = gifEstKey();
  if (gifEstCache.has(key)) { el.textContent = "≈ " + fmtBytes(gifEstCache.get(key)); return; }
  el.textContent = "≈ …";
  clearTimeout(gifEstTimer);
  gifEstTimer = setTimeout(async () => {
    try {
      const bytes = await invoke("estimate_gif", {
        opts: { input, resolution: state.resolution, fps: state.fps, gifQuality: state.gifQuality, start, duration: dur },
      });
      gifEstCache.set(key, bytes);
      // only show if these settings are still current (guard against out-of-order results)
      if (gifEstKey().key === key && state.mode === "gif" && state.appMode === "convert") {
        el.textContent = "≈ " + fmtBytes(bytes);
      }
    } catch (e) {
      if (gifEstKey().key === key) el.textContent = "≈ ?";
    }
  }, 450);
}

// ---- youtube download size estimate ------------------------
let ytSizeTimer;
const ytSizeCache = new Map();
function currentYtFrac() {
  const full = state.ytInfo ? state.ytInfo.duration : 0;
  const dur = state.trimEnabled ? Math.max(0.1, state.trimEnd - state.trimStart) : full;
  return full > 0 ? Math.min(1, dur / full) : 1;
}
function showYtSize(fullBytes) {
  const el = $("ytSizeEst");
  if (!el) return;
  if (!fullBytes || fullBytes <= 0) { el.textContent = ""; return; }
  el.textContent = "≈ " + fmtBytes(fullBytes * currentYtFrac());
}
function updateYtEstimate() {
  const el = $("ytSizeEst");
  if (!el) return;
  if (!state.ytInfo) { el.textContent = ""; return; }
  if (state.mode === "audio") {
    // audio is re-encoded to MP3 192k, so size follows that bitrate
    const dur = state.trimEnabled ? Math.max(0.1, state.trimEnd - state.trimStart) : (state.ytInfo.duration || 0.1);
    el.textContent = "≈ " + fmtBytes(192 * 125 * dur);
    return;
  }
  scheduleYtSize();
}
function scheduleYtSize() {
  const el = $("ytSizeEst");
  if (state.mode === "audio") { el.textContent = ""; return; } // audio downloads: no size estimate
  const url = state.dlUrl || $("ytUrl").value.trim();
  const quality = state.resolution === "source" ? "best" : state.resolution;
  const key = `${url}|${quality}`;
  if (ytSizeCache.has(key)) { showYtSize(ytSizeCache.get(key)); return; }
  el.textContent = "estimating…";
  clearTimeout(ytSizeTimer);
  ytSizeTimer = setTimeout(async () => {
    try {
      const bytes = await invoke("youtube_size", { opts: { url, quality } });
      ytSizeCache.set(key, bytes);
      const curUrl = state.dlUrl || $("ytUrl").value.trim();
      const curKey = `${curUrl}|${state.resolution === "source" ? "best" : state.resolution}`;
      if (state.appMode === "youtube" && state.mode !== "audio" && curKey === key) showYtSize(bytes);
    } catch (e) {
      el.textContent = "";
    }
  }, 400);
}

// ---- convert -----------------------------------------------
const RING_C = 326.7;
function setRing(pct) {
  pct = Math.max(0, Math.min(100, pct || 0));
  $("ringFg").style.strokeDashoffset = RING_C * (1 - pct / 100);
  const shown = String(Math.round(pct));
  setText($("pctValue"), shown);
  $("ring").setAttribute("aria-valuenow", shown);
}
// One job (a convert or a download) at a time. While it runs the button that
// started it still has the focus underneath the overlay, so Enter or Space
// would start a second one - which the backend refuses, and whose error used
// to close the progress view of the job that was still running.
let jobBusy = false, jobStarted = 0;
function openProgress(title, sub, fileName) {
  jobBusy = true;
  jobStarted = performance.now();
  if (document.activeElement && document.activeElement !== document.body) document.activeElement.blur();
  setRing(0);
  $("progTitle").textContent = title;
  $("progSub").textContent = sub;
  $("progFile").textContent = fileName || "";
  $("progFile").classList.toggle("hidden", !fileName);
  $("cancelBtn").disabled = false;
  $("cancelBtn").textContent = "Cancel";
  $("progressOverlay").classList.remove("hidden");
}
function closeProgress() {
  jobBusy = false;
  $("progressOverlay").classList.add("hidden");
}
// "0:59 left · 3.2x · 0:12 so far". The time left comes from ffmpeg's own
// speed when it reports one, otherwise from how long the job took so far.
function progressLine(pct, speedText, extra) {
  const bits = [];
  const elapsed = (performance.now() - jobStarted) / 1000;
  const sp = parseFloat(speedText); // "3.2x" -> 3.2
  if (sp > 0 && convDur > 0 && pct > 0) bits.push(fmtTime((convDur * (1 - pct / 100)) / sp) + " left");
  else if (pct >= 3 && elapsed >= 3) bits.push(fmtTime((elapsed * (100 - pct)) / pct) + " left");
  if (extra) bits.push(extra);
  if (speedText && sp > 0) bits.push(speedText);
  if (elapsed >= 5) bits.push(fmtTime(elapsed) + " so far");
  return bits.join(" · ") || "encoding";
}
let convDur = 0; // duration of the current convert, for ETA
let vmafCtx = null; // {reference, distorted, refStart} for the quality check
// batch state (declared early so the convert listener can route to it)
let batchCancelling = false;
let batchActive = -1, batchResolve = null, batchReject = null, batchRunning = false, lastOutputSize = 0;

$("convertBtn").addEventListener("click", () => {
  if (jobBusy) return;
  if (state.appMode === "youtube") return startYoutube();
  if (state.batch) return runBatch();
  startConvert();
});

async function startConvert() {
  if (!state.input || !state.info) return;
  const full = state.info ? state.info.duration : 0;
  const dur = state.trimEnabled ? Math.max(0.1, state.trimEnd - state.trimStart) : (full || 0.1);
  convDur = dur;

  const opts = {
    input: state.input,
    output: state.output,
    mode: state.mode,
    resolution: state.resolution,
    format: state.format,
    quality: state.quality,
    targetSizeMb: state.mode === "discord" ? state.discordMb
      : state.mode === "video" && state.sizeMode === "target" ? state.targetMb : null,
    trimStart: state.trimEnabled && state.trimStart > 0 ? state.trimStart : null,
    trimEnd: state.trimEnabled && state.trimEnd < full ? state.trimEnd : null,
    fps: state.mode === "gif" ? state.fps : null,
    gifQuality: state.gifQuality,
    audioFormat: state.audioFormat,
    totalDuration: dur,
    deleteOriginal: state.deleteOriginal,
  };

  openProgress("Converting…", "warming up the encoder", splitPath(state.input).name);

  try {
    await invoke("start_convert", { opts });
  } catch (e) {
    closeProgress();
    showError("Couldn't start the convert", e);
  }
}

function startYoutube() {
  const url = state.dlUrl || $("ytUrl").value.trim(); // resolved YouTube URL for Spotify links
  if (!url) { $("ytUrl").focus(); return; }
  if (isMusicLink(url)) { showError("Couldn't find that song", "Try a different link, or paste the artist and title into a YouTube search."); return; }
  if (!/^https?:\/\/\S+/i.test(url)) { showError("That doesn't look like a link", "Paste the full address, starting with https://"); return; }
  const dur = curDuration();
  const opts = {
    url,
    quality: state.resolution === "source" ? "best" : state.resolution,
    format: state.format === "webm" ? "webm" : "mp4",
    mode: state.mode === "audio" ? "audio" : "video",
    trimStart: state.trimEnabled ? state.trimStart : null,
    trimEnd: state.trimEnabled ? state.trimEnd : null,
  };
  convDur = 0;
  openProgress("Downloading…", "reaching the site", state.ytInfo && state.ytInfo.title ? state.ytInfo.title : "");
  invoke("download_youtube", { opts }).catch((e) => {
    closeProgress();
    showError("Couldn't start the download", e);
  });
}

listen("convert", ({ payload }) => {
  // batch mode: route progress/result to the active row
  if (batchActive >= 0) {
    if (payload.stage === "progress") setRowProgress(batchActive, payload.percent || 0, payload);
    else if (payload.stage === "done") { lastOutputSize = payload.outputSize || 0; if (batchResolve) batchResolve(payload); }
    else if (payload.stage === "error") { if (batchReject) batchReject(payload.message || "failed"); }
    else if (payload.stage === "cancelled") { if (batchReject) batchReject("cancelled"); }
    return;
  }
  if (payload.stage === "progress") {
    setRing(payload.percent || 0);
    const pass = payload.passes > 1 ? `pass ${payload.pass}/${payload.passes}` : "";
    setText($("progSub"), progressLine(payload.percent || 0, payload.speed, pass));
  } else if (payload.stage === "done") {
    setRing(100);
    state.output = payload.output || state.output; // may have taken the original's name
    setTimeout(() => {
      closeProgress();
      const { name } = splitPath(payload.output || state.output);
      showDone(name, payload.warning);
      let sub = "your file is ready";
      if (payload.outputSize && state.info && state.info.size_bytes) {
        const inB = state.info.size_bytes, outB = payload.outputSize;
        const pct = Math.round((1 - outB / inB) * 100);
        sub = `${fmtBytes(inB)} → ${fmtBytes(outB)} · ${pct >= 0 ? "saved " + pct + "%" : -pct + "% bigger"}`;
      }
      $("doneSub").textContent = sub;
      $("againBtn").textContent = "Convert another";
      // quality check is offered for single video converts only
      const canVmaf = state.appMode === "convert" && (state.mode === "video" || state.mode === "discord") && !!state.input && !state.deleteOriginal;
      vmafCtx = canVmaf ? { reference: state.input, distorted: payload.output || state.output, refStart: state.trimEnabled ? state.trimStart : 0 } : null;
      $("vmafResult").classList.add("hidden");
      $("vmafResult").textContent = "";
      const vb = $("vmafBtn");
      vb.classList.toggle("hidden", !canVmaf);
      vb.disabled = false; vb.textContent = "Check quality";
      $("doneOverlay").classList.remove("hidden");
      $("revealBtn").focus();
    }, 300);
  } else if (payload.stage === "cancelled") {
    closeProgress();
  } else if (payload.stage === "error") {
    closeProgress();
    showError("The convert didn't work", payload.message || "FFmpeg stopped without saying why.");
  }
});
// the finished file's name and, if something didn't go to plan, a note
function showDone(fileName, warning) {
  $("doneFile").textContent = fileName || "";
  $("doneFile").classList.toggle("hidden", !fileName);
  $("doneWarning").textContent = warning || "";
  $("doneWarning").classList.toggle("hidden", !warning);
}

$("vmafBtn").addEventListener("click", async () => {
  if (!vmafCtx) return;
  const vb = $("vmafBtn"); vb.disabled = true; vb.textContent = "Measuring…";
  const res = $("vmafResult");
  res.className = "vmaf-result"; res.classList.remove("hidden");
  res.textContent = "Measuring quality…";
  try {
    const score = await invoke("vmaf", { opts: { reference: vmafCtx.reference, distorted: vmafCtx.distorted, refStart: vmafCtx.refStart, seconds: 20 } });
    const s = Math.round(score * 10) / 10;
    let tier, label;
    if (s >= 95) { tier = "good"; label = "visually identical"; }
    else if (s >= 90) { tier = "good"; label = "excellent"; }
    else if (s >= 80) { tier = "ok"; label = "good"; }
    else { tier = "low"; label = "noticeable quality loss"; }
    res.className = "vmaf-result " + tier;
    res.innerHTML = `VMAF <span class="vq-score">${s}</span> · ${label}`;
    vb.classList.add("hidden");
  } catch (e) {
    res.className = "vmaf-result"; res.textContent = "Couldn't measure quality.";
    vb.disabled = false; vb.textContent = "Check quality";
  }
});

$("cancelBtn").addEventListener("click", () => {
  $("cancelBtn").disabled = true;
  $("cancelBtn").textContent = "Stopping…";
  invoke("cancel_convert");
});
$("revealBtn").addEventListener("click", () => invoke("reveal", { path: state.output }));
$("againBtn").addEventListener("click", () => $("doneOverlay").classList.add("hidden"));

// ---- app mode (Upload converter  vs  YouTube downloader) ---
function setAppModeVisuals(mode) {
  // mode: "landing" | "convert" | "youtube"
  state.appMode = mode;
  document.body.dataset.app = mode;
  $("resFirstPill").textContent = mode === "youtube" ? "Best" : "Source";
  updateConvertLabel();
}
function updateConvertLabel() {
  const btn = $("convertBtn");
  const el = btn.querySelector(".convert-label");
  // a single file can't be converted until its details are read
  const reading = state.appMode === "convert" && !state.batch && !!state.input && !state.info;
  btn.disabled = reading || batchCancelling;
  if (reading) { el.textContent = "Reading the file…"; return; }
  if (state.appMode === "youtube") { el.textContent = "Download"; return; }
  if (batchRunning) {
    const at = batchActive >= 0 ? ` · file ${state.queue.filter((f) => f.status === "done").length + 1} of ${state.queue.length}` : "";
    el.textContent = "Cancel" + at;
    return;
  }
  if (state.batch) { el.textContent = `Convert ${state.queue.length} file${state.queue.length === 1 ? "" : "s"}`; return; }
  el.textContent = "Convert";
}
function updateControlsVisibility() {
  const mode = state.appMode;
  let show;
  if (mode === "landing") show = false; // nothing chosen yet
  else if (mode === "youtube") show = !!state.ytInfo || state.ytInfoFailed; // fail open
  else show = state.batch || !!state.input; // convert
  $("controls").classList.toggle("hidden", !show);
  $("startOver").classList.toggle("hidden", mode === "landing");
  // trim needs a known duration - hide it when the video info is missing
  const tg = document.querySelector(".trim-group");
  if (tg) tg.classList.toggle("hidden", mode === "youtube" && !state.ytInfo);
  if (mode === "convert" && !state.batch) {
    $("fileCard").classList.toggle("hidden", !state.input);
  }
}
function refreshResPills() {
  // hide resolutions higher than the source/video can provide (keep "Source"/"Best")
  const maxH = state.appMode === "youtube"
    ? (state.ytInfo ? state.ytInfo.height : 0)
    : (state.info && state.info.has_video ? state.info.height : 0);
  let activeHidden = false;
  document.querySelectorAll("#resPills .pill").forEach((b) => {
    const r = b.dataset.res;
    const block = r !== "source" && maxH > 0 && +r > maxH;
    b.style.display = block ? "none" : "";
    if (block && b.classList.contains("active")) activeHidden = true;
  });
  // if the picked resolution is no longer available, fall back to Source/Best
  if (activeHidden) {
    document.querySelectorAll("#resPills .pill").forEach((x) => x.classList.remove("active"));
    $("resFirstPill").classList.add("active");
    state.resolution = "source";
  }
  syncPressed();
}
function setAppMode(mode) {
  // leaving convert clears any batch queue
  state.batch = false;
  state.queue = [];
  document.body.dataset.batch = "off";
  setAppModeVisuals(mode);
  if (mode === "youtube" && (state.mode === "gif" || state.mode === "discord")) setMode("video");
  refreshResPills();
  // reset trim for the new context + pull the active source's dimensions
  state.trimEnabled = false;
  $("trimToggle").classList.remove("active");
  $("trimToggle").setAttribute("aria-expanded", "false");
  $("trimPanel").classList.add("hidden");
  const src = mode === "youtube" ? state.ytInfo : state.info;
  state.trimStart = 0;
  state.trimEnd = src ? src.duration : 0;
  if (src && src.width && src.height) {
    document.querySelector(".frame-wrap.big").style.setProperty("--ar", `${src.width} / ${src.height}`);
  }
  initTrim();
  updateControlsVisibility();
  updateTrimStageVisibility();
  recomputeOutput();
  updateEstimate();
  fitWindow(true);
}
// return to the unified landing (clears whatever source was loaded)
function goLanding() {
  if (batchRunning) return;
  thumbCache.clear(); thumbChars = 0;
  sourceGeneration++;
  clearTimeout(ytFetchTimer);
  thumbWant = null;
  clearTimeout(gifEstTimer);
  clearTimeout(ytSizeTimer);
  state.input = null; state.info = null;
  state.ytInfo = null; state.ytInfoFailed = false;
  $("ytUrl").value = "";
  $("ytInfo").classList.add("hidden");
  $("ytFetching").classList.add("hidden");
  $("ytFetching").classList.remove("err");
  setAppMode("landing"); // clears batch/queue + resets visuals/trim/estimate
}
$("startOver").addEventListener("click", goLanding);

// ---- batch queue (multiple files, shared settings) ---------
function queueKey(path) { return path.startsWith("/") ? path : path.toLowerCase(); }
async function loadQueue(paths) {
  const generation = ++sourceGeneration;
  const seen = new Set();
  const unique = paths.filter((p) => {
    const key = queueKey(p);
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
  setAppModeVisuals("convert");
  state.input = null;
  state.info = null;
  state.batch = true;
  document.body.dataset.batch = "on";
  state.queue = unique.map((p) => ({ path: p, name: splitPath(p).name, status: "queued", info: null, progress: 0 }));
  setMode("video");
  renderBatchList();
  updateControlsVisibility();
  updateConvertLabel();
  fitWindow(true);
  await probeQueueFiles(state.queue, generation);
}
function batchRowStatusText(f) {
  if (f.status === "active") return Math.round(f.progress || 0) + "%";
  if (f.status === "done" && f.warning) return "done · original kept";
  if (f.status === "done") return f.savedPct != null ? `done · saved ${f.savedPct}%` : "done";
  if (f.status === "error") return "failed" + (f.error ? " · " + f.error : "");
  if (f.info) {
    const bits = [];
    if (f.info.has_video && f.info.width) bits.push(`${f.info.width}×${f.info.height}`);
    if (f.info.size_bytes) bits.push(fmtBytes(f.info.size_bytes));
    return bits.join(" · ") || "queued";
  }
  return "queued";
}
function renderBatchList() {
  const total = state.queue.length;
  const nDone = state.queue.filter((f) => f.status === "done").length;
  const nFailed = state.queue.filter((f) => f.status === "error").length;
  let count = `${total} file${total === 1 ? "" : "s"}`;
  if (nDone) count += ` · ${nDone} done`;
  if (nFailed) count += ` · ${nFailed} failed${batchRunning ? "" : " (Convert tries them again)"}`;
  $("batchCount").textContent = count;
  $("batchRows").innerHTML = state.queue.map((f, i) => {
    const cls = f.status === "done" ? "done" : f.status === "error" ? "error" : f.status === "active" ? "active" : "";
    const x = batchRunning ? "" : `<button class="br-x" data-rm="${i}" title="Remove" aria-label="Remove ${escapeHtml(f.name)}">×</button>`;
    const status = batchRowStatusText(f);
    return `<div class="batch-row ${cls}" data-i="${i}">
      <span class="br-name" title="${escapeHtml(f.path)}">${escapeHtml(f.name)}</span>
      <span class="br-status" title="${escapeHtml(f.error || f.warning || status)}">${escapeHtml(status)}</span>
      ${x}
      <span class="br-fill" style="width:${f.progress || 0}%"></span>
    </div>`;
  }).join("");
}

const PROBE_CONCURRENCY = 3;
function refreshBatchRow(file) {
  const i = state.queue.indexOf(file);
  if (i < 0) return;
  const row = $("batchRows").querySelector(`.batch-row[data-i="${i}"]`);
  if (row) row.querySelector(".br-status").textContent = batchRowStatusText(file);
}

async function probeQueueFiles(files, generation) {
  let next = 0;
  async function worker() {
    while (generation === sourceGeneration) {
      const i = next++;
      if (i >= files.length) return;
      const file = files[i];
      try {
        const info = await invoke("probe", { path: file.path });
        if (generation !== sourceGeneration) return;
        file.info = info;
      } catch (e) {
        if (generation !== sourceGeneration) return;
      }
      refreshBatchRow(file);
    }
  }
  const count = Math.min(PROBE_CONCURRENCY, files.length);
  await Promise.all(Array.from({ length: count }, () => worker()));
}

function setRowProgress(i, pct, payload) {
  const f = state.queue[i];
  if (!f) return;
  f.progress = pct;
  const row = $("batchRows").querySelector(`.batch-row[data-i="${i}"]`);
  if (row) {
    row.querySelector(".br-fill").style.width = pct + "%";
    // "38% · 1:12 left" once ffmpeg reports a speed
    let text = Math.round(pct) + "%";
    const sp = payload ? parseFloat(payload.speed) : 0;
    const dur = f.info ? f.info.duration : 0;
    if (sp > 0 && dur > 0 && pct > 0 && pct < 100) text += " · " + fmtTime((dur * (1 - pct / 100)) / sp) + " left";
    setText(row.querySelector(".br-status"), text);
  }
}
function buildBatchOpts(f) {
  const { base, dir, sep } = splitPath(f.path);
  let outDir = dir, joinSep = sep; // default: same folder as each file
  if (state.deleteOriginal) {
    outDir = dir; // replace in place → next to each original
  } else if (state.batchOutDir) {
    outDir = state.batchOutDir.replace(/[\\/]+$/, ""); // one chosen folder for all
    joinSep = outDir.includes("\\") ? "\\" : "/";
  }
  return {
    input: f.path,
    output: `${outDir}${joinSep}${base}_Meowverter.${currentExt()}`,
    mode: state.mode,
    resolution: state.resolution,
    format: state.format,
    quality: state.quality,
    targetSizeMb: state.mode === "discord" ? state.discordMb
      : state.mode === "video" && state.sizeMode === "target" ? state.targetMb : null,
    trimStart: null,
    trimEnd: null,
    fps: state.mode === "gif" ? state.fps : null,
    gifQuality: state.gifQuality,
    audioFormat: state.audioFormat,
    totalDuration: Math.max(0.1, f.info ? f.info.duration : 0.1),
    silent: true,
    deleteOriginal: state.deleteOriginal,
  };
}
async function runBatch() {
  if (batchRunning) {            // the button acts as Cancel mid-run
    batchCancelling = true;
    $("convertBtn").disabled = true;
    invoke("cancel_convert");
    return;
  }
  if (!state.queue.some((f) => f.status !== "done")) return;
  batchRunning = true;
  updateConvertLabel();
  renderBatchList();
  for (let i = 0; i < state.queue.length; i++) {
    if (!batchRunning || batchCancelling) break;
    const f = state.queue[i];
    if (f.status === "done") continue;
    batchActive = i;
    f.status = "active"; f.progress = 0; f.error = "";
    renderBatchList();
    updateConvertLabel();
    try {
      const result = await new Promise((resolve, reject) => {
        batchResolve = resolve; batchReject = reject;
        invoke("start_convert", { opts: buildBatchOpts(f) }).catch(reject);
      });
      f.warning = result.warning;
      f.status = "done"; f.progress = 100;
      f.savedPct = (f.info && f.info.size_bytes && lastOutputSize) ? Math.round((1 - lastOutputSize / f.info.size_bytes) * 100) : null;
    } catch (e) {
      batchResolve = batchReject = null;
      if (e === "cancelled") { f.status = "queued"; f.progress = 0; batchActive = -1; break; }
      f.status = "error"; f.progress = 0;
      f.error = String(e || "failed"); // shown in the row, so a failed file says why
    }
    batchActive = -1; batchResolve = batchReject = null;
    renderBatchList();
  }
  batchActive = -1; batchRunning = false; batchCancelling = false;
  renderBatchList();
  updateConvertLabel();
  const done = state.queue.filter((f) => f.status === "done").length;
  if (done > 0) invoke("notify_done", { title: "Meowverter", body: `${done} of ${state.queue.length} files converted` });
}
// append files to the queue (dedupes; safe to call mid-run - the run loop
// re-checks queue length each iteration, so added files get converted too)
async function appendToQueue(paths) {
  const generation = sourceGeneration;
  const have = new Set(state.queue.map((f) => queueKey(f.path)));
  const added = [];
  for (const path of paths) {
    const key = queueKey(path);
    if (have.has(key)) continue;
    have.add(key);
    added.push({ path, name: splitPath(path).name, status: "queued", info: null, progress: 0 });
  }
  if (!added.length) return;
  state.queue.push(...added);
  renderBatchList(); updateConvertLabel(); fitWindow(true);
  await probeQueueFiles(added, generation);
}
$("batchAdd").addEventListener("click", async () => {
  const paths = await invoke("pick_inputs");
  if (paths && paths.length) appendToQueue(paths);
});
$("batchClear").addEventListener("click", () => {
  if (batchRunning) return;
  goLanding();
});
$("batchRows").addEventListener("click", (e) => {
  const rm = e.target.getAttribute && e.target.getAttribute("data-rm");
  if (rm == null || batchRunning) return;
  state.queue.splice(+rm, 1);
  if (!state.queue.length) { goLanding(); } // last one removed -> back to the landing
  else { renderBatchList(); updateConvertLabel(); }
  fitWindow(true);
});

// ---- source: upload + drag & drop --------------------------
$("uploadPrompt").addEventListener("click", pickFile);
$("changeFile").addEventListener("click", pickFile);

let dropSettleTimer;
function settleDroppedPaint() {
  document.body.classList.add("drop-settle");
  // Make the visible state synchronous. WebView2 can otherwise pause the
  // zero-opacity entrance frame while Windows is completing a native drop.
  void document.body.offsetHeight;
  clearTimeout(dropSettleTimer);
  dropSettleTimer = setTimeout(() => {
    requestAnimationFrame(() => {
      document.body.classList.remove("drop-settle");
      void document.body.offsetHeight;
      fitWindow(false);
    });
  }, 140);
}

// one entry point for incoming files: an active queue (or a running batch)
// absorbs drops instead of being replaced by them
function handleIncomingPaths(arr, fromNativeDrop = false) {
  if (!arr || !arr.length || !$("progressOverlay").classList.contains("hidden")) return;
  if (fromNativeDrop) settleDroppedPaint();
  if (state.appMode === "convert" && (state.batch || batchRunning)) { appendToQueue(arr); return; }
  if (arr.length === 1) loadFile(arr[0]);
  else loadQueue(arr);
}
listen("dropped", ({ payload }) => {
  handleIncomingPaths(Array.isArray(payload) ? payload : [payload], true);
});
// what a drop will do, shown over a window that already has something loaded
// (the landing lights up its upload box instead)
function markDrag() {
  if (document.body.classList.contains("drag")) return;
  $("dropHintText").textContent =
    state.appMode === "convert" && (state.batch || batchRunning) ? "Drop to add to the queue"
    : state.appMode === "convert" ? "Drop to convert this instead"
    : "Drop to convert";
  document.body.classList.add("drag");
}
window.addEventListener("dragover", (e) => { e.preventDefault(); markDrag(); });
window.addEventListener("dragleave", () => document.body.classList.remove("drag"));
window.addEventListener("drop", (e) => {
  e.preventDefault();
  document.body.classList.remove("drag");
  if (!IS_TAURI && e.dataTransfer.files.length) {
    handleIncomingPaths([...e.dataTransfer.files].map((f) => f.name));
  }
});
listen("tauri://drag-enter", markDrag);
listen("tauri://drag-leave", () => document.body.classList.remove("drag"));
listen("tauri://drag-drop", () => document.body.classList.remove("drag"));

// ---- youtube: fetch info as the link is typed --------------
let ytFetchTimer;
// DRM streaming services we resolve to a YouTube match instead of downloading directly
function isMusicLink(u) {
  try {
    const host = new URL(u).hostname;
    return ["spotify.com", "music.apple.com", "tidal.com", "deezer.com"]
      .some(domain => host === domain || host.endsWith("." + domain));
  } catch { return false; }
}

// begin reading a pasted link (Spotify gets resolved to a YouTube match first)
function startFetch(raw) {
  clearTimeout(ytFetchTimer);
  state.ytInfoFailed = false;
  if (state.mode !== "video") setMode("video"); // fresh link defaults to video; music auto-flips to audio
  const f = $("ytFetching");
  f.textContent = isMusicLink(raw) ? "Finding the song…" : "Reading video…";
  f.classList.remove("err", "hidden");
  if (isMusicLink(raw)) resolveAndFetch(raw);
  else { state.dlUrl = raw; fetchYtInfo(raw, raw); }
}

$("ytUrl").addEventListener("input", (e) => {
  const url = $("ytUrl").value.trim();
  clearTimeout(ytFetchTimer);
  state.ytInfo = null;
  state.ytInfoFailed = false;
  state.dlUrl = null;
  ytSizeCache.clear();
  $("ytInfo").classList.add("hidden");
  $("ytFetching").classList.remove("err");
  if (!/^https?:\/\/\S+/i.test(url)) {
    // not a link (yet) - drop back to the landing if we were in download mode
    $("ytFetching").classList.add("hidden");
    if (state.appMode === "youtube") setAppMode("landing");
    else { updateControlsVisibility(); updateTrimStageVisibility(); updateEstimate(); }
    return;
  }
  // a link -> commit to download mode (hides the upload prompt, shows download controls)
  if (state.appMode !== "youtube") setAppMode("youtube");
  else { updateControlsVisibility(); updateTrimStageVisibility(); updateEstimate(); }
  $("ytFetching").textContent = isMusicLink(url) ? "Finding the song…" : "Reading video…";
  $("ytFetching").classList.remove("hidden");
  // a pasted link is already complete - read it now; typing waits for a pause
  const pasted = e.inputType === "insertFromPaste" || e.inputType === "insertFromDrop";
  ytFetchTimer = setTimeout(() => startFetch(url), pasted ? 0 : 600);
});
// Enter = fetch right away; tap the error line to retry
$("ytUrl").addEventListener("keydown", (e) => {
  if (e.key !== "Enter") return;
  const url = $("ytUrl").value.trim();
  if (/^https?:\/\/\S+/i.test(url)) startFetch(url);
});
$("ytFetching").addEventListener("click", () => {
  if (!$("ytFetching").classList.contains("err")) return;
  const url = $("ytUrl").value.trim();
  if (/^https?:\/\/\S+/i.test(url)) startFetch(url);
});

// Spotify -> find the same song on YouTube, then treat it as an audio download
async function resolveAndFetch(raw) {
  try {
    const s = await invoke("resolve_music", { url: raw });
    if ($("ytUrl").value.trim() !== raw) return; // user kept typing
    state.dlUrl = s.youtubeUrl;
    setMode("audio"); // it's music
    fetchYtInfo(s.youtubeUrl, raw, { title: s.title, thumbnail: s.thumbnail }, s.info);
  } catch (e) {
    if ($("ytUrl").value.trim() !== raw) return;
    // Spotify can't fall back to a direct download, so don't show the controls
    state.ytInfoFailed = false;
    state.dlUrl = null;
    const f = $("ytFetching");
    f.textContent = "Couldn't find that song - try a different link.";
    f.classList.add("err");
    f.classList.remove("hidden");
    updateControlsVisibility();
    fitWindow(true);
  }
}

// `known`: info the music search already read, which saves a second fetch
async function fetchYtInfo(fetchUrl, raw, override, known) {
  raw = raw || fetchUrl;
  try {
    const info = known || await invoke("youtube_info", { url: fetchUrl });
    if ($("ytUrl").value.trim() !== raw) return; // user kept typing
    state.dlUrl = fetchUrl;
    if (override) { // Spotify: keep the clean "Artist - Track" name + cover art
      if (override.title) info.title = override.title;
      if (override.thumbnail) info.thumbnail = override.thumbnail;
    }
    state.ytInfo = info;
    $("ytFetching").classList.add("hidden");
    $("ytThumb").src = info.thumbnail || "";
    $("ytTitle").textContent = info.title || "(untitled)";
    const chips = [];
    if (info.width && info.height && state.mode !== "audio") chips.push(`${info.width}×${info.height}`);
    if (info.duration) chips.push(fmtTime(info.duration));
    $("ytChips").innerHTML = chips.map((c) => `<span class="chip">${escapeHtml(c)}</span>`).join("");
    $("ytInfo").classList.remove("hidden");
    if (info.width && info.height) {
      document.querySelector(".frame-wrap.big").style.setProperty("--ar", `${info.width} / ${info.height}`);
    }
    // audio-only source (SoundCloud, music) -> default to an audio download
    if (!info.width || !info.height) setMode("audio");
    refreshResPills(); // hide resolutions above what the video offers
    state.trimStart = 0;
    state.trimEnd = info.duration;
    initTrim();
    // per-quality sizes come free with the info fetch - no extra requests
    if (info.sizes) {
      for (const [q, b] of Object.entries(info.sizes)) {
        if (b > 0) ytSizeCache.set(`${fetchUrl}|${q}`, b);
      }
    }
    updateControlsVisibility();
    updateTrimStageVisibility();
    updateEstimate();
    fitWindow(true);
  } catch (e) {
    if ($("ytUrl").value.trim() !== raw) return;
    showYtError(raw, e);
  }
}

function showYtError(raw, e) {
  // fail open: show the controls anyway - the download itself often still works
  state.ytInfoFailed = true;
  state.dlUrl = state.dlUrl || raw;
  refreshResPills();
  const f = $("ytFetching");
  f.textContent = friendlyYtError(String(e)) + " - tap here to retry, or just hit Download.";
  f.classList.add("err");
  f.classList.remove("hidden");
  updateControlsVisibility();
  updateTrimStageVisibility();
  updateEstimate();
  fitWindow(true);
}

function friendlyYtError(m) {
  m = m || "";
  if (/sign in to confirm|not a bot/i.test(m)) return "YouTube is doing a bot-check right now (it comes and goes)";
  if (/age.?restricted|confirm your age|inappropriate/i.test(m)) return "This video is age-restricted (needs a signed-in account)";
  if (/private video/i.test(m)) return "This video is private";
  if (/copyright|removed/i.test(m)) return "This video was removed";
  if (/not available in your country|geo/i.test(m)) return "This video is region-blocked";
  if (/unavailable/i.test(m)) return "YouTube says this video is unavailable";
  const first = m.replace(/^ERROR:\s*/i, "").split("\n")[0].slice(0, 140);
  return first ? "Couldn't read that link (" + first + ")" : "Couldn't read that link";
}

// ---- youtube download progress (shared overlays) -----------
listen("yt", ({ payload }) => {
  if (payload.stage === "progress" || payload.stage === "setup") {
    setRing(payload.percent || 0);
    setText($("progTitle"), "Downloading…");
    setText($("progSub"), payload.status || "downloading");
    $("progressOverlay").classList.remove("hidden");
  } else if (payload.stage === "done") {
    setRing(100);
    state.output = payload.path;
    setTimeout(() => {
      closeProgress();
      const { name } = splitPath(payload.path);
      showDone(name, "");
      $("doneSub").textContent = "saved to your Downloads folder";
      $("againBtn").textContent = "Download another";
      // no quality check for downloads - drop any left over from a convert
      vmafCtx = null;
      $("vmafResult").classList.add("hidden");
      $("vmafResult").textContent = "";
      $("vmafBtn").classList.add("hidden");
      $("doneOverlay").classList.remove("hidden");
      $("revealBtn").focus();
    }, 300);
  } else if (payload.stage === "cancelled") {
    closeProgress();
  } else if (payload.stage === "error") {
    closeProgress();
    showError("The download didn't work", friendlyYtError(payload.message) + ". Bot-checks and hiccups usually pass - try again in a moment; it carries on from where it stopped.", payload.message);
  }
});

// ---- queue destination folder ------------------------------
function updateBatchOutLabel() {
  const locked = state.deleteOriginal; // delete-original replaces each file in place
  $("batchOutRow").classList.toggle("locked", locked);
  $("batchOutReset").classList.toggle("hidden", locked || !state.batchOutDir);
  const name = $("batchOutName");
  if (locked) {
    name.textContent = "Next to each file (replacing originals)"; name.title = "";
  } else if (state.batchOutDir) {
    name.textContent = state.batchOutDir; name.title = state.batchOutDir;
  } else {
    name.textContent = "Same folder as each file"; name.title = "";
  }
}
$("batchOutChange").addEventListener("click", async () => {
  const chosen = await invoke("pick_folder");
  if (chosen) {
    state.batchOutDir = chosen;
    localStorage.setItem("meowverter_batchoutdir", chosen);
    updateBatchOutLabel();
  }
});
$("batchOutReset").addEventListener("click", () => {
  state.batchOutDir = "";
  localStorage.setItem("meowverter_batchoutdir", "");
  updateBatchOutLabel();
});

// ---- delete-original toggle --------------------------------
function syncDelOrig() {
  $("delOrigBtn").classList.toggle("on", state.deleteOriginal);
  $("delOrigBtn").setAttribute("aria-pressed", String(state.deleteOriginal));
  recomputeOutput();
  updateBatchOutLabel();
}
$("delOrigBtn").addEventListener("click", async () => {
  if (batchRunning) return;
  if (!state.deleteOriginal && !await askUser("Move originals to Trash?", "This applies to all conversions this session, including trimmed clips, GIFs and audio. Keep a backup of anything you need.", "Enable")) return;
  state.deleteOriginal = !state.deleteOriginal;
  syncDelOrig();
});
syncDelOrig();
updateBatchOutLabel();

// ---- pause RGB animations when the window isn't focused ----
function setAnimPaused(p) { document.documentElement.classList.toggle("anim-paused", p); }
document.addEventListener("visibilitychange", () => setAnimPaused(document.hidden));
window.addEventListener("blur", () => setAnimPaused(true));
window.addEventListener("focus", () => setAnimPaused(false));

// ---- freeze the app underneath an open overlay ---------------
// The progress/done/setup overlays cover the app with 72% black and a blur, so
// its RGB effects can't be seen - but they would keep repainting the whole
// window every frame, right while ffmpeg wants the CPU. style.css pauses them;
// pinning #app's hue stops the drifting colors from repainting it too. The
// overlay itself sits outside #app and keeps drifting.
const overlayEls = ["progressOverlay", "doneOverlay", "setupOverlay", "dialogOverlay"].map($);
function syncOverlayFreeze() {
  const open = overlayEls.some((o) => !o.classList.contains("hidden"));
  if (open === document.body.classList.contains("overlay-open")) return;
  document.body.classList.toggle("overlay-open", open);
  if (open) {
    const hue = getComputedStyle(document.documentElement).getPropertyValue("--hue").trim();
    $("app").style.setProperty("--hue", hue);
  } else {
    $("app").style.removeProperty("--hue");
  }
}
const overlayWatch = new MutationObserver(syncOverlayFreeze);
overlayEls.forEach((o) => overlayWatch.observe(o, { attributes: true, attributeFilter: ["class"] }));

// ---- auto converter bar ------------------------------------
// The batch worker (`meowverter --auto-convert`, a background service) runs on
// its own; this bar shows what it's doing and passes on requests that it acts
// on once the current file is finished.
let autoTimer = 0;
function renderAuto(a) {
  const bar = $("autoBar");
  const st = a && a.available ? a.status : null;
  const recentlyDone = st && st.state === "done" && Date.now() / 1000 - st.updated < 6 * 3600;
  const show = !!st && (st.state !== "done" || recentlyDone);
  if (bar.classList.contains("hidden") === show) {
    bar.classList.toggle("hidden", !show);
    fitWindow(true);
  }
  if (!show) return;
  const req = (a.control && a.control.after_current) || "";
  const left = st.remaining === 1 ? "1 file left" : `${st.remaining} files left`;
  let counts = `${st.done} done · ${left}`;
  if (st.failed) counts += ` · ${st.failed} couldn't be converted`;
  let title = "Auto converter", sub = counts;
  if (!a.running && st.state !== "done") {
    title = "Auto converter isn't running";
  } else if (st.state === "converting") {
    title = st.current;
    const eta = st.eta_secs > 0 ? ` · ${fmtTime(st.eta_secs)} left` : "";
    sub = `${st.detail || Math.floor(st.percent) + "%" + eta} · ${counts}`;
  } else if (st.state === "paused_for_game") {
    title = st.current;
    sub = `${st.detail} - continues by itself afterwards · ${counts}`;
  } else if (st.state === "paused") {
    title = "Auto converter paused";
  } else if (st.state === "shutting_down") {
    title = "Shutting the PC down…";
  } else if (st.state === "done") {
    title = "Auto converter finished ✨";
    sub = `${st.done} done · ${fmtBytes(st.saved_bytes)} saved`;
  } else {
    sub = `${st.detail} · ${counts}`; // waiting for a game / disk space / the drive
  }
  if (req === "pause") sub = "Pauses after this file · " + sub;
  if (req === "shutdown") sub = "PC shuts down after this file · " + sub;
  setText($("abTitle"), title);
  setText($("abSub"), sub);
  const busy = st.state === "converting" || st.state === "paused_for_game";
  const width = (busy ? st.percent : 0) + "%";
  if ($("abFill").style.width !== width) $("abFill").style.width = width;
  const active = a.running && !["paused", "done", "shutting_down"].includes(st.state);
  $("abPause").classList.toggle("hidden", !active || !!req);
  $("abShutdown").classList.toggle("hidden", !active || !!req);
  $("abCancel").classList.toggle("hidden", !active || !req);
  $("abResume").classList.toggle("hidden", !(st.state === "paused" || (!a.running && st.state !== "done")));
}
// Every 2 s while there is a worker to follow; where there has never been
// one (every Windows install) a look every 30 s is plenty.
let autoEvery = 0;
async function pollAuto() {
  let a = null;
  try { a = await invoke("auto_status"); renderAuto(a); } catch (e) { /* no worker, nothing to show */ }
  const every = a && a.available ? 2000 : 30000;
  if (every !== autoEvery && !document.hidden) {
    autoEvery = every;
    clearInterval(autoTimer);
    autoTimer = setInterval(pollAuto, every);
  }
}
function startAutoPoll() {
  clearInterval(autoTimer);
  autoEvery = 0;
  pollAuto();
}
async function autoControl(action) {
  try { renderAuto(await invoke("auto_control", { action })); } catch (e) { showError("Couldn't reach the auto converter", e); }
}
$("abPause").addEventListener("click", () => autoControl("pause_after"));
$("abShutdown").addEventListener("click", async () => {
  if (await askUser("Shut the PC down afterwards?", "The PC turns itself off once the file being converted now is finished.", "Shut down after this file")) autoControl("shutdown_after");
});
$("abCancel").addEventListener("click", () => autoControl("cancel_request"));
$("abResume").addEventListener("click", () => autoControl("resume"));
document.addEventListener("visibilitychange", () => {
  if (document.hidden) { clearInterval(autoTimer); autoEvery = 0; }
  else startAutoPoll();
});

// ---- keyboard ------------------------------------------------
// Esc closes a message or the "done" card. Ctrl+O opens files, Ctrl+Enter
// starts the convert/download. Tab stays inside whichever card is open.
function topOverlay() {
  for (const id of ["dialogOverlay", "setupOverlay", "doneOverlay", "progressOverlay"]) {
    if (!$(id).classList.contains("hidden")) return $(id);
  }
  return null;
}
document.addEventListener("keydown", (e) => {
  const over = topOverlay();
  if (e.key === "Escape") {
    if (over === $("dialogOverlay")) closeDialog(dialogCancelValue);
    else if (over === $("doneOverlay")) $("againBtn").click();
    return;
  }
  if (e.key === "Tab" && over) {
    const stops = [...over.querySelectorAll("button:not(.hidden):not(:disabled)")];
    if (!stops.length) { e.preventDefault(); return; }
    const at = stops.indexOf(document.activeElement);
    const next = e.shiftKey ? (at <= 0 ? stops.length - 1 : at - 1) : (at < 0 || at === stops.length - 1 ? 0 : at + 1);
    e.preventDefault();
    stops[next].focus();
    return;
  }
  if (over || !(e.ctrlKey || e.metaKey) || e.altKey) return;
  if (e.key === "o" || e.key === "O") {
    e.preventDefault();
    if (state.appMode === "convert" && state.batch) $("batchAdd").click();
    else pickFile();
  } else if (e.key === "Enter") {
    const btn = $("convertBtn");
    if (!$("controls").classList.contains("hidden") && !btn.disabled) { e.preventDefault(); btn.click(); }
  }
});
// a link pasted anywhere on the landing lands in the link box
document.addEventListener("paste", (e) => {
  if (topOverlay() || state.appMode === "convert") return;
  const t = e.target;
  if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA")) return;
  const text = ((e.clipboardData && e.clipboardData.getData("text")) || "").trim();
  if (!/^https?:\/\/\S+$/i.test(text)) return;
  e.preventDefault();
  const box = $("ytUrl");
  box.value = text;
  box.focus();
  box.dispatchEvent(new InputEvent("input", { inputType: "insertFromPaste" }));
});

// ---- tell assistive tech which choice is picked --------------
function syncPressed() {
  document.querySelectorAll(".pill, .modebtn").forEach((b) => {
    const on = b.classList.contains("active") ? "true" : "false";
    if (b.getAttribute("aria-pressed") !== on) b.setAttribute("aria-pressed", on);
  });
}
document.addEventListener("click", (e) => {
  if (e.target.closest && e.target.closest(".pill, .modebtn, #trimReset, #startOver")) setTimeout(syncPressed, 0);
});

// ---- boot --------------------------------------------------
setAppModeVisuals("landing");
updateControlsVisibility();
syncPressed();
checkFfmpeg();
startAutoPoll();
// re-check for an ffmpeg update every 6 hours while the app stays open
setInterval(checkFfmpegUpdate, 6 * 60 * 60 * 1000);
// check for a new Meowverter version on launch, then every 6 hours
setTimeout(checkAppUpdate, 1200);
setInterval(checkAppUpdate, 6 * 60 * 60 * 1000);
