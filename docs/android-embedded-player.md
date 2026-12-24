# Встроенный ARX в Lampa для Android

[Сборка ARX #51605943230](https://github.com/ARST113/Arst-player-/actions/runs/51605943230) соответствует исходникам 2.22.2-java-dev, коммит `bbe6953ff5739095bbae80a1aa7bfb96e4bf0fe3`. Lampa использует эти исходники **как библиотеку**. Java/Kotlin, ресурсы и нативные кодеки попадают в APK `com.lampa.desktop`. Отдельное приложение `com.justplus.player` и APK из того запуска не нужны.

## Сборка

1. Получите обе рабочие копии: `git clone --recurse-submodules <URL-репозитория-Lampa>`. Для уже скачанного проекта: `git submodule update --init --recursive`.
2. Нужны Node 24, Yarn из `package.json`, Git, JDK 21, Android SDK (platform 37.0, build-tools 35.0.0), NDK и Rust target для выбранной ABI. В Linux CI используется NDK 29.0.14206865 для библиотеки Rust приложения. Предсобранным ARX-кодекам перекомпиляция NDK не нужна.
3. Для проверки только исходников (без Android SDK): `node scripts/prepare-arx-source.cjs`. Это не скачивает файлы: проверяется коммит, применяются патчи и создаётся `src-tauri/android-player/build/generated/embeddedArx/src/main`. Gradle делает это автоматически перед сборкой.
4. После настройки Android SDK и Rust: `corepack enable`, `yarn install --immutable`. Для новой Linux-копии см. сборочный сценарий [build-embedded-android.sh](../scripts/ci/build-embedded-android.sh); он запускает Tauri CLI для получения сгенерированных файлов Android и собирает приложение, не только модуль плеера. На Windows прежние PowerShell-сценарии остаются в `scripts/`. Не запускайте повторно `tauri android init` поверх собственного MainActivity.
5. Если Android Studio пишет об отсутствии `tauri.settings.gradle`, сначала один раз выполните сборку через Tauri CLI, как в шаге 4. Затем открывайте `src-tauri/gen/android`, а не standalone-проект в `vendor/arx-player`.

## Где находится интеграция

- Обёртка в Lampa вызывает Rust/JNI и `org.lampa.player.NativePlayer`. Kotlin запускает собственную `LampaPlayerActivity` и получает события Media3. Фоновая работа, перемотка и возврат идут через этот мост, а не через вызов стороннего приложения.
- `src-tauri/android-player/patches/lampa-host.patch` адаптирует свежие Java-исходники: например, возврат из плеера в Lampa и переходы из плейлиста или поиска торрента в Activity, зарегистрированную внутри APK.
- `source.lock.json`, gitlink `vendor/arx-player` и [NOTICE](../src-tauri/android-player/NOTICE.txt) фиксируют версию. При следующем обновлении меняются вместе, затем повторяются сборка и интеграционный тест. Десктопные плееры и настройки подписи к этому не относятся.
- Эмулятор проверяет контракт приложения и воспроизведение тестового H.264. Dolby Vision, HDR, passthrough по HDMI и производительность на конкретном ТВ/телефоне требуют соответствующего физического устройства. Зелёная сборка отдельного ARX не заменяет тест всей Lampa.
