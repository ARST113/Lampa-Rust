# Lampa Rust

Неофициальный клиент Lampa для Windows x64. Приложение написано на Rust с Tauri и WebView2. Встроенный плеер на libmpv поддерживает переключение звуковых дорожек и субтитров.

## Установка

Скачайте **[переносную версию Windows x64](https://github.com/ARST113/Lampa-Rust/releases/latest)** в формате ZIP. Распакуйте архив в доступную для записи папку и запустите `Lampa-Rust.cmd`. Профиль хранится в `LampaData`. Требуется Microsoft Edge WebView2 Runtime.

В разделе «Настройки → Приложение Lampa» можно проверить обновления вручную или отключить автоматическую проверку при запуске. Обновления применяются при следующем запуске. [Как устроены обновления](docs/windows-updates.md).

## Сборка Windows x64

Понадобятся Rust stable с целью `x86_64-pc-windows-msvc`, Microsoft C++ Build Tools с Windows SDK, Node.js 24 и Yarn 4.9.4.

1. Поместите `libmpv-2.dll` в `src-tauri/resources/`. Версия, исходники, ссылка на сборку и SHA-256 указаны в [уведомлении о libmpv](src-tauri/resources/MPV-FFMPEG-NOTICES.txt).
2. В корне проекта выполните:

   ```powershell
   corepack yarn install --immutable
   corepack yarn build:win
   ```

3. Установщик появится в `src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/`.

Тесты совместимости запускаются командой `node --test test/branding.test.cjs test/electron-api-compat.test.cjs test/player-compat/*.test.cjs`.

## Авторство и лицензии

Lampa Rust разработал ARST113. Проект распространяется под [GPL-3.0-or-later](LICENSE).

Привязка к API libmpv адаптирована из [Lampyris](https://github.com/polons123/lampyris).

Для файлов из прежней версии сохранён [текст GPL версии 2](LICENSES/GPL-2.0.txt). Условия сторонних компонентов указаны в их уведомлениях.

Android-версия запускает встроенный ARX TPlayer 2.22.2 в том же APK: внешний плеер устанавливать не нужно. Перед сборкой выполните `git submodule update --init --recursive` для получения закреплённых исходников и кодеков. [Как собрать и проверить Android-версию](docs/android-embedded-player.md).
