# tgrust

[Русский](README.md) · English

An unofficial Telegram client for Windows x86-64 and Linux, built with Rust, GTK4 and Libadwaita. It adapts to narrow windows, supports multiple accounts and keeps drafts as you switch chats.

[Download for Windows](https://github.com/skae798/tgrust/releases/latest/download/tgrust-windows-x86_64.zip) · [Fedora 45](https://github.com/skae798/tgrust/releases?q=native-fedora45-) · [All releases](https://github.com/skae798/tgrust/releases)

![Pult theme in demo mode showing the chat list, a reply, a document and a photo](docs/screenshots/pult-wide.png)

tgrust follows your system theme by default. From the chat list, choose **F10 → Тема «Пульт»** to toggle the Pult theme.

<details>
<summary>See the same chat in the light system theme</summary>

![Design team demo chat in the light system theme](docs/screenshots/default-wide.png)

</details>

## Quick start

1. Extract the entire Windows ZIP file. In the extracted folder, run `.\install-windows.ps1` in PowerShell. Pin tgrust from Start to the taskbar. The shortcut follows the active version after GitHub updates.
2. To explore the interface without signing in, run `.\tgrust.cmd --demo` from the extracted folder. All demo data is fictional.
3. To sign in, open tgrust without `--demo`. Save [your Telegram credentials](https://my.telegram.org/apps) under **Аккаунты → Ключи приложения Telegram** (Accounts → Telegram application keys), then use a QR code or phone number.

[Windows guide](docs/windows.md#english) · [Linux setup](docs/reference.en.md#launching-on-linux) · [Source and Flatpak builds in Russian](docs/guide.md#установка)

## In a chat

- Opening a chat or topic marks its reactions as read. Click a reaction to add or remove yours. Right-click it to see who reacted when Telegram allows it.
- Click a hashtag to search the chat, code to copy it, or a bot command to insert it into the composer.
- Drop or paste a file into the conversation. Upload and download progress appear above the composer. You can cancel an active download.
- **F10 → Profile music** opens your Telegram account playlist. Use an audio message’s context menu to add a single track or the entire album in message order. In the playlist, move them with the arrows or remove them. Other people may see the songs according to your Telegram privacy settings.
- Music keeps playing as you switch chats or minimize the window. The bottom bar provides volume, equalizer, repeat and shuffle controls. Press **Ctrl+Shift+Space** to pause or resume. Voice notes stay in the current conversation. Audio and video volumes are saved separately.
- Browse photos and videos using the viewer buttons or **Page Up / Page Down**. Arrow keys switch photos or seek five seconds in a video.
- On Windows, reply or mark a message as read from its notification. Choose **F10 → Уведомления и звук** (Notifications and sound) to adjust volume, previews and screen position.

![Notification with Reply and Mark as read actions](docs/screenshots/pult-notice.png)
![Quick reply inside a notification](docs/screenshots/pult-quick-reply.png)

**Telegram API limitations.** The client does not request sponsored messages. Protected, timed and view-once media can be saved manually while Telegram serves the file to your account. These choices may restrict API access.

[All features](docs/reference.en.md) · [Guide in Russian](docs/guide.md) · [Testing in Russian](docs/testing.md) · [GPL-3.0](LICENSE)
