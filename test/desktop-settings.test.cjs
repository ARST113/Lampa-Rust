const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const source = fs.readFileSync(path.join(__dirname, "../src/compat/desktop-settings.js"), "utf8");

function fixture(hostname = "example.test", windows = false, options = {}) {
  const values = new Map([["player", "vlc"], ["player_iptv", "mpv"], ["player_torrent", "other"], ["history", "keep"]]);
  if (options.saved != null) values.set("lampa_rust_quick_start", options.saved);
  class Request {
    open(...args) { this.args = args; return "opened"; }
  }
  const originalOpen = Request.prototype.open;
  const calls = [];
  const components = [];
  const params = [];
  const events = {};
  const styles = new Map();
  const storage = {
    get: (name) => values.get(name),
    set(name, value) { values.set(name, value); events.change?.({ name }); },
    listener: { follow(name, callback) { events[name] = callback; } },
  };
  const window = {
    __LAMPA_WINDOWS_TUBE__: windows,
    electronAPI: { store: { ...storage, get: async name => values.get(name) } },
    location: { protocol: "https:", hostname, href: "https://" + hostname + "/" },
    localStorage: {
      getItem: name => values.get(name) ?? null,
      setItem: (name, value) => values.set(name, value),
    },
    XMLHttpRequest: Request,
    app_init_defaults: { device_name: "preserved", player: "other" },
    document: {
      getElementById: (id) => styles.get(id),
      createElement: () => ({}),
      head: { appendChild: (element) => styles.set(element.id, element) },
    },
    addEventListener(name, callback) { events[name] = callback; },
    __TAURI__: { core: { invoke: async (name) => calls.push(name) } },
    Lampa: {
      Manifest: { cub_mirrors: ["cub.example", "mirror.example"] },
      SettingsApi: { addComponent: (component) => components.push(component), addParam: (param) => params.push(param) },
      Params: { values: {}, select(name, options) { this.values[name] = options; } },
      Storage: storage,
      Listener: { follow(name, callback) { events[name] = callback; } },
      Settings: { listener: { follow(name, callback) { events[name] = callback; } } },
    },
  };
  window.top = options.frame ? {} : window;
  if (options.blocked) Object.defineProperty(window, "localStorage", { get() { throw new Error("blocked"); } });
  vm.runInNewContext(source, { window, URL });
  return { window, values, calls, components, params, events, styles, originalOpen };
}

test("desktop settings keep the profile and migrate every playback category to the built-in player", () => {
  const f = fixture();
  for (const key of ["player", "player_iptv", "player_torrent"]) {
    assert.equal(f.values.get(key), "inner");
    assert.equal(f.window.app_init_defaults[key], "inner");
    assert.deepEqual(Object.keys(f.window.Lampa.Params.values[key]), ["inner"]);
    f.window.Lampa.Storage.set(key, "other");
    assert.equal(f.values.get(key), "inner");
  }
  assert.equal(f.values.get("history"), "keep");
  assert.equal(f.window.app_init_defaults.device_name, "preserved");
  f.window.Lampa.Params.values.player = { inner: "Inner", vlc: "VLC" };
  f.events.open({ name: "player" });
  assert.deepEqual(Object.keys(f.window.Lampa.Params.values.player), ["inner"]);
});

test("address setting and keyboard shortcut open the local native editor, never change the address directly", async () => {
  const f = fixture();
  assert.equal(f.components.length, 1);
  assert.equal(f.params[0].component, f.components[0].component);
  await f.params[0].onChange();
  let prevented = false;
  f.events.keydown({ ctrlKey: true, shiftKey: true, code: "KeyL", preventDefault() { prevented = true; } });
  assert.equal(prevented, true);
  assert.deepEqual(f.calls, ["app_open_address_editor", "app_open_address_editor"]);
});

test("local recovery document stays independent of the remote desktop settings plugin", () => {
  const f = fixture("tauri.localhost");
  assert.equal(f.values.get("player"), "vlc");
  assert.equal(f.components.length, 0);
});

test("Rust update controls persist the opt-out and dispatch manual checks", async () => {
  const { window, values, params } = fixture("example.test", true);
  const notices = [];
  window.Lampa.Noty = { show: message => notices.push(message) };
  window.electronAPI.checkAppUpdates = async () => ({ message: "checked" });
  const button = name => params.find(p => p.param.name === name);
  const toggle = button("tauri_auto_update");
  let label;
  toggle.onRender({ find: () => ({ text: text => { label = text; } }) });
  await toggle.onChange();
  assert.equal(values.get("autoUpdate"), false);
  assert.equal(label, "Выключено");
  await button("tauri_check_updates").onChange();
  assert.equal(notices.at(-1), "checked");
  assert.equal(values.get("autoUpdate"), false);
  await toggle.onChange();
  assert.equal(values.get("autoUpdate"), true);
});

test("quick start gives the Lampa mirror an empty preroll list and preserves the XHR contract", () => {
  for (const host of ["lampa.mx", "cf.lampa.mx"]) {
    const { window } = fixture(host, true);
    const xhr = new window.XMLHttpRequest();
    assert.equal(xhr.open("GET", "https://cub.example/api/ad/get/preroll"), "opened");
    const empty = xhr.args[1];
    assert.ok(empty.startsWith("data:application/json,"));
    assert.deepEqual(JSON.parse(decodeURIComponent(empty.split(",")[1])), { ad: [] });
    assert.deepEqual(xhr.args, ["GET", empty]);
    xhr.open("get", "//mirror.example/api/ad/get/preroll?cache=off", true, null, null);
    assert.deepEqual(xhr.args, ["get", empty, true, null, null]);
    window.Lampa.Manifest.cub_mirrors = ["new.example"];
    xhr.open("GET", "http://new.example/api/ad/get/preroll");
    assert.equal(xhr.args[1], empty);
  }
});

test("quick start leaves banners, playback, unrelated services and non-GET requests alone", () => {
  const { window } = fixture("lampa.mx", true);
  const xhr = new window.XMLHttpRequest();
  const list = "https://cub.example/api/ad/get/preroll";
  for (const args of [
    ["GET", "https://cub.example/api/ad/get/banner"],
    ["GET", "https://cub.example/media.mkv?u=/api/ad/get/preroll", false],
    ["GET", "https://cub.example.evil.test/api/ad/get/preroll"],
    ["GET", "https://user@cub.example/api/ad/get/preroll"],
    ["GET", "https://cub.example:8443/api/ad/get/preroll"],
    ["GET", "https://plugin.example/api/ad/get/preroll"],
    ["GET", "https://cub.example/api/ad/get/preroll/extra"],
    ["GET", "file:///api/ad/get/preroll"],
    ["GET", "http://[/api/ad/get/preroll"],
    ["GET", "https://plugin.example/vast.xml"],
    ["POST", list, true], ["HEAD", list], ["GET", new URL(list)],
  ]) {
    xhr.open(...args);
    assert.deepEqual(xhr.args, args);
  }
  delete window.Lampa.Manifest;
  xhr.open("GET", list);
  assert.equal(xhr.args[1], list);
});

test("only Windows main frames on supported sites or opted-in custom sites enable quick start", () => {
  for (const f of [
    fixture("lampa.mx", false), fixture("lampa.mx", true, { frame: true }),
    fixture("lampa.mx", true, { saved: "false" }), fixture("lampa.mx", true, { blocked: true }),
    fixture("tauri.localhost", true, { saved: "true" }), fixture("custom.test", true),
  ]) assert.equal(f.window.XMLHttpRequest.prototype.open, f.originalOpen);
  const custom = fixture("custom.test", true, { saved: "true" });
  assert.notEqual(custom.window.XMLHttpRequest.prototype.open, custom.originalOpen);
});

test("quick start button saves the site preference for the next load without touching playback settings", () => {
  const f = fixture("lampa.mx", true);
  const messages = [];
  f.window.Lampa.Noty = { show: message => messages.push(message) };
  const button = f.params.find(p => p.param.name === "tauri_quick_start");
  let label;
  button.onRender({ find: () => ({ text: value => { label = value; } }) });
  assert.match(label, /Включено/);
  button.onChange();
  assert.equal(f.values.get("lampa_rust_quick_start"), "false");
  assert.match(label, /Выключено/);
  assert.match(messages.at(-1), /перезапуска/);
  button.onChange();
  assert.equal(f.values.get("lampa_rust_quick_start"), "true");
  assert.equal(f.values.get("player"), "inner");
  assert.equal(f.values.get("history"), "keep");
});
