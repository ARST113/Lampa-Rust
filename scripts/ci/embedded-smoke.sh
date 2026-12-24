#!/usr/bin/env bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
PKG=com.lampa.desktop
OUT=evidence/android-ci
mkdir -p "$OUT"
python3 -u scripts/ci/embedded-fixture.py "$OUT/fixture.mp4" > "$OUT/http.log" 2>&1 &
SERVER=$!
cleanup() {
  adb logcat -d > "$OUT/logcat.txt" || true
  adb shell dumpsys activity activities > "$OUT/activities.txt" || true
  adb shell dumpsys media_session > "$OUT/media-session.txt" || true
  adb forward --remove tcp:9223 || true
  adb reverse --remove tcp:18765 || true
  kill "$SERVER" 2>/dev/null || true
  # Generated MP4 is not needed in the evidence artifact.
  rm -f "$OUT/fixture.mp4"
}
trap cleanup EXIT
adb wait-for-device
adb logcat -c
adb install -r out/android-ci/lampa-debug.apk
adb reverse tcp:18765 tcp:18765
# Tauri PathPlugin getDataDir maps app_data_dir to activity.dataDir. run-as is
# used solely on a fresh isolated debug APK, so no remote user site is loaded.
printf '%s' '{"lampaUrl":"http://127.0.0.1:18765/","fullscreenMode":"last","autoUpdate":false,"tsAutoStart":false}' | adb shell "run-as $PKG sh -c 'cat > config.json'"
adb shell am start -W -n "$PKG/.MainActivity"
timeout 300s node scripts/ci/embedded-smoke.mjs | tee "$OUT/smoke.txt"
grep -q '^PASS:' "$OUT/smoke.txt"
grep -Eq 'GET /fixture.mp4.* (200|206) ' "$OUT/http.log"
