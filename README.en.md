# tgrust

[Русский](README.md) · English

An unofficial Telegram client for GNOME/Wayland, built with Rust, GTK 4, and Libadwaita.

## Quick start

For Fedora 45 x86_64, download `tgrust-fedora45-x86_64` from the [latest release](https://github.com/skae798/tgrust/releases/latest). Install the client and launch the demo from the download folder.

~~~sh
sudo dnf install gtk4 libadwaita gstreamer1-plugins-base gstreamer1-plugins-good gstreamer1-plugins-bad-free
install -Dm755 ./tgrust-fedora45-x86_64 ~/.local/bin/tgrust
~/.local/bin/tgrust --demo
~~~

Demo mode works without an account; built-in media and stickers can be saved. To sign in, launch tgrust without `--demo` and save your own [Telegram application credentials](https://my.telegram.org/apps) under **Аккаунты → Ключи приложения Telegram** (Accounts → Telegram application credentials). Sign in with a QR code or phone number.

The prebuilt client checks for updates automatically and opens the new build on the next launch.

In GNOME/Wayland, normal launches use Wayland, including after updates. Background UI checks use a private display and D-Bus through `scripts/test-ui.sh`, including activated portal services. They use software rendering; when GPU devices are present, Bubblewrap hides those devices from the tests. CI runs the complete UI suite separately on X11 and GNOME/Wayland; both results are required for release. Before publishing an update, CI checks that the finished executable selects Wayland even when X11 is available. Smoke-test a finished Flatpak build on the Platform runtime with `scripts/test-flatpak.sh DIRECTORY`, without installing the app. `scripts/test-installed-flatpak.sh PACKAGE.flatpak` separately installs the bundle into a fresh temporary profile and checks startup, with read-only access to the existing runtime installation. Flatpak builds require `appstream-compose`, Python 3 with PyGObject and Flatpak/GdkPixbuf introspection (Fedora: `python3-gobject flatpak-libs gdk-pixbuf2`). The catalog is checked before bundling, then the bundle itself is checked without installation and its SHA-256 is printed. Intermittent window teardown failures in the complete GTK test suite are tracked in [#112](https://github.com/skae798/tgrust/issues/112); the cause remains unknown.

UI checks also give the application and activated portals a temporary HOME. For targeted diagnosis, `scripts/test-ui.sh` accepts multiple name filters separated by spaces (matching any filter); selecting zero runnable scenes is an error. Rust panics and native critical diagnostics fail the run even when libtest reports success. Ordinary warnings remain in the log. Existing Cargo/Rustup locations are preserved so compilation and caches work with the private test profile.

If video in the separate viewer freezes while audio and controls keep working ([#122](https://github.com/skae798/tgrust/issues/122)), close all tgrust windows and compare the same clips after launching `~/.local/bin/tgrust --software-video`. Add `--demo` for synthetic data, or use `flatpak run io.github.skae798.tgrust --software-video`. This selects software video decoders for that launch, requires installed software codecs and may increase CPU use. Normal launches retain automatic selection. The option reports an error if another instance is running because it cannot change that instance's decoding mode. The reported freeze's cause is still unknown; a successful software test alone does not establish it.

Reply previews for older messages are reused for up to 30 seconds, avoiding repeated original-message lookups during history refreshes. The bounded cache is invalidated by received edits, deletions and name changes; uncached originals and history itself still require the network.

Received peer lists are persisted in bulk; updates without reusable peer data skip empty storage writes. Local grammers patches and storage checks are described in the [guide](docs/guide.md). The effect on real-account Telegram latency remains unverified.

New Flatpak packages show the short source revision in `--version` and About; install updates through the application manager.

## Features

- **Private chat export** — chat profile → actions menu → **Сохранить переписку** (Save conversation). Choose the last N days (24-hour periods), last N messages, or all available history. Readable HTML and JSON containing original Telegram fields are saved together in a new local folder. Available media can be downloaded separately, with sizes and SHA-256 hashes. Progress and cancellation are supported; existing destinations are never overwritten. Timed message content is omitted; deleted messages and earlier edits are unavailable. Archives are not encrypted. Verified with fictitious data; live test-account export remains unverified.
- **Bots** — command menus and slash suggestions only beside the composer in private bot chats and groups, inline callback/link/copy buttons, toast or dialog answers, and reply keyboards with text, poll requests or contact requests beside the composer. In a private bot chat, a poll request opens the editor with the required type and sends the poll as a reply to its source message. Contact requests show the recipient, your name and phone number and require explicit confirmation. Received command and menu updates reload the current list without reopening the chat. Actions preserve the current draft; single-use keyboards hide after a successful answer. Chat switches and replaced buttons cancel obsolete waits. Web Apps, payments, games, inline search, login/SRP, and location/peer requests currently appear as unavailable. Group commands address the selected bot using `@username`; choosing a suggestion completes the composer without sending. Remaining button types are tracked in [#135](https://github.com/skae798/tgrust/issues/135); live test-account behavior is unverified.
- **Messages** — contacts display a name and phone number; early history prefetch with a stable viewport, search, replies, edits, and reactions. Single photos and videos reserve their frame size before a thumbnail arrives, keeping history stable. Unread chats open at the read boundary; only displayed incoming messages in the active window are acknowledged. Returning to a chat preserves the reading position. The first received update is forwarded to the UI immediately; subsequent events are coalesced at intervals of up to 100 ms. In a loaded conversation, received messages, edits and bot buttons appear before background history hydration; late history replies replay newer events. Initial loading, missed updates and connection recovery can still add latency. Fresh updates do not wait for an older page to finish; switching chats cancels its pending fetch. Completed actions survive switching chats. Message menus include icons and a compact reaction grid. Attachment menus show icons and text, with Home/End and arrow navigation for files, photos, polls and stickers. Retrying unchanged text, files, or albums after an error reuses their send identifiers within the open window. Selected files are prepared in the background and stay unchanged if the originals change.
- **Polls** — polls and quizzes, deadlines, hidden results, vote locks, shuffled answers, and subscriber-only participation in channels and supergroups, and country restrictions based on account phone numbers. Add a photo or video to a new poll or quiz, optionally with a spoiler. Video preparation runs outside the UI; retries send the selected version of the file. Metadata discovery needs available codecs; simple RGB/JPEG MOV metadata and covers respect non-square pixels, while other MOV cases need further checks ([#116](https://github.com/skae798/tgrust/issues/116)). Incoming photos and videos attached to the question are displayed. Closing an editor during delivery releases its widgets; the result is still applied to the correct chat. Public polls include a voter list; regular public polls allow participants to add choices.
- **Media** — cohesive photo/video album collages with per-item actions, streaming video and music, inline voice messages, and separate photo and video viewers. Video streaming uses larger fragments, concurrent requests and bounded read-ahead to smooth network delays during first playback. Spoiler media stays hidden until explicitly revealed. Timed attachments can be saved manually while the account can still retrieve the file.
- **Chats** — sender names open their profiles; message menus offer Delete for outgoing messages and when allowed to delete others’ messages, with confirmation and a fresh permission check. Supergroup sender actions include timed mute and permanent ban with removal when allowed to ban participants. create groups and channels, enable and manage supergroup topics, folders, archive, GNOME notifications that open the corresponding forum topic, member and admin management, group and individual restrictions, slow mode, invitations, public addresses, and recent actions identifying message authors and affected members. Available deleted text can be sent as a new copy with the original sender’s name after confirmation; the original message is not restored. Compact menus with text and icons organize application, profile, and member actions.
- **Accounts** — separate windows, profile and privacy settings, session management, and SOCKS5.
- **Stickers** — search by emoji; preview, install, and remove packs by Telegram links; recent and favorite stickers; send to chats or topics, including replies. WebP images render in full; video stickers loop directly in messages, with transparency and no sound. TGS animations play concurrently within messages at the monitor’s scale. Stickers have no captions in history or the picker.

Building from source also requires C++ and `gstreamer1-devel`, `gstreamer1-plugins-base-devel`; see the guide for all dependencies.

## Documentation

- [Build from source or package as Flatpak (Russian)](docs/guide.md#установка)
- [User guide and Telegram API limitations (Russian)](docs/guide.md)
- [Automated and manual checks (Russian)](docs/testing.md)
- [Roadmap](https://github.com/skae798/tgrust/issues/4) · [GPL-3.0 license](LICENSE)
