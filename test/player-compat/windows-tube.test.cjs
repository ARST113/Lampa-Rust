const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const code = fs.readFileSync(path.join(__dirname, "../../src/compat/player/windows-tube.js"), "utf8");

function harness(setup) {
  const listeners = new Map(), commands = [], requests = [];
  let tube, nextId = 0;
  const document = {
    createElement: () => new EventTarget(),
    getElementById: () => true,
    querySelector: () => null,
    documentElement: { classList: { add() {}, remove() {} } }
  };
  const root = {
    __LAMPA_WINDOWS_TUBE__: true,
    document, Event, DOMException, URL, setTimeout, clearTimeout,
    setInterval: () => 1, clearInterval() {}, addEventListener() {},
    $: el => el,
    Lampa: {
      Player: { playdata: () => ({}) },
      PlayerVideo: { registerTube: value => { tube = value; } }
    },
    LampaCompatInitializer: { requestFromLampa: data => ({ ...data }) },
    LampaNativePlayer: {
      on(type, fn) {
        if (!listeners.has(type)) listeners.set(type, new Set());
        listeners.get(type).add(fn);
        return () => listeners.get(type).delete(fn);
      },
      async play(request, options) {
        requests.push(request);
        options.onSession(++nextId);
      },
      async command(action, payload) { commands.push({ action, payload }); }
    }
  };
  root.top = root;
  root.window = root;
  setup?.(root.Lampa, root);
  vm.runInNewContext(code, root);
  const create = () => tube.create(() => {});
  const emit = (type, fields = {}, id = nextId) => {
    for (const fn of listeners.get(type) || []) fn({
      sessionId: id, currentTime: 10, duration: 120, paused: false,
      seeking: false, buffering: false, state: "playing", ...fields
    });
  };
  return { create, emit, commands, requests, tube };
}

function movieCard(youtube = true) {
  const events = new Map(), playerEvents = new Map();
  const state = { opened: false, starts: 0, pauses: 0 };
  const slide = {
    is_started: true,
    pause() { state.pauses++; this.is_started = false; },
    start() { state.starts++; this.is_started = true; state.opened = false; },
    // Lampa calls toggle synchronously after sending full:complite.
    toggle() { if (this.is_started) this.start(); }
  };
  state.current = { component: "full", activity: slide };
  harness(L => {
    L.Activity = { active: () => state.current };
    L.Listener = { follow: (type, callback) => events.set(type, callback) };
    L.Player.listener = { follow: (type, callback) => playerEvents.set(type, callback) };
    L.Player.opened = () => state.opened;
    L.Player.playdata = () => ({ youtube, url: youtube ? "https://youtu.be/abcd" : "https://example.org/a.mp4" });
    L.PlayerVideo.verifyTube = () => ({ name: youtube ? "YouTube" : "mpv" });
  });
  state.finish = () => {
    events.get("full")?.({ type: "complite", link: { activity: slide } });
    slide.toggle();
  };
  state.close = () => {
    state.opened = false;
    playerEvents.get("close")?.({});
  };
  return state;
}

test("a late movie card cannot close a playing trailer and resumes on Back", () => {
  const card = movieCard();
  card.opened = true;
  card.finish();
  assert.equal(card.opened, true);
  assert.equal(card.starts, 0);
  card.close();
  card.close();
  assert.equal(card.starts, 1);
});

test("closing the trailer never reactivates a card left during playback", () => {
  const card = movieCard();
  card.opened = true;
  card.finish();
  card.current = { component: "full", activity: {} };
  card.close();
  assert.equal(card.starts, 0);
});

test("a card finishing before playback or after Back starts normally", () => {
  const card = movieCard();
  card.finish();
  card.opened = true;
  card.close();
  card.finish();
  assert.equal(card.starts, 2);
  assert.equal(card.pauses, 0);
});

test("native MPV playback does not change card focus handling", () => {
  const card = movieCard(false);
  card.opened = true;
  card.finish();
  assert.equal(card.pauses, 0);
});

test("YouTube trailers go to Lampa even when mpv registers first", () => {
  const { tube } = harness();
  const youtube = { name: "YouTube", verify: src => src.includes("youtube.com") || src.includes("youtu.be") };
  for (const url of [
    "https://www.youtube.com/watch?v=JeldQrJB4l4",
    "https://m.youtube.com/watch?v=JeldQrJB4l4&t=5",
    "https://youtube.com/embed/JeldQrJB4l4",
    "http://youtu.be/JeldQrJB4l4?feature=shared",
  ]) {
    assert.equal([tube, youtube].find(candidate => candidate.verify(url)), youtube, url);
  }
});

test("local files, proxies and direct streams still use mpv", () => {
  const { tube } = harness();
  for (const url of [
    "file:///C:/movies/youtube.com.mkv",
    "http://127.0.0.1:8090/watch?source=https://youtu.be/video",
    "https://youtube.com.example.org/video.mpd",
    "https://example.org/youtube.com/master.m3u8",
    "https://rr1.googlevideo.com/videoplayback?id=abc",
    "https://example.org/movie.mp4",
  ]) assert.equal(tube.verify(url), true, url);
  for (const url of ["magnet:?xt=abc", "blob:https://example.org/test", ""]) {
    assert.equal(tube.verify(url), false, url);
  }
});

const flush = () => new Promise(resolve => setImmediate(resolve));
function start(h) {
  const v = h.create();
  v.src = "http://example.test/movie.mp4";
  v.load();
  h.emit("ready");
  return v;
}

test("Watch Together receives one pause/play event per action, even with native echoes", async () => {
  const h = harness(), v = start(h), events = [];
  try {
    for (const type of ["pause", "play", "playing", "waiting"]) v.addEventListener(type, () => events.push(type));
    await v.pause();
    h.emit("timeupdate");
    assert.equal(v.paused, true);
    h.emit("timeupdate", { paused: true, state: "paused" });
    await v.play();
    h.emit("timeupdate", { paused: true, state: "paused" });
    h.emit("timeupdate");
    assert.deepEqual(events.filter(x => x === "pause" || x === "play"), ["pause", "play"]);
    assert.deepEqual(h.commands.map(x => x.action), ["pause", "play"]);
  } finally { v.destroy(); }
});

test("Watch Together receives seek target immediately and stale position cannot undo it", async () => {
  const h = harness(), v = start(h), events = [];
  try {
    v.addEventListener("seeking", () => events.push(["seeking", v.currentTime]));
    v.addEventListener("seeked", () => events.push(["seeked", v.currentTime]));
    v.currentTime = 50;
    assert.equal(v.readyState, 2);
    h.emit("timeupdate", { currentTime: 10 });
    assert.equal(v.currentTime, 50);
    await flush();
    h.emit("timeupdate", { currentTime: 10, seeking: true });
    h.emit("timeupdate", { currentTime: 50, seeking: false });
    assert.deepEqual(events, [["seeking", 50], ["seeked", 50]]);
    assert.equal(v.readyState, 4);
  } finally { v.destroy(); }
});

test("rate correction emits ratechange once per distinct speed", async () => {
  const h = harness(), v = start(h), rates = [];
  try {
    v.addEventListener("ratechange", () => rates.push(v.playbackRate));
    v.playbackRate = 0.98;
    v.playbackRate = 0.98;
    v.playbackRate = 1;
    v.playbackRate = Infinity;
    await flush();
    assert.deepEqual(rates, [0.98, 1]);
    assert.deepEqual(h.commands.map(x => x.payload.speed), [0.98, 1]);
  } finally { v.destroy(); }
});

test("buffering does not emit pause or play and recovery emits playing", () => {
  const h = harness(), v = start(h), events = [];
  try {
    for (const type of ["pause", "play", "waiting", "playing"]) v.addEventListener(type, () => events.push(type));
    h.emit("timeupdate", { buffering: true, state: "buffering" });
    assert.equal(v.readyState, 2);
    h.emit("timeupdate");
    assert.deepEqual(events, ["waiting", "playing"]);
  } finally { v.destroy(); }
});

test("only changes in valid ranges or cache counters trigger progress", () => {
  const h = harness(), video = start(h);
  let count = 0;
  video.addEventListener("progress", () => { count++; });
  try {
    h.emit("timeupdate", { bufferedRanges: [[0, 3], [6, 9]], cacheBytes: 10 });
    const old = video.buffered;
    h.emit("timeupdate", { bufferedRanges: [[0, 3], [4, 4], null, [6, 9]] });
    h.emit("timeupdate");
    assert.equal(count, 1);
    h.emit("timeupdate", { bufferedRanges: [[0, 3], [6, 10]] });
    assert.equal(old.end(1), 9);
    assert.equal(video.buffered.end(1), 10);
    h.emit("timeupdate", { cacheBytes: 20 });
    h.emit("timeupdate", { cacheBufferingState: 100 });
    h.emit("timeupdate", { bufferedRanges: [] });
    assert.equal(count, 5);
    assert.equal(video.buffered.length, 0);
  } finally { video.destroy(); }
});

test("stable player layers need no periodic scans and detach on close", () => {
  let changes, resized, scheduled, reads = 0, polls = 0;
  const watched = new Set(), resize = new Set();
  const h = harness((_, root) => {
    const player = {};
    const panel = { contains: () => false, getBoundingClientRect: () => ({ width: 10, height: 10 }) };
    root.document.body = { children: [player, panel], contains: el => el === player };
    root.document.querySelector = () => player;
    root.innerWidth = root.innerHeight = 100;
    root.getComputedStyle = () => { reads++; return {}; };
    root.MutationObserver = class {
      constructor(fn) { changes = fn; }
      observe(el) { watched.add(el); }
      disconnect() { watched.clear(); }
    };
    root.ResizeObserver = class {
      constructor(fn) { resized = fn; }
      observe(el) { resize.add(el); }
      unobserve(el) { resize.delete(el); }
      disconnect() { resize.clear(); }
    };
    root.setTimeout = fn => { assert.ok(!scheduled); scheduled = fn; return 42; };
    root.clearTimeout = id => { if (id === 42) scheduled = null; };
    root.removeEventListener = () => {};
    root.setInterval = (_, delay) => { if (delay === 250) polls++; return 1; };
  });
  const video = start(h);
  try {
    assert.equal(polls, 0);
    assert.equal(watched.size, 2);
    assert.equal(resize.size, 1);
    const before = reads;
    changes(); resized();
    const run = scheduled;
    scheduled = null;
    run();
    assert.equal(reads, before + 1);
    changes();
  } finally { video.destroy(); }
  assert.equal(watched.size, 0);
  assert.equal(resize.size, 0);
  assert.equal(scheduled, null);
});

test("paused startup and old-session events are isolated", () => {
  const h = harness(), old = start(h), v = h.create(), events = [];
  try {
    v.src = "http://example.test/other.mp4";
    v.pause();
    v.addEventListener("playing", () => events.push("playing"));
    v.load();
    assert.equal(h.requests[1].autoplay, false);
    h.emit("ready", {}, 1);
    assert.equal(v.readyState, 0);
    h.emit("ready", { paused: true, state: "paused" });
    assert.equal(v.paused, true);
    assert.equal(v.readyState, 4);
    assert.deepEqual(events, []);
  } finally { old.destroy(); v.destroy(); }
});
