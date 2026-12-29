// Windows release test. Serve only a local fixture, with a fresh portable
// profile and a muted QA clip. Compare two builds with the same environment.
const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { listen } = require("./tauri-torrent-stream-live.cjs");

// Runs in the actual WebView2. Lampa supplies these registration hooks on
// the remote site. Everything from the tube through libmpv is production code.
async function exercise(url, runs, withSubtitles) {
  const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
  async function until(predicate, label) {
    const deadline = performance.now() + 15000;
    while (!predicate()) {
      if (performance.now() > deadline) throw new Error("Timeout: " + label);
      await sleep(20);
    }
  }
  let tube, panels = 0, styleReads = 0;
  window.$ = el => el;
  window.Lampa = {
    Player: { playdata: () => withSubtitles ? {
      subtitles: [{ url: location.origin + "/qa.srt", label: "QA", language: "en", default: true }]
    } : {} },
    PlayerVideo: { registerTube: value => { tube = value; } },
    PlayerPanel: { setTranslate: () => { panels++; } }
  };
  const getStyle = window.getComputedStyle;
  window.getComputedStyle = function (element, ...args) {
    if (element.className === "sibling") styleReads++;
    return getStyle.call(window, element, ...args);
  };
  await until(() => tube && window.LampaNativePlayer, "tube registration");
  const registeredAt = Date.now();
  const player = window.LampaNativePlayer;
  const samples = [];
  let events, bytes;
  const off = await __TAURI__.event.listen("native-player-event", ({ payload }) => {
    if (["tracks", "subtitle"].includes(payload.type)) {
      events++;
      bytes += new TextEncoder().encode(JSON.stringify(payload)).length;
    }
  });
  for (let i = 0; i < runs; ++i) {
    const video = tube.create(() => {});
    video.muted = true;
    video.src = url;
    events = bytes = panels = 0;
    const ready = new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error("No ready event")), 15000);
      video.addEventListener("loadeddata", () => { clearTimeout(timer); resolve(); }, { once: true });
      video.addEventListener("error", () => { clearTimeout(timer); reject(new Error(video.error.message)); }, { once: true });
    });
    const start = performance.now();
    video.load();
    await ready;
    const readyMs = performance.now() - start;
    await until(() => video.currentTime > 0.25, "advancing clock");
    const pauseAt = performance.now();
    await video.pause();
    const sample = { readyMs, pauseMs: performance.now() - pauseAt, events, bytes, panels, tracks: video.audioTracks.length };
    if (i === 0) {
      if (!video.videoWidth || !video.videoHeight || !video.audioTracks.length) throw new Error("Missing tracks");
      sample.speedMs = [];
      for (let j = 0; j < 20; j++) {
        const commandAt = performance.now();
        await player.command("speed", { speed: j % 2 ? 1 : 0.98 });
        sample.speedMs.push(performance.now() - commandAt);
      }
      const current = await __TAURI__.core.invoke("native_player_status", { request: {} });
      if (!current.paused || current.playbackRate !== 1) throw new Error("Wrong pause or speed");
      if (!current.muted) throw new Error("QA player must stay muted");
      try {
        await __TAURI__.core.invoke("native_player_command", {
          request: { sessionId: current.sessionId + "-old", action: "play", payload: {} }
        });
        throw new Error("Stale command was accepted");
      } catch (error) {
        if (!String(error).includes("ERR_STALE_SESSION")) throw error;
      }
      if (video.audioTracks.length > 1) {
        const other = video.audioTracks.findIndex(track => !track.enabled);
        const previous = video.audioTracks;
        video.audioTracks[other].enabled = true;
        await until(() => video.audioTracks !== previous && video.audioTracks[other]?.enabled, "audio switch");
        const status = await __TAURI__.core.invoke("native_player_status", { request: {} });
        if (!status.audio[other].selected) throw new Error("Wrong audio track");
      }
      if (withSubtitles) {
        await until(() => video.textTracks[0]?.mode === "showing", "external subtitles");
        await player.command("subtitle_track", { track: "off" });
        await until(() => video.textTracks[0]?.mode === "disabled", "disable subtitles");
        await player.command("subtitle_track", { track: "external:0" });
        await until(() => video.textTracks[0]?.mode === "showing", "restore subtitles");
        sample.subtitleSwitch = true;
      }
      video.currentTime = 3;
      await until(() => !video.seeking && Math.abs(video.currentTime - 3) < 0.5, "seek");
      const overlay = document.createElement("aside");
      overlay.style.cssText = "position:fixed;inset:0;opacity:0.75";
      const menu = document.createElement("aside");
      menu.style.cssText = "position:fixed;inset:0;z-index:60";
      document.body.append(overlay, menu);
      await until(() => overlay.style.visibility === "hidden", "late overlay");
      // Wait until the observer has processed the overlay's style change.
      await sleep(350);
      if (menu.style.visibility === "hidden") throw new Error("Player menu hidden");
      styleReads = 0;
      await sleep(2000);
      sample.staticStyleReads = styleReads;
      await video.play();
      await until(() => video.currentTime > 3.25, "resume");
      await player.command("stop", {});
      video.destroy();
      if (overlay.style.visibility || overlay.style.opacity !== "0.75") throw new Error("Overlay not restored");
      overlay.remove();
      menu.remove();
    } else {
      await player.command("stop", {});
      video.destroy();
    }
    samples.push(sample);
  }
  off();
  const probes = [];
  for (let i = 0; i < 10; ++i) {
    const start = performance.now();
    const capabilities = await player.capabilities();
    probes.push(performance.now() - start);
    if (!capabilities.supported || !capabilities.raw.codecs.dts.supported) throw new Error("Decoder probe failed");
  }
  const paint = performance.getEntriesByName("first-contentful-paint")[0];
  const fcpAt = paint ? performance.timeOrigin + paint.startTime : null;
  return { registeredAt, fcpAt, samples, probes };
}

async function main() {
  const exe = path.resolve(process.env.LAMPA_WINDOWS_EXE || "");
  const media = path.resolve(process.env.LAMPA_DTS_QA || "");
  const dll = path.resolve(__dirname, "../src-tauri/resources/libmpv-2.dll");
  const runs = Number(process.env.LAMPA_PERF_RUNS || 5);
  const delay = Number(process.env.LAMPA_PERF_DELAY_MS || 200);
  for (const file of [exe, media, dll]) assert.ok(fs.statSync(file).isFile(), file);
  assert.ok(Number.isInteger(runs) && runs > 0);
  assert.ok(Number.isFinite(delay) && delay >= 0);
  const tmp = fs.realpathSync(os.tmpdir());
  const scratch = fs.mkdtempSync(path.join(tmp, "lampa-player-perf-"));
  const profile = path.join(scratch, "profile");
  fs.mkdirSync(path.join(profile, "LampaData"), { recursive: true });
  const size = fs.statSync(media).size;
  const input = process.env.LAMPA_PERF_FILE === "1"
    ? JSON.stringify(pathToFileURL(media).href)
    : 'location.origin + "/clip.mkv"';
  const page = `<!doctype html><meta charset="UTF-8"><title>Lampa QA</title>
    <body style="background:#14161b;color:white"><div class="player">Lampa QA</div>
    ${'<div class="sibling"></div>'.repeat(12)}
    <script>
      const report = result => fetch("/result", { method:"POST", body:JSON.stringify(result) });
      (${exercise})(${input}, ${runs}, ${process.env.LAMPA_PERF_SUBS === "1"}).then(report, e => report({error:String(e), stack:e.stack}));
    </script>`;
  const requests = [];
  const { promise, resolve, reject } = Promise.withResolvers();
  const server = http.createServer((req, res) => {
    if (req.url === "/" && req.method === "GET") {
      requests.push(Date.now());
      res.setHeader("Content-Type", "text/html; charset=utf-8");
      setTimeout(() => res.end(page), delay);
    } else if (req.url === "/qa.srt") {
      res.writeHead(200, { "Content-Type": "application/x-subrip" });
      res.end("1\r\n00:00:00,000 --> 00:00:08,000\r\nLampa QA\r\n\r\n");
    } else if (req.url === "/clip.mkv") {
      const range = /^bytes=(\d+)-(\d*)$/.exec(req.headers.range || "");
      const start = range ? Number(range[1]) : 0;
      const end = range && range[2] ? Math.min(Number(range[2]), size - 1) : size - 1;
      if (start > end) return res.writeHead(416, { "Content-Range": "bytes */" + size }).end();
      res.writeHead(range ? 206 : 200, {
        "Content-Type": "video/x-matroska", "Content-Length": end - start + 1,
        "Accept-Ranges": "bytes",
        ...(range ? { "Content-Range": `bytes ${start}-${end}/${size}` } : {})
      });
      if (req.method === "HEAD") res.end();
      else {
        const stream = fs.createReadStream(media, { start, end });
        res.on("close", () => stream.destroy());
        stream.pipe(res);
      }
    } else if (req.url === "/result" && req.method === "POST") {
      let data = "";
      req.on("data", chunk => { data += chunk; });
      req.on("end", () => { res.end(); resolve(data); });
    } else { res.writeHead(404).end(); }
  });
  const origin = "http://127.0.0.1:" + await listen(server) + "/";
  fs.writeFileSync(path.join(profile, "LampaData/config.json"), JSON.stringify({
    lampaUrl: origin, fullscreenMode: "never", autoUpdate: false
  }));
  const started = Date.now();
  const child = spawn(exe, [], {
    cwd: path.dirname(exe), windowsHide: true, stdio: "ignore",
    env: { ...process.env, NODE_ENV: "", PORTABLE_EXECUTABLE_DIR: profile,
      WEBVIEW2_USER_DATA_FOLDER: path.join(scratch, "webview2"),
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: "--mute-audio", LAMPA_LIBMPV: dll }
  });
  child.on("error", reject);
  child.on("exit", code => reject(new Error("Early exit " + code)));
  const timer = setTimeout(() => reject(new Error("Timeout, GET count " + requests.length)), 60000 + runs * 15000);
  try {
    const { registeredAt, fcpAt, samples, probes, error, stack } = JSON.parse(await promise);
    if (error) throw new Error(error + "\n" + stack);
    assert.equal(requests.length, 2);
    console.log(JSON.stringify({ delay, requests: requests.map(t => t - started),
      fcpMs: fcpAt && fcpAt - started, registeredMs: registeredAt - started, samples, probes }));
  } finally {
    clearTimeout(timer);
    if (child.exitCode === null) child.kill();
    server.closeAllConnections();
    server.close();
    // WebView2 can briefly keep its profile locked after the shell exits.
    if (path.dirname(scratch) === tmp && fs.realpathSync(scratch) === scratch) {
      try {
        await fs.promises.rm(scratch, { recursive: true, maxRetries: 6, retryDelay: 100 });
      } catch (error) {
        console.warn("Temporary QA profile retained:", error.message);
      }
    }
  }
}

main().catch(error => { console.error(error); process.exitCode = 1; });
