(function (root) {
  "use strict";

  if (
    root.LampaCompatInitializer &&
    root.LampaCompatInitializer.__lampaCompatInit
  ) {
    return;
  }
  if (!root.LampaPlayerCompat) {
    throw new Error("LampaPlayerCompat contract must be loaded first");
  }

  var C = root.LampaPlayerCompat;
  var configured = C.isObject(root.LampaPlayerCompatOptions)
    ? root.LampaPlayerCompatOptions
    : {};
  var pollInterval =
    C.finiteNumber(configured.pollInterval) > 0
      ? Number(configured.pollInterval)
      : 50;
  var initTimeout =
    C.finiteNumber(configured.initTimeout) > 0
      ? Number(configured.initTimeout)
      : 30000;
  var resumeInterval =
    C.finiteNumber(configured.resumeInterval) > 0
      ? Number(configured.resumeInterval)
      : 5000;
  var deadline = Date.now() + initTimeout;
  var initialized = false;
  var disposed = false;
  var pollTimer = null;
  var guardedPlayer = null;
  var guardedPlay = null;
  var unsubscribeCreate = null;
  var nativeUnsubscribers = [];
  var contexts = new Map();

  function readStorage(key) {
    try {
      return root.localStorage ? root.localStorage.getItem(key) : null;
    } catch {
      return null;
    }
  }

  function writeDefault(key, value) {
    try {
      if (!root.localStorage || root.localStorage.getItem(key) !== null) return;
      root.localStorage.setItem(key, String(value));
    } catch {
      // Storage can be disabled or full. The in-memory defaults still apply.
    }
  }

  function playerSelection(value) {
    if (value === "innner" || value === "inner") return "inner";
    if (value === "other") return "other";
    return null;
  }

  function detectDeviceName() {
    var navigator = root.navigator || {};
    if (
      navigator.userAgentData &&
      typeof navigator.userAgentData.platform === "string" &&
      navigator.userAgentData.platform
    ) {
      return navigator.userAgentData.platform;
    }
    if (typeof navigator.platform === "string" && navigator.platform) {
      return navigator.platform;
    }
    if (/android/i.test(navigator.userAgent || "")) return "Android";
    return "Tauri";
  }

  function applyDefaults() {
    var existing = C.isObject(root.app_init_defaults)
      ? root.app_init_defaults
      : {};
    var storedDevice = readStorage("device_name");
    var storedPlayer =
      playerSelection(readStorage("player_torrent")) ||
      playerSelection(readStorage("player_innner"));
    var requestedPlayer = playerSelection(
      configured.playerTorrent !== undefined
        ? configured.playerTorrent
        : configured.player_torrent,
    );
    var selectedPlayer =
      requestedPlayer ||
      playerSelection(existing.player_torrent) ||
      playerSelection(existing.player_innner) ||
      storedPlayer ||
      "inner";
    var deviceName =
      existing.device_name ||
      configured.deviceName ||
      storedDevice ||
      detectDeviceName();

    if (!existing.platform) existing.platform = configured.platform || "tauri";
    if (!existing.device_name) existing.device_name = deviceName;
    if (!playerSelection(existing.player_torrent)) {
      existing.player_torrent = selectedPlayer;
    }
    root.app_init_defaults = existing;

    writeDefault("platform", existing.platform);
    writeDefault("device_name", existing.device_name);
    writeDefault("player_torrent", selectedPlayer);
    return Object.assign({}, existing);
  }

  var defaults = applyDefaults();

  function reportError(error, phase) {
    var normalized = C.toError(error, "ERR_LAMPA_COMPAT");
    C.dispatchCustomEvent("lampa-compat-error", {
      phase: phase || "init",
      code: normalized.code,
      message: normalized.message,
    });
    if (root.console && typeof root.console.warn === "function") {
      root.console.warn("Lampa compatibility:", normalized.message);
    }
  }

  function lampaReady() {
    return Boolean(
      root.Lampa && root.Lampa.Player && root.Lampa.Player.listener,
    );
  }

  function currentOrigin() {
    var location = root.location;
    if (!location) return "";
    if (
      typeof location.origin === "string" &&
      location.origin &&
      location.origin !== "null"
    ) {
      return location.origin;
    }
    if (typeof location.protocol !== "string" || !location.protocol) return "";
    var host = location.host || location.hostname;
    return host ? location.protocol + "//" + host : "";
  }

  function urlOrigin(value) {
    var match = /^([a-z][a-z0-9+.-]*:\/\/[^/?#]+)/i.exec(
      typeof value === "string" ? value.trim() : "",
    );
    return match ? match[1].toLowerCase() : "";
  }

  function configuredTorrServer() {
    try {
      var storage = root.Lampa && root.Lampa.Storage;
      if (
        !storage ||
        typeof storage.field !== "function" ||
        typeof storage.get !== "function"
      ) {
        return null;
      }
      return storage.get(
        storage.field("torrserver_use_link") === "two"
          ? "torrserver_url_two"
          : "torrserver_url",
      );
    } catch {
      return null;
    }
  }

  function torrServerAuthorization(url) {
    try {
      var storage = root.Lampa && root.Lampa.Storage;
      if (
        !storage ||
        typeof storage.field !== "function" ||
        typeof storage.get !== "function" ||
        !storage.field("torrserver_auth")
      ) {
        return null;
      }
      var server = configuredTorrServer();
      if (!server || urlOrigin(url) !== urlOrigin(server)) return null;
      var login = storage.get("torrserver_login");
      var password =
        typeof storage.value === "function"
          ? storage.value("torrserver_password")
          : storage.get("torrserver_password");
      if (
        login === undefined ||
        login === null ||
        password === undefined ||
        password === null
      ) {
        return null;
      }
      var bytes = new root.TextEncoder().encode(
        String(login) + ":" + String(password),
      );
      var binary = "";
      for (var i = 0; i < bytes.length; i++) {
        binary += String.fromCharCode(bytes[i]);
      }
      return "Basic " + root.btoa(binary);
    } catch {
      return null;
    }
  }

  function torrServerPlaybackUrl(url) {
    var server = configuredTorrServer();
    if (
      typeof url !== "string" ||
      !server ||
      urlOrigin(url) !== urlOrigin(server)
    ) {
      return url;
    }
    return url.replace(/([?&])preload(?=&|$)/i, "$1play");
  }

  function requestHeaders(headers, url) {
    var normalized = C.normalizeHeaders(headers);
    var names = Object.keys(normalized);
    function hasHeader(name) {
      return names.some(function (entry) {
        return entry.toLowerCase() === name.toLowerCase();
      });
    }
    var authorization = torrServerAuthorization(url);
    if (!hasHeader("Authorization") && authorization) {
      normalized.Authorization = authorization;
    }
    var userAgent = root.navigator && root.navigator.userAgent;
    if (
      !hasHeader("User-Agent") &&
      typeof userAgent === "string" &&
      userAgent
    ) {
      normalized["User-Agent"] = userAgent;
    }
    var referer = currentOrigin();
    if (!hasHeader("Referer") && referer) normalized.Referer = referer;
    return normalized;
  }

  function requestFromLampa(data) {
    if (!C.isObject(data)) {
      throw new C.PlayerError("ERR_PLAY_REQUEST", "play expects an object");
    }
    var movie = C.isObject(data.card)
      ? data.card
      : C.isObject(data.movie)
        ? data.movie
        : {};
    var timelineTime =
      data.timeline && C.isObject(data.timeline)
        ? C.finiteNumber(data.timeline.time)
        : null;
    var position = C.finiteNumber(data.position);
    var playbackUrl = torrServerPlaybackUrl(data.url);
    return C.normalizePlayRequest({
      url: playbackUrl,
      title: data.title || movie.title || movie.name || "",
      startTime:
        timelineTime !== null && timelineTime >= 0
          ? timelineTime
          : position !== null && position >= 0
            ? position
            : 0,
      headers: requestHeaders(data.headers, playbackUrl),
      subtitles: data.subtitles,
      mode: data.mode,
    });
  }

  function notifyPlaybackError(error) {
    if (
      !root.Lampa ||
      !root.Lampa.Noty ||
      typeof root.Lampa.Noty.show !== "function"
    ) {
      return;
    }
    root.Lampa.Noty.show(C.toError(error).message, "error", 5000);
  }

  function showPlaybackError(error, phase) {
    var normalized = C.toError(error);
    reportError(normalized, phase || "player-create");
    notifyPlaybackError(normalized);
  }

  function rejectPlayback(error, phase) {
    var normalized = C.toError(error);
    showPlaybackError(normalized, phase);
    return Promise.reject(normalized);
  }

  function startNative(request, data) {
    if (disposed) {
      return rejectPlayback(
        new C.PlayerError(
          "ERR_LAMPA_COMPAT_DISPOSED",
          "Lampa compatibility has been disposed",
        ),
        "player-play",
      );
    }
    var player = root.LampaNativePlayer;
    if (!player || typeof player.play !== "function") {
      return rejectPlayback(
        new C.PlayerError(
          "ERR_NATIVE_PLAYER_MISSING",
          "LampaNativePlayer is unavailable",
        ),
        "player-play",
      );
    }
    var context = {
      data: data,
      card: data.card || data.movie || null,
      movie: data.card || data.movie || null,
      url: request.url,
      title: request.title,
      position: request.startTime,
      duration: null,
      sessionId: null,
      lastResumeEvent: 0,
    };
    var pending;
    try {
      pending = player.play(request, {
        data: data,
        onSession: function (sessionId) {
          if (disposed) return;
          context.sessionId = sessionId;
          contexts.set(sessionId, context);
          if (contexts.size > 20) {
            contexts.delete(contexts.keys().next().value);
          }
        },
        onStop: onNativeStopped,
      });
    } catch (error) {
      return rejectPlayback(error, "player-play");
    }
    return Promise.resolve(pending).catch(function (error) {
      if (!disposed && !context.finished) notifyPlaybackError(error);
      throw error;
    });
  }

  function onCreate(event) {
    if (!event) return;
    var canAbort = typeof event.abort === "function";
    if (canAbort) {
      try {
        // Abort before validation or any asynchronous native work. Lampa checks
        // this flag before its original HTML5 implementation can create video.
        event.abort();
      } catch (error) {
        showPlaybackError(error, "player-create-abort");
        return;
      }
    }

    var request;
    try {
      request = requestFromLampa(event.data);
    } catch (error) {
      showPlaybackError(error, "player-create");
      return;
    }
    if (!canAbort) {
      showPlaybackError(
        new C.PlayerError(
          "ERR_PLAYER_ABORT_UNAVAILABLE",
          "Lampa.Player.create did not provide an abort callback",
        ),
        "player-create",
      );
      return;
    }
    if (disposed) {
      showPlaybackError(
        new C.PlayerError(
          "ERR_LAMPA_COMPAT_DISPOSED",
          "Lampa compatibility has been disposed",
        ),
        "player-create",
      );
      return;
    }
    startNative(request, event.data).catch(function () {
      // The native player and Noty have already reported the failure.
    });
  }

  function guardedLampaPlay(data) {
    var request;
    try {
      request = requestFromLampa(data);
    } catch (error) {
      return rejectPlayback(error, "player-play");
    }
    return startNative(request, data);
  }

  function contextFor(detail) {
    return detail && contexts.get(detail.sessionId);
  }

  function resumePayload(context, detail, type, extra) {
    var payload = Object.assign(
      {
        type: type,
        card: context && context.card,
        movie: context && context.movie,
        data: context && context.data,
        url: (context && context.url) || (detail && detail.url),
        title: (context && context.title) || (detail && detail.title),
        position:
          detail && C.finiteNumber(detail.currentTime) !== null
            ? Number(detail.currentTime)
            : context && context.position,
        duration:
          detail && C.finiteNumber(detail.duration) !== null
            ? Number(detail.duration)
            : context && context.duration,
        sessionId: detail && detail.sessionId,
        backend: detail && detail.backend,
      },
      extra || {},
    );
    if (context) {
      context.position = payload.position;
      context.duration = payload.duration;
      if (payload.sessionId) context.sessionId = payload.sessionId;
    }
    return payload;
  }

  function sendResume(context, detail, type, extra) {
    var payload = resumePayload(context, detail, type, extra);
    C.sendLampa(root.Lampa.Listener, "card", payload);
    C.dispatchCustomEvent("lampa-card-resume", payload);
    return payload;
  }

  function onNativeReady(detail) {
    var context = contextFor(detail);
    if (context) sendResume(context, detail, "resume", { status: "ready" });
  }

  function onNativeTimeupdate(detail) {
    var context = contextFor(detail);
    var now = Date.now();
    if (!context) return;
    context.position =
      C.finiteNumber(detail.currentTime) !== null
        ? Number(detail.currentTime)
        : context.position;
    context.duration =
      C.finiteNumber(detail.duration) !== null
        ? Number(detail.duration)
        : context.duration;
    if (now - context.lastResumeEvent < resumeInterval) return;
    context.lastResumeEvent = now;
    sendResume(context, detail, "resume:update");
  }

  function onNativeEnded(detail) {
    finishContext(detail, { reason: "ended" });
  }

  function finishContext(detail, extra) {
    var context = contextFor(detail);
    if (!context) return;
    contexts.delete(detail.sessionId);
    context.finished = true;
    sendResume(context, detail, "resume:end", extra);
  }

  function onNativeStopped(detail) {
    finishContext(detail, { reason: "stopped" });
  }

  function onNativeError(detail) {
    var context = contextFor(detail);
    if (!context) return;
    if (detail.fatal === false) return;
    finishContext(detail, {
      reason: "error",
      code: detail.code,
      message: detail.message,
    });
    notifyPlaybackError(detail.error || detail.message);
  }

  function installGuard() {
    var lampaPlayer = root.Lampa && root.Lampa.Player;
    if (!lampaPlayer || !lampaPlayer.listener) return false;
    if (guardedPlayer !== lampaPlayer) {
      if (unsubscribeCreate) unsubscribeCreate();
      guardedPlayer = lampaPlayer;
      guardedPlay = null;
      unsubscribeCreate = C.subscribe(lampaPlayer.listener, "create", onCreate);
    }
    if (
      typeof lampaPlayer.play === "function" &&
      lampaPlayer.play !== guardedPlay
    ) {
      guardedPlay = guardedLampaPlay;
      lampaPlayer.play = guardedPlay;
    }
    return true;
  }

  function install() {
    if (initialized || disposed || !lampaReady()) return false;
    installGuard();
    var player = root.LampaNativePlayer;
    if (!player || typeof player.play !== "function") {
      reportError(
        new C.PlayerError(
          "ERR_NATIVE_PLAYER_MISSING",
          "LampaNativePlayer is unavailable",
        ),
        "install",
      );
      return false;
    }
    try {
      if (configured.mode !== undefined) player.setMode(configured.mode);
    } catch (error) {
      reportError(error, "mode");
    }
    nativeUnsubscribers = [
      player.on("ready", onNativeReady),
      player.on("timeupdate", onNativeTimeupdate),
      player.on("ended", onNativeEnded),
      player.on("error", onNativeError),
    ];
    initialized = true;
    if (pollTimer) root.clearTimeout(pollTimer);
    pollTimer = null;
    C.dispatchCustomEvent("lampa-compat-ready", {
      platform: defaults.platform,
      defaults: Object.assign({}, defaults),
    });
    return true;
  }

  function scheduleInstall() {
    if (initialized || disposed) return;
    if (lampaReady()) {
      installGuard();
      if (install()) return;
    }
    if (Date.now() >= deadline) {
      reportError(
        new C.PlayerError(
          "ERR_LAMPA_READY_TIMEOUT",
          "window.Lampa did not appear in time",
        ),
        "wait-for-lampa",
      );
      return;
    }
    pollTimer = root.setTimeout(scheduleInstall, pollInterval);
  }

  function destroy() {
    if (disposed) return;
    disposed = true;
    if (pollTimer) root.clearTimeout(pollTimer);
    pollTimer = null;
    // Keep the create guard and wrapped play function after disposal so late
    // calls fail closed instead of falling through to Lampa's HTML5 player.
    nativeUnsubscribers.forEach(function (unsubscribe) {
      unsubscribe();
    });
    nativeUnsubscribers = [];
    contexts.clear();
  }

  var api = {
    __lampaCompatInit: true,
    init: install,
    destroy: destroy,
    defaults: function () {
      return Object.assign({}, defaults);
    },
  };
  root.LampaCompatInitializer = api;
  scheduleInstall();
})(typeof window !== "undefined" ? window : globalThis);
