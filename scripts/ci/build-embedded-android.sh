#!/usr/bin/env bash
set -euo pipefail
TARGET=${1:?Rust target alias required}
ABI=${2:?Android ABI required}
FLAVOR=${3:?Gradle flavor required}
case "$TARGET:$ABI:$FLAVOR" in
  aarch64:arm64-v8a:Arm64|x86_64:x86_64:X86_64) ;;
  *) echo "Unsupported CI build tuple" >&2; exit 1 ;;
esac
cd "$(git rev-parse --show-toplevel)"
# Tauri CLI performs an initial Rust build that creates the ignored Kotlin,
# tauri.settings.gradle and tauri.build.gradle.kts files. Do not reinitialize
# gen/android: it contains the customized MainActivity and player wiring.
# Android does not need the untracked Windows mpv DLL listed in base config.
# This override changes only the Android invocation in CI.
yarn tauri android build --ci --debug --apk --split-per-abi --target "$TARGET" --config '{"bundle":{"resources":[]}}'
ANDROID=src-tauri/gen/android
for path in tauri.settings.gradle app/tauri.build.gradle.kts; do
  test -f "$ANDROID/$path"
done
# Test modules after Tauri generates the Kotlin/plugin Gradle files. These
# unit-test tasks reuse the Gradle graph and need no physical Android device.
(cd "$ANDROID" && ./gradlew --no-daemon --no-configuration-cache :android-player:testDebugUnitTest ":app:test${FLAVOR}DebugUnitTest" -x ":app:rustBuild${FLAVOR}Debug" -x :app:rustBuildUniversalDebug --console=plain)
mkdir -p out/android-ci
# The CLI output layout depends on ABI splitting; select the one APK containing
# the requested ABI and the actual Lampa Rust JNI library, never the source APK.
python3 - "$ABI" <<'PY'
from pathlib import Path
import shutil, struct, sys, zipfile
abi = sys.argv[1]
outputs = Path('src-tauri/gen/android/app/build/outputs/apk')
matches = []
for apk in outputs.rglob('*.apk'):
    if 'debug' not in apk.parts and 'debug' not in apk.name:
        continue
    with zipfile.ZipFile(apk) as z:
        names = set(z.namelist())
        if f'lib/{abi}/liblampa_desktop_lib.so' in names:
            matches.append(apk)
if len(matches) != 1:
    raise SystemExit(f'Expected one Lampa debug APK for {abi}, found {matches}')
apk = matches[0]
with zipfile.ZipFile(apk) as z:
    names = set(z.namelist())
    if not any(n.startswith(f'lib/{abi}/') and 'ffmpegJNI' in n for n in names):
        raise SystemExit(f'Package {apk} is missing the embedded FFmpeg JNI library')
    if not any(n.startswith(f'lib/{abi}/') and 'dav1dJNI' in n for n in names):
        raise SystemExit(f'Package {apk} is missing the embedded AV1 JNI library')
    if abi == 'arm64-v8a':
        # zipalign covers file positions only. On 16 KiB Android devices
        # every load segment of each bundled ELF must also be page-aligned.
        for entry in sorted(n for n in names if n.startswith('lib/arm64-v8a/') and n.endswith('.so')):
            data = z.read(entry)
            if data[:6] != b'\x7fELF\x02\x01':
                raise SystemExit(f'Not a little-endian 64-bit ELF: {entry}')
            offset = struct.unpack_from('<Q', data, 32)[0]
            size, count = struct.unpack_from('<HH', data, 54)
            loads = []
            for n in range(count):
                pos = offset + size*n
                tag, flags, foffset, vaddr, _, filesz, memsz, align = struct.unpack_from('<IIQQQQQQ', data, pos)
                if tag == 1:
                    if align < 16384 or (vaddr-foffset)%16384:
                        raise SystemExit(f'ELF LOAD not 16 KiB aligned: {entry}: p_align={align}')
                    loads.append(align)
            if not loads:
                raise SystemExit(f'ELF without load segments: {entry}')
            print(f'16 KiB ELF PASS: {entry} ({len(loads)} load segments)')
shutil.copyfile(apk, 'out/android-ci/lampa-debug.apk')
print(apk)
PY
"$ANDROID_HOME/build-tools/35.0.0/apksigner" verify --verbose out/android-ci/lampa-debug.apk
"$ANDROID_HOME/build-tools/35.0.0/zipalign" -c -P 16 4 out/android-ci/lampa-debug.apk
"$ANDROID_HOME/build-tools/35.0.0/aapt" dump badging out/android-ci/lampa-debug.apk > out/android-ci/badging.txt
grep -q "^package: name='com.lampa.desktop'" out/android-ci/badging.txt
(cd out/android-ci && sha256sum lampa-debug.apk > SHA256SUMS.txt)
