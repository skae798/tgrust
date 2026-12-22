# tgrust

[Русский](README.md) · English

An unofficial Telegram client for Windows x86-64 and Linux, built with Rust, GTK4 and Libadwaita. It adapts to narrow windows, supports multiple accounts and keeps drafts as you switch chats.

[Download for Windows](https://github.com/skae798/tgrust/releases/latest/download/tgrust-windows-x86_64.zip) · [Fedora 45](https://github.com/skae798/tgrust/releases?q=native-fedora45-) · [All releases](https://github.com/skae798/tgrust/releases)

![Pult theme in demo mode showing the chat list, a reply, a document and a photo](docs/screenshots/pult-wide.png)

tgrust follows your system theme by default. From the chat list, choose **F10 → Настройки → Тема «Пульт»** to toggle the Pult theme.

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

- The smiley button inserts an emoji at the cursor. Matching stickers appear above the composer. Click a sticker to send it or close the suggestions with **×**. Only the emoji is sent to Telegram for lookup. Installed packs appear first, followed by global results. The pack index fills in the background at startup.
- The Pult theme bundles the outlined [Noto Emoji](data/noto-emoji/OFL.txt) font and 14 matching Pult Symbols for Unicode 16 and 17. Recipients get ordinary Unicode text.
- **@** and **♥** jump to unread replies, mentions and reactions. The client acknowledges them when the bottom of the message is visible in the active conversation.
- Choose **Save chat** in **⋮**, **F10** or the chat row menu. The default export includes all available history in HTML and JSON. Media is optional. The archive is unencrypted and omits timed message content.
- Confirm **Delete chat** to remove a private conversation on your side across devices. For groups and channels you can leave instead. Click a profile avatar to enlarge the photo.
- Switching chats and topics restores history from memory. The client checks with Telegram after missed updates. View-once photos and videos show only the embedded thumbnail when Telegram provides one and no spoiler hides it.

- At the end of a focused chat, the client checks for delayed messages every three seconds. This check pauses in the background and while reading older history. When the chat list is visible in the active window, the client also checks recent dialogs to update previews and unread counts without opening a chat.
- Use **@** to jump to unread replies and mentions or **♥** for new reactions. Viewing the corresponding message in the active chat marks them as read. Click a reaction to add or remove yours. Right-click it to see who reacted when Telegram allows it.
- Click a hashtag to search the chat, code to copy it, or a bot command to insert it into the composer.
- Drop or paste a file into the conversation. Upload and download progress appear above the composer. You can cancel an active download.
- The narrow sticker picker shows three stickers per row. TGS and WebM previews play automatically in rotation. Hover or focus a sticker to prioritize it. Click to send, or use the star to toggle favorites. Chat history and the picker share an in-memory animation cache per account. The Windows installer prepares media plugins ahead of first launch.
- Click the pinned message above the conversation to jump to it. Use the list on the right to browse pinned message excerpts. Forum pins are scoped to the current topic.
- In a user profile, choose **⋮ → Добавить в контакты** (Add to contacts). You can edit their name without changing phone number visibility.
- In a group’s **Recent actions**, click a thumbnail to preview the attachment or choose **Сохранить** (Save) while Telegram still provides access. Preview photos, video, audio and document thumbnails. The log excludes timed media and protected messages.
- **Voice calls** (experimental). In a private chat, use the phone icon or **⋮ → Позвонить**. The incoming call stays on screen until answered, declined, ended or dismissed. Closing the notification does not decline the call. Choose the microphone, output device and both levels (0–150%) in the call window. The client remembers them on this computer. Refresh the list from the header after plugging in a device. If a saved device is unavailable at the next call, the system default is used. Use **К звонку** to reopen it. Compare the emoji with the other person. Get their consent before recording both voices to a new local WAV file. Telegram will not notify them about recording.
- Calls use Telegram relays and require [NTgCalls 3.0.7](https://github.com/pytgcalls/ntgcalls/releases/tag/v3.0.7). Windows packages include the library. On Linux, place a compatible `libntgcalls.so` beside the executable. Group and video calls are unsupported.
- **F10 → Profile music** opens your Telegram account playlist. Use an audio message’s context menu to add a single track or the entire album in message order. In the playlist, move them with the arrows or remove them. Other people may see the songs according to your Telegram privacy settings.
- Music keeps playing as you switch chats or minimize the window. The bottom bar provides volume, equalizer, repeat and shuffle controls. Press **Ctrl+Shift+Space** to pause or resume. Voice notes stay in the current conversation. Audio and video volumes are saved separately.
- Browse photos and videos using the viewer buttons or **Page Up / Page Down**. Arrow keys switch photos or seek five seconds in a video.
- On Windows, notifications leave keyboard focus in the editor. Click a notification button to reply or mark the message as read. Choose **F10 → Настройки → Уведомления и звук** (Notifications and sound) to adjust volume, previews and screen position.

![Notification with Reply and Mark as read actions](docs/screenshots/pult-notice.png)
![Quick reply inside a notification](docs/screenshots/pult-quick-reply.png)

**Telegram API limitations.** The client does not request sponsored messages. Protected, timed and view-once media can be saved manually while Telegram serves the file to your account. These choices may restrict API access.

[All features](docs/reference.en.md) · [Guide in Russian](docs/guide.md) · [Testing in Russian](docs/testing.md) · [GPL-3.0](LICENSE)
