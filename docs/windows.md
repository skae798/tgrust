# Windows: GTK + Libadwaita

Русский · English below

Сборка сохраняет прежний интерфейс GTK4/Libadwaita. Это нативный
`x86_64-pc-windows-gnu` executable. Библиотеки GTK/GStreamer находятся
в папке приложения; для запуска не нужны WSL или установленный MSYS2.

## Запуск

Распакуйте **всю** папку сборки и запустите `tgrust.cmd`. Деморежим:
`tgrust.cmd --demo`. Не переносите один `bin/tgrust.exe` отдельно от DLL,
модулей и `share`. Демо использует вымышленные данные без Telegram-аккаунта.

Обычный запуск сохраняет логику автоматического подключения к доступным
сессиям. Windows использует каталоги GLib текущего пользователя: данные и
настройки в `%LOCALAPPDATA%/tgrust`, временные медиа — в подкаталогах кеша
GLib. SQLite и KeyFile не конвертируются. Перенос авторизации с Linux
требует отдельной проверки: закрывайте оба клиента перед копированием и
не публикуйте файлы сессий/настроек. Для нового входа задайте собственные
API ID/hash в разделе «Аккаунты».

Приватные файлы защищены Windows DACL текущего пользователя и SYSTEM;
Unix-права 0700/0600 сохраняются на Linux. Дополнительный `.session.lock`
отделяет блокировку клиента от блокировок SQLite. Снимки вложений имеют
независимые потоки чтения. Сохранение по выбранному пути завершается без
перезаписи существующего файла.

Для установки выполните `.\install-windows.ps1` из папки распакованного
выпуска. Установщик сверяет SHA-256 файлов, копирует выпуск в
`%LOCALAPPDATA%\Programs\tgrust` и добавляет ярлык в «Пуск → Все приложения».

Для панели задач закрепите tgrust из меню «Пуск». Ярлык и автозапуск
используют постоянный файл `%LOCALAPPDATA%\Programs\tgrust\tgrust.exe`.
Он читает `current.txt` перед каждым запуском. После обновления закройте
все окна tgrust и запустите его снова. Не закрепляйте файл из `versions`.

Установленный клиент проверяет выпуск GitHub при запуске и каждые шесть
часов. Ручная проверка доступна в меню приложения → «Обновления клиента».
Клиент сверяет размер и SHA-256 ZIP с метаданными GitHub, проверяет
манифест пакета и активирует новую папку только после полной распаковки.
Новая версия открывается при следующем запуске. Данные аккаунтов
хранятся отдельно. Для демо и запуска из распакованной portable-папки
доступна ручная замена пакета. Если текущая установка создана сборкой
без автообновления, выполните установку нового выпуска один раз.

При первом запуске после обновления GStreamer проверяет модули в фоне.
Установленная версия хранит отдельный кеш `gst-registry-x86_64.bin` рядом с запускателем.
Если на карточке аудио видна «Подготовка медиаплеера», можно продолжать
переписку. Для отмены нажмите на кнопку воспроизведения ещё раз.
Для видео закройте окно просмотра.

## Сборка

Установите [MSYS2](https://www.msys2.org/) и в терминале **UCRT64** выполните:

```sh
pacman -Syu
pacman -S --needed mingw-w64-ucrt-x86_64-rust mingw-w64-ucrt-x86_64-gcc \
  mingw-w64-ucrt-x86_64-libadwaita mingw-w64-ucrt-x86_64-gst-plugins-base \
  mingw-w64-ucrt-x86_64-gst-plugins-good mingw-w64-ucrt-x86_64-gst-plugins-bad \
  mingw-w64-ucrt-x86_64-gst-libav \
  mingw-w64-ucrt-x86_64-cmake mingw-w64-ucrt-x86_64-ninja \
  mingw-w64-ucrt-x86_64-clang mingw-w64-ucrt-x86_64-pkgconf
```

После обновления ядра MSYS2 откройте новый терминал и повторите обновление.
Нужен Rust >=1.100. Используйте одну среду UCRT64 для Rust и C/C++-библиотек;
не смешивайте библиотеки MSVC, MINGW64 и UCRT64.

Из PowerShell в корне репозитория:

```powershell
./scripts/build-windows.ps1 -MsysRoot C:\msys64
# Или укажите свой путь, например D:\Tools\msys64.
```

Результат: `dist/tgrust-windows-x86_64`. Доступны `-OutputDirectory` и
`-Profile debug`. Выходной каталог должен быть новым, чтобы исключить
устаревшие DLL. Скрипт не устанавливает глобальные переменные среды и
не включает данные аккаунтов. `build-manifest.json` содержит ревизию и
SHA-256 файлов и отмечает незакоммиченные изменения. При `-SkipBuild` происхождение ранее собранного EXE не удостоверяется. Для ручных Cargo-команд добавьте `ucrt64/bin` в PATH,
задайте `PKG_CONFIG_PATH=.../ucrt64/lib/pkgconfig`,
`LIBCLANG_PATH=.../ucrt64/bin`, `CMAKE_GENERATOR=Ninja`.

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
$plugins = Join-Path $env:TEMP 'tgrust-test-codecs'
./scripts/stage-windows-codecs.ps1 -MsysRoot C:\msys64 -Destination $plugins
$env:GST_PLUGIN_SYSTEM_PATH_1_0 = $plugins
$env:GST_PLUGIN_PATH_1_0 = $plugins
cargo test --locked
cargo test --locked poll_video::tests -- --ignored --test-threads=1
git diff --check
```

Проверки с настоящим аккаунтом фиксируются отдельно. Сборка, unit-тесты и
демо не подтверждают реальный вход, доставку и восстановление авторизации.

## English

On the first launch after an update, GStreamer checks plugins in the
background. The installed app keeps its own `gst-registry-x86_64.bin` beside
the launcher. You can keep chatting during player setup. Click the audio
play button again or close the video window to cancel playback.

Pin tgrust from Start. The taskbar shortcut and startup entry use the
permanent launcher in `%LOCALAPPDATA%\Programs\tgrust`. It reads
`current.txt` at each launch. Close all tgrust windows and reopen after
updating. Avoid pinning a specific executable from `versions`.

This native Windows x86-64 build retains the GTK4/Libadwaita interface.
Extract the whole folder and run `tgrust.cmd`, or `tgrust.cmd --demo` for
fictional offline data. Keep the executable, DLLs, plugins and `share`
together. Neither WSL nor an installed GTK runtime is required.

Install the UCRT64 packages listed above, then run
`./scripts/build-windows.ps1 -MsysRoot C:\msys64` in PowerShell. Rust >=1.100
is required. Use UCRT64 consistently. `-OutputDirectory` and `-Profile debug`
are optional. The output must be a fresh folder. The manifest records the
source revision, dirty checkout status, and file hashes. With `-SkipBuild`, it marks the reused executable as having unverified provenance. No private application data is bundled.

GLib's Windows user directories place settings/sessions under
`%LOCALAPPDATA%/tgrust` and previews in its cache directories. SQLite and
KeyFile formats are unchanged. DACLs protect private files; a separate
`.session.lock` avoids interference with SQLite. Do not copy a session
while either client is running. Linux authorization import and live
Telegram behavior require separate account-level verification.

To install for the current user, run `.\install-windows.ps1` from the
extracted release. The installer verifies file hashes, copies the
release to `%LOCALAPPDATA%\Programs\tgrust`, and adds a Start menu shortcut.
The installed client checks GitHub on startup and every six hours. You
can also check from the application menu under **Обновления клиента**
(Client updates). The client verifies the ZIP size and GitHub SHA-256
and stages the complete package before switching the launcher to it.
Restart to use the new version. Account data uses separate directories.
To update an extracted portable copy, close the client and replace the
complete folder. Install the new release once to enable updates if you
previously used a build without the updater.

Keep GNOME/Wayland and Flatpak
checks on Linux. Run the verification commands above and use demo
data for graphical checks. Offline tests do not establish real Telegram
authentication, delivery or authorization restoration.
