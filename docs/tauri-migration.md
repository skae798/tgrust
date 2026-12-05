# Миграция Tauri / Tauri migration

Baseline: `d9103e5` (`origin/main`, 2026-12-05). GTK remains the default shipped client throughout this stage. The experimental Tauri executable is `tgrust-tauri`; it must not replace `tgrust` or join its native auto-update channel before parity and live-account validation.

The shared Rust sources in `src/lib.rs` expose the existing grammers/Tokio implementation. The legacy binary still compiles these sources locally during this transition, so its internal UI interfaces remain unchanged. Tauri uses the library without the `legacy-gtk` feature. GLib/GIO and GStreamer remain core dependencies for compatible KeyFile settings and existing media preparation; GTK4/Libadwaita/rlottie belong to the legacy target. Tauri itself uses GTK3/WebKitGTK 4.1 on Linux.

## Матрица / Feature matrix

“Existing” means present in baseline code, not a claim of live Telegram verification. New UI status and checks are recorded separately. Rows are deliberately grouped by independently reviewable migrations.

| Scenario / code evidence | Existing GTK | Tauri implementation | Verification / remaining |
|---|---|---|---|
| Session paths, SQLite, locks, private permissions; `storage`, `session_runner` | Yes | Shared core | Synthetic SQLite discovery/reopen and lock tests pass; live authorization restoration still requires a test account |
| Auto-connect and account picker; `accounts`, `Telegram::connect` | Yes | Startup, account switching, supervised transport replacement and bounded automatic retries | Synthetic SQLite restoration, serialized replacement, cancellation, file-lock lifetime and expired-authentication isolation tested; live restoration/network loss still needs a test account |
| API credentials, phone/code/password, QR; `accounts`, `qr_login` | Yes | Phone/code/password commands and form | QR remains pending; live login/2FA not tested |
| Dialogs, unread, history, live updates; `Telegram::{chats,history,listen}` | Yes | Dialogs, unread counts, paging and updates | Frontend race/draft/send tests and real WebKit demo pass; read receipts/marks and advanced update delivery remain pending |
| Text and uploads/albums with stable send IDs; `OutgoingMessage`, `uploads` | Yes | Text, files/photos and homogeneous albums up to 10; immutable snapshots, draft scope, reorder/cancel and stable retry identity | Rust snapshot/scope/quota/cancellation/idempotency tests and frontend late-selection/send/retry tests pass; live server upload not tested |
| Attachment save, reference refresh, self-destruct checks; `Telegram::save`, `PendingSave` | Yes | Native save picker and shared downloader | X11 native picker saves the chosen PNG; service tests preserve existing destinations. Live reference refresh and Wayland portal still need checks |
| Photos, thumbnails, avatars, spoilers; `photo_preview`, `chat_image` | Yes | Manual photo preview with binary capability protocol | Real WebKit protocol tested; avatars/thumbnails and text/media spoiler controls pending |
| Replies, edits, delete, forward, pin, reactions; `message_actions`, `ui` | Yes | Reply drafts/sending, formatted text edits, confirmed deletion, pin/unpin and ordinary emoji reactions | Source conversation, permission/timed restrictions, idempotency and independent-field history/edit/send races tested; forwarding, paid/custom-emoji reactions and reply-preview navigation remain pending |
| Rich text, links and text spoilers; `formatting`, `model`, `links` | Six styles and safe links | Six styles, spoiler reveal, validated links, selection toolbar and keyboard formatting | Unicode boundaries, hostile text/URIs, concealed spoiler DOM and native edit flow tested; message content is never parsed as HTML |
| Chat folders, archive, pin/mute/read settings | Yes | Pending | Preserve account and folder scope |
| Global and in-chat search, contacts, profiles | Yes | Pending | Paginated search handles and stale response protection |
| Desktop notifications, topic routing | Yes | Pending | Permission, mute/read filtering, activation routing |
| Video/audio/voice, streaming and seek; `media_stream`, `media_viewer` | Yes | Pending | WebKit codecs, range requests, local file access and seek need checks |
| Static/TGS/video stickers, packs/favorites/search | Yes | Pending | Existing GStreamer/rlottie behavior must be assessed individually |
| Polls/quizzes and attached media; `poll_*`, `telegram/poll_*` | Yes | Pending | Preserve variants, votes, close, voters, timers and restrictions |
| Bot commands, callbacks/password, reply keyboards/contact/poll requests | Partial | Pending | Existing Web Apps/payments/games/inline/location/user requests unavailable |
| Forums/comments/topic navigation and management | Yes | Pending | Conversation keys must retain topic identity |
| Accounts/profile/photo/privacy/devices/blocklist, SOCKS5 | Yes | Pending | Stored SOCKS5 honored by shared connection core |
| Group/channel creation/admin/members/invites/join requests/recent actions | Yes | Pending | Server rights, confirmations and conflict checks |
| Private chat HTML/JSON export, cancellation/media SHA-256 | Yes | Pending | No overwrite; timers and unavailable content omitted |
| Flatpak, desktop launcher, native updater and CI | Yes | Separate desktop ID, native install flag, offline SDK manifest and CI job | 20 metadata/bundle tests, desktop/AppStream and workflow lint pass; full Preview SDK build, bundle verification and isolated installed Wayland launch pass; full in-sandbox IPC still needs checks |
| Keyboard, narrow windows, system theme, GNOME/Wayland | Yes | Responsive semantic controls, focus and system color scheme | Actual X11 and Mutter/Wayland demo inspected at 1120/390 px; Wayland surface commits verified. OS dark-theme propagation and remaining keyboard scenarios need checks |

## Данные / Data compatibility

Native uses the existing XDG data/config/cache directories. Session filenames (`API_ID.session` and `API_ID-name.session`), identity KeyFiles, credentials and proxy KeyFiles are unchanged. No copying, renaming or destructive migration. The original session flock prevents concurrent GTK/Tauri access. Flatpak data is isolated by app ID; the preview must explicitly document any different sandbox paths before use.

## Разработка, упаковка и откат / Development, packaging and rollback

Node.js 24+, Rust 1.100+, CMake/libclang, GTK3/WebKitGTK 4.1, GLib 2.80+ and GStreamer 1.24+ are required. On Fedora install `webkit2gtk4.1-devel gtk3-devel` plus the shared core build prerequisites from `guide.md`. `cargo tree -p tgrust-tauri --no-default-features` contains no GTK4, Libadwaita or rlottie; the legacy default feature retains them.

```sh
npm --prefix frontend ci
npm --prefix frontend run check
npm --prefix frontend test
npm --prefix frontend run build
cargo test --locked -p tgrust-tauri
cargo clippy --locked -p tgrust-tauri --all-targets -- -D warnings
cargo build --locked -p tgrust-tauri --features custom-protocol
cargo run --locked -p tgrust-tauri --features custom-protocol -- --demo
# Hot reload; ordinary launch without the final --demo uses existing native data:
npm --prefix frontend run tauri -- dev -- -- --demo
```

`desktop/src/api.rs` and its `text` submodule are the IPC source of truth; Rust tests regenerate `frontend/src/lib/generated`. Commit regenerated files and check that regeneration produces no diff. Session and chat IDs cross IPC as decimal strings. The webview has no filesystem/shell permission. Native dialogs select destinations on the Rust side, the image protocol accepts only random in-memory capabilities, navigation/new windows are restricted, and Svelte renders message text without HTML injection. Images are bounded to 16 entries / 32 MiB; IPC admits at most 16 simultaneous data requests, with four reserved slots for local upload cancellation/revocation, and at most eight connected account slots in this stage. Attachment selection stays in native dialogs: the webview receives opaque account/chat-bound tokens, names, sizes and content identities, never local paths or file bytes. Draft snapshots are bounded to 80 items / 8 GiB with two concurrent preparations, and the existing core enforces a 4 GiB per-file maximum. Preparation is cancellable; drafts and retry identities last for the open window. Photo selection uses the existing core photo-upload path; accepted source formats still depend on Telegram. Other formats can be sent as files. Preview does not yet implement album collages or upload progress.

Build a Preview Flatpak from committed HEAD (not the mutable checkout):

```sh
./scripts/build-tauri-flatpak.sh ./tgrust-preview.flatpak
python3 scripts/verify-flatpak-bundle.py --preview ./tgrust-preview.flatpak
./scripts/test-flatpak.sh --preview ~/.cache/tgrust-tauri-flatpak/build REVISION
./scripts/test-installed-flatpak.sh --preview ./tgrust-preview.flatpak REVISION
# Optional explicit installation; does not replace the working GTK Flatpak:
flatpak install --user ./tgrust-preview.flatpak
flatpak run io.github.skae798.tgrust.preview --demo
```

The SDK build consumes prebuilt Svelte assets and vendored Rust dependencies without network access. Preview sandbox data lives under `~/.var/app/io.github.skae798.tgrust.preview/`; automatic import from the stable Flatpak sandbox is not implemented. Native Preview uses exactly the existing XDG locations. Do not copy or open a session while its other client is running.

After this code lands on main, `scripts/update.sh --tauri-preview` installs only `~/.local/bin/tgrust-tauri` and the Preview launcher/icon. `scripts/update.sh` and the existing native automatic updater remain the GTK channel. The Preview binary does not invoke that updater. Native rollback: close Preview and start `tgrust`; neither session nor settings migration is needed. Flatpak rollback: close Preview and run `flatpak run io.github.skae798.tgrust`. No installed client was replaced during this task.

## Проверки / Validation

All checks use fictional data. No live Telegram session, keys, phone number or correspondence were read for screenshots or tests.

- Required root formatting, clippy and tests are exercised alongside the Preview checks. Root tests currently cover 271 library + 311 legacy-binary cases, with graphical/special scenarios explicitly ignored by the regular suite.
- `cargo test --locked -p tgrust-tauri`: 39 passing tests (plus an internal child fixture, executed by its parent test), including generated bindings, timed-manual-save model policy, bounded image capabilities, concurrent demo connection, per-account send isolation/idempotency and no-overwrite saves; upload tests cover immutable bytes, owner-scoped capabilities, revocation, preparation cancellation/supersession, quota preflight, stable content identities and album caption/idempotency; action tests check revoked deletion rights, account/chat isolation, repeat deletion and reply validation/idempotency; text tests validate UTF-16/UTF-8 conversion, formatted edits, redacted summaries, link schemes and actual GIO launch through a private synthetic handler.
- `npm --prefix frontend test`: 38 deterministic tests for stale responses, chat/account stamps, pagination refresh races, draft versions, send retries, deduplication and snapshot/send races, late/cancelled file selection, attachment/caption drafts, ordered albums and reselected identical-file retries, versioned reply drafts, deletion tombstones, stale/closed photo preview requests, canonical formatted retries, edit/history/send races, Unicode span editing and concealed spoiler/link segments.
- `scripts/test-tauri.sh`: real embedded Tauri/WebKit demo, startup/account/chat IPC, history virtualization (9 mounted rows for a 40-message page), text send, literal HTML-looking content, draft isolation, binary photo preview, actual GTK save picker to a chosen local path, immutable file upload/save roundtrip, photo-only send/preview, attachment drafts, a two-file album, narrow layout, keyboard message menus, reply drafts/sending, and cancel/confirm deletion followed by history refresh, real Ctrl+B/Ctrl+U formatting, concealed spoiler DOM and explicit reveal, demo link IPC without webview navigation, formatted edit/cancel, viewport-contained action menus and a 390px editor.
- `scripts/test-tauri.sh --wayland`: same webview scenarios except native picker automation, with a private headless Mutter and X11 also available; `wl_surface.commit` is required as evidence of a Wayland window. Both checks isolate HOME/XDG/D-Bus/display/GPU. They require `tauri-driver` 2.2.0, WebKitWebDriver, Node, Xvfb, Bubblewrap when GPU devices exist; X11 native-picker automation also requires xdotool, and Wayland requires Mutter. Screenshots/logs stay in the printed `/tmp/tgrust-tauri-ui.*` directory. Environment warnings about missing PipeWire/secret services and software GL were observed in the private session.
- Legacy `scripts/test-ui.sh --demo` still launches the default GTK executable through `cargo run --locked -- --demo` on the private display.
- 20 SDK-free Flatpak tests cover metadata preflight before npm/Cargo/SDK work, actual exported stable/Preview bundle identity/runtime/icons/command/checksum validation and release publication guards. Desktop/AppStream validation, shell syntax and Actionlint also pass.

Live Telegram sign-in/2FA, real authorized-session restoration, update reconnection, send confirmation after network loss, server media restrictions/reference renewal and downloads are not verified by these offline checks. The existing grammers implementation is reused, but that alone does not prove those end-to-end scenarios. Full in-sandbox Preview IPC, Wayland file portal, codecs/audio/seek, dark-theme propagation and the matrix's remaining features are still pending. This first slice is not migration completion.

### Packaging follow-up for the first slice

The GNOME 51 SDK built commit `65724a3b922f` successfully. Its Preview bundle passed the real verifier with SHA-256 `52c24aff6ea98d154d4f6591e84bec180f07682f6cb22c5c3290a7b432f2278b`. It was installed into a new temporary profile, its exported metadata/launcher and CLI source revision were checked, and the installed app committed a Wayland surface with X11 available. The owner's installed clients and runtime installation were left untouched.

A finished-directory-only run exposed GNOME 51's GTK3/Glycin SVG decoder invoking the Flatpak portal without an installed app ref. A minimal `GdkPixbuf` system-SVG decode failed in that mode; changing only the runtime lookup to a private installation containing the same app ref made it pass. Therefore `test-flatpak.sh --preview` exports the finished tree to a temporary bundle and delegates to the protected temporary-install test. The decoder's sandbox stays enabled; no broad host-spawn permission is added. Direct `flatpak build --runtime` is not used as proof of Preview runtime compatibility.

The initial GitHub Tauri job built the client successfully but its graphical phase failed before app startup: Ubuntu 24.04 denied Bubblewrap's UID map. The job now temporarily enables user namespaces on that disposable hosted runner, validates Bubblewrap, and restores the original policy in an `always()` step. The physical GPU guard and WebKit sandbox remain enabled. This changes no settings on the owner's host. See [Ubuntu's documented namespace policy](https://documentation.ubuntu.com/release-notes/24.04/#unprivileged-user-namespace-restrictions).

### Uploads stage

This dependent stage adds the existing immutable `Upload` preparation and `OutgoingMessage` album path to Preview. A late picker result updates only its original account/chat draft; cancelled or superseded results release their capabilities. Each ordered submission retains one random ID per item across uncertain retries, including reselection of identical files. Caption/file edits made while sending survive the acknowledgement. Binary snapshots remain in Rust and are streamed through the shared Telegram core. The actual X11 picker selected a file, a photo and a two-file album. A roundtrip save proved that changing the original file after selection did not change sent bytes; photo-only send/preview, draft switching, album reordering and the attachment draft at 390 px also passed. The updated embedded binary passed both X11 and Mutter/Wayland demo checks. All 20 desktop tests, 13 frontend tests, root Rust gates, Svelte/TypeScript/build and 26 Python checks passed. Actual Telegram upload/album confirmation still needs a test account.

Commit `277da25a61cc` also completed the optimized GNOME 51 SDK compilation, export and bundle verification: SHA-256 `46d2bce4bb397a15939cfbfededd19bd0e036a5e0ff36c42552c879f85a5cbe3`. Both the finished-tree temporary export and that exact bundle passed separate isolated installation checks, sandboxed SVG decoding, CLI source-revision validation and Wayland startup with X11 available. The combined build/check shell reported SIGTERM (143) after printing the completed bundle result, before entering its runtime-check command; the runtime checks were therefore run independently and both exited successfully. No installed working client was changed.

The first-stage GitHub workflow on `af90998` is green for Rust/GTK, bundle checks and Tauri, including both graphical backends. One earlier GTK run terminated with SIGSEGV; the unchanged rerun passed. Investigation of the old GTK failures remains deferred, and no tests were weakened.

### Reply and deletion stage

The next dependent stage adds per-conversation reply drafts to text and media submissions and native webview confirmation before deletion for everyone. Reply IDs participate in the retry identity; a newer reply survives a late send acknowledgement. The backend uses the existing grammers core permission checks; the demo rechecks permissions after confirmation and supports idempotent repeat deletion. Confirmed deletions leave local tombstones so late history, pagination or send responses cannot resurrect a message. Failed or mismatched acknowledgements preserve the original message and drafts. Message-menu Enter/Escape and focus restoration are exercised through actual WebDriver keyboard input.

Photo preview ownership also moved to the scoped client state: changing account/chat, closing the viewer or starting another preview invalidates the previous request. A late success or failure cannot open an old photo over another conversation. Rust tests (22), frontend tests (20) and Svelte/TypeScript checks pass; the final embedded X11 and Mutter/Wayland runs passed, including reply/delete IPC and real keyboard menu input. The GNOME 51 SDK script exited successfully for commit `27c87d5919b6`. Its exact bundle (SHA-256 `4d12aead3215bc69ae5d524f512f2b48dd42cef272cb0f43b44c3b985d257c08`) passed an isolated temporary installation, sandboxed SVG decoding, CLI source-revision verification and Wayland startup with X11 available. The final workflow on `b1ba190` is green for all three jobs: Rust/GTK, bundle checks and Tauri (X11/Wayland). No live Telegram session is used; full message-action parity remains pending in the matrix.

### Structured text and editing stage

Message styles and links now cross IPC as validated UTF-16 ranges, converted from the core UTF-8 byte ranges. Outgoing bodies reject split surrogate pairs, invalid bounds, over 4096 UTF-16 units or over 512 formatting spans. The editor supports the same six baseline styles (bold, italic, underline, strike, code and spoiler), selection controls and keyboard shortcuts. Style ranges survive text changes and participate in stable retry identities. Code formatting remains exclusive. The baseline sources have no separate custom-emoji rendering implementation; this stage does not claim one.

Svelte renders semantic spans and text nodes. Concealed spoilers contain only a constant placeholder in the rendered DOM; their text and link targets appear after explicit reveal. Reply snippets and delete confirmations use a redacted summary. Links are normalized by the shared core and opened by GIO through the system handler after a user gesture; the webview stays on its local page. Demo link activation returns the normalized URI without launching an application. A real GIO test uses a private XDG profile, synthetic desktop handler and reserved URI; it does not use the owner's handler settings.

Text editing keeps the existing core policy: outgoing text/webpage messages only; attached captions, forwards, via-bot/TTL messages and unsupported entities remain uneditable. The edit dialog is separate from the chat draft and retains newer input while an older save is in flight. Permission checks remain in the Telegram service. Versioned acknowledgements protect edits against older history and duplicate-send responses, while later fresh server state can replace them. Confirmed deletions still take precedence. Action menus use the webview's top layer and stay within the viewport instead of being clipped by virtual history rows.

All 31 desktop tests, 29 frontend tests and Svelte/TypeScript checks pass. Actual embedded X11 and Mutter/Wayland checks exercised Unicode formatting, hidden spoiler text/URI, explicit reveal, native demo link IPC, formatted edits/cancellation and the editor at 390 px. The internal ignored Rust child fixture is invoked by the passing isolated-handler parent test. Live Telegram formatting/edit confirmation and Flatpak portal activation of a real external handler remain unverified. Full migration is still pending according to the matrix.

Commit `a37ae026eff6` completed the GNOME 51 optimized SDK build and exact bundle verification (SHA-256 `ee1af3d5d932a8efc16e8b616f8a78b9e06002d0fb183863a6bed3b88b05e278`). That bundle passed an isolated temporary installation, sandboxed SVG decoding, CLI revision verification and Wayland startup with X11 available. The Tauri and bundle jobs in workflow `47532088023` are green; the full GTK/Rust job was still running at this evidence snapshot. No working installation was replaced.

Connection audit: the shared core already retries recoverable update errors with bounded exponential delay. Preview currently discards a terminal listener result and reuses its initialized connection slot; terminal worker failure propagation and safe slot reconstruction are the next migration work. This is separate from the unverified live-account recovery scenarios.


### Connection recovery stage

Preview now supervises the update listener and status watcher together. Error, panic or unexpected exit marks that connection failed and stops its requests. A serialized account slot replaces it only after worker shutdown, lease release and (for real sessions) a successful probe of the unchanged session-file lock. Deadlines are 2 seconds for worker joins plus 500 milliseconds after abort, 5 seconds for leases and 5 seconds for the file-lock probe. Cancellation owns task handles through RAII; a cancelled replacement cannot detach workers or bypass the core lock. Core transient-network retries and SOCKS5 behavior remain unchanged.

Commands and events carry decimal connection generations. The frontend rejects older events/responses and retries the selected account at 1, 2, 4, 8, 16 and then 30 seconds, with one timer; switching accounts or closing the window cancels that retry. Transport recovery retains the selected chat, formatted draft, reply, immutable upload capabilities and stable send identity. It does not automatically resubmit a message or login credential. An authorization boundary instead clears that account's history/drafts/dialogs and revokes its local upload snapshots; another account remains intact. A late result from the old authentication realm cannot recreate cleared history. Local snapshot cleanup has reserved IPC capacity, does not need a live Telegram session and retries a refused revocation without changing delivery status or touching original files.

Offline checks cover concurrent connect/replacement, synthetic file-lock ownership, active-request cancellation, listener errors/panics, a paused-clock shutdown deadline, expiry and explicit fictional phone/code/password steps. Frontend tests cover old generations, bounded retry timers, authentication-realm races and queued cleanup under overload. These exercise the adapter with synthetic data; actual Telegram restoration, network loss, revoked credentials and uncertain delivery still require a test account. Actual embedded WebKit tests passed on private X11 and Mutter/Wayland displays: automatic replacement retained the chat and text draft without sign-in; X11 additionally retained an immutable file capability and roundtripped its original bytes after reconnect. Synthetic expiry showed a blank login at 390 px, account-list/back navigation worked, and each fictional phone/code/password step required explicit input. Both runs also repeated the prior text/actions/media/save scenarios. Root formatting/clippy/tests, 37 desktop tests, 35 frontend tests, Svelte (zero errors/warnings), frontend and embedded builds, and 26 Python checks passed. The legacy GTK bounded demo also passed; its installed client was not replaced. Packaging evidence follows after building committed source.


The GNOME 51 SDK built recovery source `bfd342fb5354` successfully (builder exited 0). The Preview bundle passed verification with SHA-256 `a53ee0161765874b6b1511f7c474163b50072ca87d2eb34286d8474e968eee75`. The exact bundle was installed into a fresh temporary profile: exported launcher/metadata, the sandboxed runtime SVG decoder, CLI source revision and an installed Wayland surface with X11 available all passed. The owner's installations were unchanged. This packaging check does not yet exercise the full IPC suite inside the Flatpak; those interactions were tested against the native embedded binary on both display backends. The private session reported an unavailable document-portal FUSE mount; this check does not verify native file portals. Live Telegram scenarios remain pending.


### Pin and ordinary reaction stage

Typed commands now expose the existing pin/unpin and ordinary emoji-reaction operations. The common choices originate in the Rust model; the menu also offers ordinary emoji already present on a message. Counts and chosen state are semantic buttons. The adapter re-fetches the original source, rejects timed messages and unavailable actions, validates the offered emoji and serializes metadata operations per account; Telegram still decides server rights. Paid/custom-emoji reactions are not exposed by the existing projection and remain unsupported. Reaction toggles are never automatically retried after an ambiguous error.

Acknowledgements patch only their own text/pin/reaction fields in the original account/chat. Versioned field patches protect against old history and uncertain-send responses, preserve parallel text editing, accept later fresh server snapshots and cannot resurrect a confirmed deletion or a cleared authentication realm. Backend tests check repeated pinning, serialized toggles, existing uncommon emoji, immutable send-retry metadata, source/account isolation and revoked/timed restrictions. Frontend tests check independent field ordering, chat switches, duplicate toggle prevention, uncertain failures and deletion tombstones. Actual embedded WebKit demo checks passed on private X11 and Mutter/Wayland displays: pin/unpin and two ordinary emoji choices, including removal through a chosen-state reaction button, returned through IPC. Earlier startup/recovery/login/text/actions/uploads/save and narrow-window scenarios also passed. Root Rust gates (271 library + 311 legacy-binary tests), desktop clippy and 39 tests, Svelte with zero errors/warnings, 38 frontend tests, frontend/embedded builds and 26 Python checks passed. The first combined root-check shell was terminated by SIGTERM after successful clippy; the remaining checks were rerun separately and passed. Final committed-source packaging evidence follows after execution.
