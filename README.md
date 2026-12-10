# WhatsApp-rs

**A lightweight, native WhatsApp client for Windows, written in Rust.**
No Electron, no WebView, no browser engine, no GPU driver: one ~30 MB `whatsapp.exe` that links to your phone the way WhatsApp Web does, and uses about **35 MB of RAM**. A WhatsApp Web tab or the official desktop app typically uses several hundred MB.

![WhatsApp-rs with a chat open](docs/screenshots/chat.png)

<table>
<tr>
<td><img src="docs/screenshots/dark.png" alt="Dark theme"><br><sub>Dark theme, group chats, read ticks</sub></td>
<td><img src="docs/screenshots/stickers.png" alt="Sticker picker"><br><sub>Your favorite stickers from the phone</sub></td>
</tr>
<tr>
<td><img src="docs/screenshots/group.png" alt="Group chat"><br><sub>Group chats with files, reactions and sender names</sub></td>
<td><img src="docs/screenshots/search.png" alt="Search"><br><sub>Search chats, contacts and messages</sub></td>
</tr>
</table>

<sub>All screenshots use the built-in demo mode (`--demo`): the people, numbers and messages are made up.</sub>

## Why

- **Small and fast.** It starts instantly and idles at a few tens of MB, instead of a whole browser.
- **Things the official apps don't do:** unlimited pinned chats, and hidden chats that never notify you.
- **Private.** Your messages stay end-to-end encrypted and are stored only on your own computer. There is no server, account, telemetry or analytics of any kind.

It draws its UI with [egui](https://github.com/emilk/egui) through a small CPU rasterizer into a plain Win32 window. The protocol (pairing, Signal end-to-end encryption, history sync, media) comes from the open-source [`whatsapp-rust`](https://github.com/oxidezap/whatsapp-rust) library.

> [!WARNING]
> **This is an unofficial client.** It is not made, endorsed or supported by WhatsApp or Meta. WhatsApp's Terms of Service don't allow unofficial clients, so using it may get your account restricted or banned. Read [Legal](#legal) before you use it, and use it at your own risk.

## Features

- **Link with a QR code**, like WhatsApp Web (WhatsApp → Linked devices → Link a device). The session is remembered; you only scan once.
- **Chat list** like WhatsApp Web: pinned chats on top, unread badges, muted and pinned icons, read ticks and a preview of the last message, *typing…*, an **Archived** folder, the **All / Unread / Groups** filters and search.
- **Unlimited pins:** right-click a chat → *Pin chat*. Pins made here are kept on this computer, so there is no limit of 3; chats pinned on your phone show as pinned too. Unpinning one of those also unpins it on the phone. Right-click a pinned chat → *Move up* / *Move down* to put your pins in your own order.
- **Archive and mute:** right-click a chat → *Archive chat* / *Mute notifications* (synced with your phone).
- **New chat:** the pencil button next to ⋯ lists your contacts; search by name or number, or start a **new group**.
- **Hidden chats:** right-click a chat → *Hide chat*. It leaves the list, its unread count is not shown anywhere, and it never sends a notification. Hidden chats are only on this computer, so your phone is not affected. To see them, open ⋯ → *Hidden chats*; right-click → *Unhide chat* to bring one back.
- **Stickers:** stickers in chats show as real images (downloaded once and kept in a local cache). The picker next to the emoji button has a **Stickers** tab with your **favorite stickers from the phone**, the ones you sent recently and the ones you got in chats; click one to send it. Right-click a sticker to add it to or remove it from favorites (favorites added here stay on this computer). Animated stickers show their first frame.
- **Search** finds chats, contacts you haven't messaged yet and the messages themselves (click a message to jump to it). Type a phone number to start a chat with someone who isn't in your contacts.
- **Unread count in the window title**, e.g. *(3) WhatsApp* (muted, archived and hidden chats don't count).
- **More message types:** events, group invitations, scheduled calls, round video messages, photos sent as an album, documents with a caption, business messages with buttons. Anything still unsupported says what type it is.
- **History sync:** your recent chats and messages come from the phone when you link.
- **Conversations:** bubbles with the time and ✓ / ✓✓ / blue ✓✓ ticks, sender names in group colors, date separators, quoted replies (click one to jump to the original), reactions, *Edited* labels, deleted messages, forwarded messages, large emoji-only messages, color emoji (also inside Hebrew/Arabic text), links (Ctrl+click or right-click → Open link).
- **Right-to-left text:** Hebrew and Arabic are right-aligned, and mixed Hebrew/English lines are in the right order.
- **Send:** text (Enter sends, Shift+Enter adds a line), emoji picker, **reply** (double-click a message or right-click → Reply), **react**, **edit** (your messages, 15 minutes), **delete for everyone**, and **photos and files**: the **+** button, **Ctrl+V** (a copied image or screenshot, or files copied in Explorer) or **drag and drop** onto the window. A preview opens first, where you can add a caption; Enter sends. Photos go as photos, anything else as a document.
- **Voice messages:** play them in the chat with a waveform you can click to jump, and 1× / 1.5× / 2× speed. With the message box empty, the send button becomes a microphone: click it to **record** one, then send (Enter) or throw it away (Esc).
- **Polls:** see the options, live vote counts and who voted (hover an option), and click to vote. **+** → *Poll* creates one, with one or several answers allowed.
- **Contact and group info:** click the chat's header. It shows the profile picture, *about* text or group description, recent photos, starred messages, the group's members and admins, and settings: mute, **disappearing messages**, archive, **block / unblock**, **add / remove members** (as an admin) and **exit group**.
- **Star and forward:** right-click a message → *Star* (⋯ → *Starred messages* lists them) or *Forward* to one or more chats.
- **Media:** photo, video and sticker previews in the chat; click a photo to open it full size; documents and videos are downloaded to your *Downloads* folder and opened.
- **Profile pictures**, fetched as chats scroll into view and cached for two days.
- **Read receipts** are sent when you open a chat; read state, pins, mutes and archive status stay in sync with your phone.
- **Windows notifications** for new messages while the window is in the background (not for muted, archived or hidden chats). Clicking one brings the window back. Choose the **notification sound** in the ⋯ menu: the Windows sound, one of six built-in ones (Pop, Ding, Chime, Bubble, Marimba, Soft bell) or your own `.wav` / `.mp3`.
- **Light, dark or the same as Windows** (⋯ menu), with WhatsApp's colors.
- Only one window runs; starting it again brings the open one to the front.

Not yet: voice/video calls, playing videos inside the app, status updates, channels, and linking by phone number instead of QR.

## Download

Get `whatsapp.exe` from the [latest release](../../releases/latest) (Windows 10/11, x64). Nothing to install: run it and scan the QR code with your phone (WhatsApp → Linked devices → Link a device).

## Building

```powershell
.\build.ps1             # builds target\release\whatsapp.exe
.\target\release\whatsapp.exe
.\target\release\whatsapp.exe --demo   # made-up chats, no phone needed
```

`build.ps1` needs Rust and the MSVC C++ build tools. `rust-toolchain.toml` pins the MSVC toolchain, because the protocol library's crypto doesn't build with the GNU one.

Other flags: `--open <name>` opens a chat at startup, and `--theme light|dark|system` overrides the theme for one run. `--demo --live` sends made-up messages every 0.7 s, for testing; add `--history` to also get older messages arriving above, and `--jump <text>` to jump to a message after a few seconds.

## Your data

Everything stays in `%APPDATA%\whatsapp-rs`:

| File | What it is |
|---|---|
| `session-*.db` | the linked-device session (encryption keys); this is what keeps you logged in |
| `chats.json` | chats, contacts and the newest 1,500 messages of each chat |
| `avatars\` | profile pictures |
| `stickers\` | downloaded stickers |
| `audio\` | voice messages you played or recorded |
| `settings.json` | theme and notifications |
| `sounds\`, `preset-sounds\` | your own notification sound, and the built-in ones once used |

**Log out** in the ⋯ menu unlinks this computer from your phone and deletes the session and messages. Removing this computer under *Linked devices* on the phone does the same the next time the app connects.

## How it stays small

- **UI:** egui, an immediate-mode GUI. It repaints only when something changes.
- **Rendering:** `src/raster.rs` is a small CPU triangle rasterizer that draws egui's meshes into the window through GDI ([softbuffer](https://github.com/rust-windowing/softbuffer)). No OpenGL, Direct3D or WebView is loaded.
- **Fonts:** Segoe UI, Segoe UI Emoji and Segoe Fluent Icons come from `C:\Windows\Fonts` instead of being bundled. Emoji are drawn **in color** from Segoe UI Emoji (egui's `color_fonts` feature).
- **Network:** `whatsapp-rust` on a two-thread Tokio runtime. History sync is decoded off the UI thread.
- **Messages:** only the newest 120 messages of the open chat are laid out ("Load earlier messages" shows more), and only visible chat list rows are drawn.

## Code

| File | Purpose |
|---|---|
| `src/net.rs` | the connection: runs the protocol library, turns its events into plain values for the UI, runs sends, downloads, receipts |
| `src/store.rs` | local chats, contacts and messages, saved as JSON |
| `src/app.rs` | the window: QR screen, chat list, conversation, composer, photo viewer |
| `src/media.rs` | image decoding, thumbnails, download paths |
| `src/sounds.rs` | the built-in notification sounds, synthesized in code |
| `src/sys.rs` | Windows bits: file picker, notifications, single instance |
| `src/theme.rs` | WhatsApp colors, fonts, egui style |
| `src/bidi.rs` | right-to-left text layout for egui |
| `src/backend.rs`, `src/raster.rs` | the winit + softbuffer runner and the CPU rasterizer |
| `src/demo.rs` | the `--demo` data |

## Legal

- **Not affiliated with WhatsApp or Meta.** WhatsApp-rs is an independent, unofficial project. It is not made, sponsored, endorsed or supported by WhatsApp LLC or Meta Platforms, Inc.
- **Trademarks.** "WhatsApp" is a trademark of WhatsApp LLC. It is used here only to say which service this client connects to. The app's icon is an original drawing (a generic chat bubble, drawn in code); no WhatsApp logos, images, sounds or other assets are included.
- **No WhatsApp code.** This repository contains no code from WhatsApp's apps. It talks to WhatsApp's servers through the independent, MIT-licensed [`whatsapp-rust`](https://github.com/oxidezap/whatsapp-rust) library, which implements the multi-device protocol that WhatsApp Web uses.
- **Terms of Service.** WhatsApp's [Terms of Service](https://www.whatsapp.com/legal/terms-of-service) don't allow accessing the service through unofficial apps. Linking this client is your own decision, and WhatsApp may restrict or ban accounts that use it. Don't use it for spam, bulk or automated messaging.
- **Your data.** Messages are end-to-end encrypted between your phone, your contacts and this computer, and are stored only in `%APPDATA%\whatsapp-rs`. Nothing is sent anywhere else: there are no analytics, telemetry or third-party servers.
- **No warranty.** The software is provided "as is", under the [MIT License](LICENSE). The authors are not responsible for any loss of data, account restrictions or other damage from using it.
