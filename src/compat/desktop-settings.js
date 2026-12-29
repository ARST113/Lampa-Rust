(function (root) {
  "use strict";

  // This script is injected only by the desktop Tauri shell.
  if (!/^https?:$/.test(root.location.protocol) || root.location.hostname === "tauri.localhost") return;
  const keys = ["player", "player_iptv", "player_torrent"];
  const defaults = root.app_init_defaults || (root.app_init_defaults = {});
  for (const key of keys) {
    defaults[key] = "inner";
    try { root.localStorage.setItem(key, "inner"); } catch { /* unavailable storage */ }
  }

  // The web client loads its preroll list during startup, before the first
  // Player.create. Keep this preference local to the current Lampa site.
  const quickStartKey = "lampa_rust_quick_start";
  function quickStartEnabled() {
    try {
      const saved = root.localStorage.getItem(quickStartKey);
      if (saved != null) return saved === "true";
      return ["lampa.mx", "cf.lampa.mx"].includes(root.location.hostname);
    } catch { return false; }
  }

  function isPrerollList(url) {
    try {
      const target = new URL(url, root.location.href);
      const mirrors = root.Lampa?.Manifest?.cub_mirrors;
      return (target.protocol === "https:" || target.protocol === "http:") &&
        !target.username && !target.password && target.pathname === "/api/ad/get/preroll" &&
        Array.isArray(mirrors) && mirrors.includes(target.host);
    } catch { return false; }
  }

  if (root.__LAMPA_WINDOWS_TUBE__ && root.top === root && quickStartEnabled()) {
    const xhr = root.XMLHttpRequest?.prototype;
    const open = xhr?.open;
    if (typeof open === "function") {
      // Use the browser's normal XHR events for an empty local list. Leave
      // banners, plugin-supplied VAST URLs and all media requests untouched.
      const emptyList = "data:application/json," + encodeURIComponent('{"ad":[]}');
      xhr.open = function (method, url) {
        if (typeof url === "string" && url.includes("/api/ad/get/preroll") &&
            typeof method === "string" && method.toUpperCase() === "GET" && isPrerollList(url)) {
          arguments[1] = emptyList;
        }
        return open.apply(this, arguments);
      };
    }
  }

  function openAddress() {
    return root.__TAURI__.core.invoke("app_open_address_editor").catch((error) => {
      root.Lampa?.Noty?.show?.(String(error?.message || error));
    });
  }

  // Keep the address editor accessible without a native menu, including fullscreen.
  root.addEventListener("keydown", (event) => {
    if (event.ctrlKey && event.shiftKey && event.code === "KeyL" && !event.repeat) {
      event.preventDefault();
      void openAddress();
    }
  }, true);

  function styleLegacySettings() {
    if (root.document.getElementById("tauri-native-settings-style")) return;
    const style = root.document.createElement("style");
    style.id = "tauri-native-settings-style";
    style.textContent = `[data-name="player_find"], [data-name="player_nw_path"],
      [data-name="player_nw"], [data-name="infuse_launch_mode"],
      [data-name="app_settings_lampaUrl"] { display: none !important; }`;
    (root.document.head || root.document.documentElement).appendChild(style);
  }

  function enforceNative(L) {
    const label = "Встроенный плеер Lampa (MPV)";
    for (const key of keys) {
      const current = L.Params.values?.[key];
      if (!current || Object.keys(current).length !== 1 || current.inner !== label) {
        L.Params.select(key, { inner: label }, "inner");
      }
      if (L.Storage.get(key) !== "inner") L.Storage.set(key, "inner");
    }
  }

  let installed = false;
  function install() {
    const L = root.Lampa;
    if (!L?.SettingsApi?.addComponent || !L.SettingsApi.addParam ||
        !L.Params?.select || !L.Storage || !L.Listener?.follow) return false;
    if (installed) return true;
    installed = true;
    styleLegacySettings();
    enforceNative(L);
    L.SettingsApi.addComponent({
      component: "tauri_desktop_app",
      name: "Приложение Lampa",
      icon: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="13" rx="2" fill="none" stroke="currentColor" stroke-width="2"/><path d="M8 21h8m-4-4v4" fill="none" stroke="currentColor" stroke-width="2"/></svg>',
      before: "account",
    });
    L.SettingsApi.addParam({
      component: "tauri_desktop_app",
      param: { name: "tauri_lampa_address", type: "button" },
      field: { name: "Адрес сервера Lampa", description: "Изменить адрес веб-интерфейса Lampa / Lampac" },
      onChange: openAddress,
      onRender(element) {
        root.electronAPI.store.get("lampaUrl").then((url) => {
          if (typeof url === "string") element.find(".settings-param__descr").text(url);
        }).catch(() => {});
      },
    });
    if (root.__LAMPA_WINDOWS_TUBE__) {
      const api = root.electronAPI;
      const notify = message => L.Noty?.show?.(message);
      let quickLabel;
      const showQuickStart = () => quickLabel?.text(quickStartEnabled()
        ? "Включено · без рекламной заставки Lampa перед видео"
        : "Выключено · обычный запуск Lampa");
      L.SettingsApi.addParam({
        component: "tauri_desktop_app",
        param: { name: "tauri_quick_start", type: "button" },
        field: { name: "Быстрый старт видео", description: "Действует для текущего сайта после перезапуска" },
        onRender(element) {
          quickLabel = element.find(".settings-param__descr");
          showQuickStart();
        },
        onChange() {
          try {
            root.localStorage.setItem(quickStartKey, String(!quickStartEnabled()));
            showQuickStart();
            notify("Изменение вступит в силу после перезапуска Lampa");
          } catch { notify("Не удалось сохранить настройку"); }
        },
      });
      let checking = false;
      let autoLabel;
      let changing = false;
      const showAuto = enabled => autoLabel?.text(enabled ? "Включено · при запуске" : "Выключено");
      L.SettingsApi.addParam({
        component: "tauri_desktop_app",
        param: { name: "tauri_auto_update", type: "button" },
        field: { name: "Автообновление Lampa Rust", description: "Проверять при запуске" },
        onRender(element) {
          autoLabel = element.find(".settings-param__descr");
          api.store.get("autoUpdate").then(value => showAuto(value !== false)).catch(() => {});
        },
        async onChange() {
          if (changing) return;
          changing = true;
          try {
            const enabled = (await api.store.get("autoUpdate")) === false;
            await api.store.set("autoUpdate", enabled);
            showAuto(enabled);
          } catch { notify("Не удалось сохранить настройку"); }
          finally { changing = false; }
        },
      });
      L.SettingsApi.addParam({
        component: "tauri_desktop_app",
        param: { name: "tauri_check_updates", type: "button" },
        field: { name: "Проверить обновления", description: "Скачать и установить новую версию при наличии" },
        onRender(element) {
          api.getAppVersion().then(version => element.find(".settings-param__descr")
            .text("Установлена " + version + " · скачать и установить новую версию при наличии")).catch(() => {});
        },
        async onChange() {
          if (checking) return;
          checking = true;
          notify("Проверяем обновления Lampa Rust…");
          try { notify((await api.checkAppUpdates()).message); }
          catch { notify("Не удалось проверить обновления"); }
          finally { checking = false; }
        },
      });
    }
    L.Listener.follow("app", (event) => {
      if (event.type === "ready") enforceNative(L);
    });
    L.Settings?.listener?.follow?.("open", () => enforceNative(L));
    L.Settings?.listener?.follow?.("component", () => enforceNative(L));
    L.Storage.listener?.follow?.("change", (event) => {
      if (keys.includes(event.name) && L.Storage.get(event.name) !== "inner") {
        L.Storage.set(event.name, "inner");
      }
    });
    return true;
  }

  function waitForLampa() {
    if (install()) return;
    if (Date.now() < deadline) root.setTimeout(waitForLampa, 100);
  }
  const deadline = Date.now() + 60000;
  waitForLampa();
})(window);
