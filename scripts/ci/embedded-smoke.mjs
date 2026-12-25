import assert from "node:assert/strict";
import { setTimeout as sleep } from "node:timers/promises";
import { writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";

// Exercise the real WebView and public Tauri command/event bridge in the APK.
// CDP is used only in this isolated emulator; no product test backdoor exists.
const origin = "http://127.0.0.1:18765";
const endpoint = "http://127.0.0.1:9223/json/list";
const out = "evidence/android-ci";
const adb = (...args) => execFileSync("adb", args, { encoding: "utf8", timeout: 10000 });
let socket;
const pending = new Map();
const evidence = [];
let sequence = 0;

async function until(description, fn, timeoutMs = 35000) {
  const deadline = Date.now() + timeoutMs;
  let last;
  while (Date.now() < deadline) {
    try {
      last = await fn();
      if (last) return last;
    } catch (error) {
      last = error.message;
    }
    await sleep(500);
  }
  throw Error(`${description} timed out; last=${JSON.stringify(last)}`);
}
function send(method, params = {}) {
  return new Promise((resolve, reject) => {
    const id = ++sequence;
    const timer = setTimeout(() => {
      pending.delete(id);
      reject(Error(`${method}: no response`));
    }, 14000);
    pending.set(id, { resolve, reject, timer });
    socket.send(JSON.stringify({ id, method, params }));
  });
}
async function evaluate(expression) {
  const value = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
  if (value.exceptionDetails) throw Error(value.exceptionDetails.exception?.description || `${expression}: ${value.exceptionDetails.text}`);
  return value.result.value;
}
const call = (name, request = null) => evaluate(`window.__TAURI__.core.invoke(${JSON.stringify(name)}, {request: ${JSON.stringify(request)}})`);
const status = () => call("native_player_status");
const command = (op, sessionId, values = {}) => call("native_player_command", {op, sessionId, ...values});
const position = s => s.positionMs ?? s.position_ms;
function report(name, value) {
  evidence.push({name, value});
  console.log(name, JSON.stringify(value));
  return value;
}
function focused(activity) {
  const state = adb("shell", "dumpsys", "activity", "activities");
  return state.split("\n").some(line => /(?:mResumedActivity|topResumedActivity|ResumedActivity)/.test(line) && line.includes(activity));
}

try {
  const target = await until("local fixture page startup", async () => {
    const pid = adb("shell", "pidof", "com.lampa.desktop").trim();
    if (!/^\d+$/.test(pid)) return false;
    adb("forward", "tcp:9223", `localabstract:webview_devtools_remote_${pid}`);
    const response = await fetch(endpoint, {signal: AbortSignal.timeout(2500)});
    return (await response.json()).find(t => t.type === "page" && t.url.startsWith(`${origin}/`));
  }, 90000);
  const ws = new URL(target.webSocketDebuggerUrl);
  ws.hostname = "127.0.0.1";
  ws.port = "9223";
  socket = new WebSocket(ws.href);
  socket.addEventListener("message", ({data}) => {
    const message = JSON.parse(data);
    const waiter = pending.get(message.id);
    if (!waiter) return;
    clearTimeout(waiter.timer);
    pending.delete(message.id);
    if (message.error) waiter.reject(Error(JSON.stringify(message.error))); else waiter.resolve(message.result);
  });
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(Error("CDP socket did not open")), 10000);
    socket.addEventListener("open", () => {clearTimeout(timer); resolve();}, {once:true});
    socket.addEventListener("error", () => {clearTimeout(timer); reject(Error("CDP socket error"));}, {once:true});
  });
  await until("Tauri native bridge injected", () => evaluate("!!(window.__TAURI__?.core?.invoke && window.__TAURI__?.event?.listen && window.LampaNativePlayer?.__lampaNativePlayer)"));
  await evaluate(`(async () => { window.ciEvents = []; await window.__TAURI__.event.listen('native-player-event', e => { window.ciEvents.push(e.payload); }); return true; })()`);
  const caps = report("capabilities", await call("native_player_capabilities"));
  assert.equal(caps.available, true);
  assert.equal(caps.backend, "media3", "must be the embedded Media3 reference backend");
  const launched = report("launch", await call("native_player_play", {
    url: `${origin}/fixture.mp4`, title: "ARX embedded CI", mimeType: "video/mp4", startTime: 7,
    headers: {"X-Embedded-Test": "arx-ci"}, autoplay: true,
    subtitles: [{url:`${origin}/fixture.srt`, label:"CI subtitle", language:"en", mimeType:"application/x-subrip", default:true}],
  }));
  assert.match(launched.sessionId, /^android-/);
  const sessionId = launched.sessionId;
  await until("same-package LampaPlayerActivity foreground", () => focused("org.lampa.player.LampaPlayerActivity"));
  const playing = report("playing (resume offset)", await until("ready and playing from requested offset", async () => {
    const s = await status();
    return s.sessionId === sessionId && s.backend === "media3" && s.playing && position(s)>=6200 && position(s)<24000 && s.durationMs>=85000 && s;
  }, 65000));
  assert.equal(playing.title, "ARX embedded CI");
  await command("pause", sessionId);
  const paused = report("pause", await until("pause acknowledged", async () => {const s=await status();return !s.playing && s.state !== "buffering" && s;}));
  await sleep(1000);
  assert.ok(Math.abs(position(await status()) - position(paused)) < 700, "position advances while paused");
  await command("seek", sessionId, {positionMs:28500});
  report("seek", await until("seek target while paused", async()=>{const s=await status();return !s.playing && Math.abs(position(s)-28500)<1250 && s;}));
  await command("resume", sessionId);
  report("resume", await until("resume progresses after seek", async()=>{const s=await status();return s.playing && position(s)>29500 && s;}));
  // Closing through stop must return to the same Tauri Activity and issue a
  // terminal event for the old session, even though its generation changes.
  await command("stop", sessionId);
  report("stop", await until("native decoder released", async()=>{const s=await status();return s.state === "released" && s.backend === "none" && s;}));
  await until("same Lampa MainActivity resumed", () => focused(".MainActivity"));
  const events = await until("JNI callbacks returned to WebView", async()=>{
    const es=await evaluate("window.ciEvents");
    return es?.some(e=>e.sessionId===sessionId && e.type==="ready") && es.some(e=>e.sessionId===sessionId && e.type==="timeupdate" && position(e)>27000) && es.some(e=>e.sessionId===sessionId && e.type==="released") && es;
  });
  report("JNI events", events);
  console.log("PASS: Tauri WebView -> Rust JNI -> embedded Media3; real resume offset, pause/seek/resume, close, generation and callbacks");
} finally {
  if (socket) socket.close();
  await writeFile(`${out}/bridge-evidence.json`, JSON.stringify(evidence,null,2)+"\n");
}
