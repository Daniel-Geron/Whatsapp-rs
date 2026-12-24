<div align="center">
  <img src="docs/readme/icon.png" alt="WhatsApp-rs app icon" width="96">
  <h1>WhatsApp-rs</h1>
  <p><strong>A lightweight, native WhatsApp client for Windows, written in Rust.</strong></p>
  <p>No Electron, no WebView, no browser engine, no GPU driver: one small <code>whatsapp.exe</code> that links to your phone the way WhatsApp Web does, and uses about <strong>35 MB of RAM</strong>.</p>

  <p>
    <a href="https://github.com/Daniel-Geron/Whatsapp-rs/releases/latest"><img src="https://img.shields.io/github/v/release/Daniel-Geron/Whatsapp-rs?style=flat-square&color=25d366" alt="Latest release"></a>
    <a href="https://github.com/Daniel-Geron/Whatsapp-rs/releases"><img src="https://img.shields.io/github/downloads/Daniel-Geron/Whatsapp-rs/total?style=flat-square&color=25d366" alt="Downloads"></a>
    <img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-333?style=flat-square" alt="Windows 10 and 11">
    <img src="https://img.shields.io/badge/made%20with-Rust-333?style=flat-square&logo=rust" alt="Made with Rust">
    <a href="LICENSE"><img src="https://img.shields.io/github/license/Daniel-Geron/Whatsapp-rs?style=flat-square&color=333" alt="License: MIT"></a>
  </p>

  <p>
    <a href="https://github.com/Daniel-Geron/Whatsapp-rs/releases/latest">Download</a> ·
    <a href="#screenshots">Screenshots</a> ·
    <a href="#features">Features</a> ·
    <a href="#building">Build from source</a> ·
    <a href="#your-data">Your data</a> ·
    <a href="#legal">Legal</a>
  </p>
</div>

<p align="center">
  <img src="docs/readme/hero.jpg" alt="WhatsApp-rs in light and dark mode: a chat with a photo, a sticker and a voice message, a group chat with a poll next to the group info panel, and a location message with a map" width="100%">
</p>

## Screenshots

<p align="center">
  <img src="docs/readme/features.jpg" alt="Voice messages with a waveform, a poll with vote counts, the group info panel, the forward window, a location, a message with buttons and a group invitation, the sticker picker, the Create poll dialog, the new chat panel and the start screen with keyboard shortcuts" width="100%">
</p>

<p align="center">
  <img src="docs/readme/light-dark.jpg" alt="The same group chat in light and dark mode" width="100%">
</p>

<sub>All screenshots use the built-in demo mode (`--demo`): the people, numbers and messages are made up.</sub>

> [!WARNING]
> **This is an unofficial client.** It is not made, endorsed or supported by WhatsApp or Meta. WhatsApp's Terms of Service don't allow unofficial clients, so using it may get your account restricted or banned. Read [Legal](#legal) before you use it, and use it at your own risk.

## Why

- **Small and fast.** It starts instantly and idles at a few tens of MB. A WhatsApp Web tab or the official desktop app typically uses several hundred.
- **Everything you use every day:** chats and groups, voice messages, polls, stickers, reactions, replies, photos and files, search, contact and group info, all synced with your phone.
- **Things the official apps don't do:** unlimited pinned chats in your own order, and hidden chats that never notify you.
- **Private.** Your messages stay end-to-end encrypted and are stored only on your own computer. There is no server, account, telemetry or analytics of any kind.

It draws its UI with [egui](https://github.com/emilk/egui) through a small CPU rasterizer into a plain Win32 window. The protocol (pairing, Signal end-to-end encryption, history sync, media) comes from the open-source [`whatsapp-rust`](https://github.com/oxidezap/whatsapp-rust) library.

## Features

**Chatting**
- **Conversations:** bubbles with the time and ✓ / ✓✓ / blue ✓✓ ticks, sender names in group colors, date separators, quoted replies (click one to jump to the original), reactions, *Edited* labels, deleted messages, forwarded messages, large emoji-only messages, color emoji (also inside Hebrew/Arabic text), clickable links with preview cards (title, description and picture), and a preview of a link you're typing that goes out with the message, like on the phone.
- **Send:** text (Enter sends, Shift+Enter adds a line), emoji, **reply** (double-click a message or right-click → Reply), **react**, **edit** (your messages, 15 minutes), **delete for everyone**, and **photos and files**: the **+** button, **Ctrl+V** (a copied image or screenshot, or files copied in Explorer) or **drag and drop** onto the window. A preview opens first, where you can add a caption; Enter sends. Photos go as photos, MP4 videos as videos that play in WhatsApp (with a preview frame, length and size), anything else as a document.
- **Voice messages:** play them in the chat with a waveform you can click to jump, and 1× / 1.5× / 2× speed (faster, but not higher-pitched). With the message box empty, the send button becomes a microphone: click it to **record** one, then send (Enter) or throw it away (Esc).
- **Polls:** see the options, live vote counts and who voted (hover an option), and click to vote. **+** → *Poll* creates one, with one or several answers allowed.
- **Stickers:** stickers in chats show as real images (downloaded once and kept in a local cache). The picker next to the emoji button has a **Stickers** tab with your **favorite stickers from the phone**, the ones you sent recently and the ones you got in chats; click one to send it. Right-click a sticker to add it to or remove it from favorites (favorites added here stay on this computer). Animated stickers play when they come into view (for a few seconds, at least once through) and again when you hover them; in the picker they play while hovered.
- **Star and forward:** right-click a message → *Star* (⋯ → *Starred messages* lists them) or *Forward*. The forward window shows what you're sending, searches chats and contacts, works from the keyboard, and can send a note along.
- **Select several messages:** right-click a message → *Select*, then click more (Shift+click picks everything in between) to **forward, delete, star, copy or save** them together. Esc stops.
- **Pinned messages:** right-click a message → *Pin for everyone*. Pinned messages show in a bar at the top of the chat; click it to jump to them.
- **Contacts and places:** shared contacts show as cards (message them or copy the number), and **+** → *Contact* sends one. Locations show a map picture and open in Google Maps.
- **More message types:** business messages with buttons, lists and products, orders, payments, events, group invitations (with a Join button), channel invitations, scheduled calls, call logs, music, sticker packs, round video messages, photos sent as an album and documents with a caption. View-once messages say to open them on your phone. Anything still unsupported says what type it is.
- **Right-to-left text:** Hebrew and Arabic are right-aligned, and mixed Hebrew/English lines are in the right order.
- **Media, inside the app:** photos and videos show sharp in the chat (downloaded in the background, like on the phone; videos over 16 MB wait for a click), and a copy sent in HD replaces the first, smaller one. Click to open photos, stickers, **videos** (with play/pause, a seek bar, Space and ←/→), **GIFs** (on a loop), **PDFs** and text files in a full-window viewer (the mouse wheel zooms photos); music sent as a file plays in the chat like a voice message. Other files open in their own app. Nothing goes to *Downloads* unless you ask (the viewer's download button, or right-click → *Save to Downloads*). Received programs (`.exe`, scripts, shortcuts…) are never run from a click: they're saved and shown in their folder.
- **Emoji:** the picker has all the single-picture emoji (not yet flags or skin tones) in WhatsApp's categories, with tabs to jump between them and a search box (*heart*, *thumbs*, *party*…); the ones you use show first. Or type `:` and a name in the message box (`:joy`) and pick from the suggestions with Tab or Enter.
- **Hover a message** for a react button beside it and a ⌄ in its corner that opens its menu. The reaction bar shows yours highlighted (click it again to take it back), and **+** reacts with any emoji.
- **Keyboard:** Ctrl+N new chat, Ctrl+Shift+N new group, Ctrl+E archive, Ctrl+Shift+M mute, Ctrl+Shift+U mark as unread / read, Ctrl+Shift+P pin, Ctrl+I contact info, Esc closes the chat, and **Ctrl+/** lists every shortcut (also in the ⋯ menu). Ctrl+Tab / Ctrl+Shift+Tab (or Ctrl+PageDown / PageUp) go to the next or previous chat, Ctrl+F searches in the open chat and Ctrl+Shift+F everywhere, and ↑ in an empty message box edits your last message.
- **Fast scrolling:** click the mouse wheel in a chat and move the mouse up or down (the further, the faster; click again to stop), or hold the wheel and drag.
- **Selectable text:** drag across a message (Hebrew too), double-click a word (and drag on to add words) or triple-click a paragraph, Shift+click to extend, then Ctrl+C or right-click → *Copy*.

**Your chats**
- **Drafts:** text you haven't sent stays in its chat, shows in the chat list and is kept when you restart.
- **Chat list** like WhatsApp Web: pinned chats on top, unread badges, muted and pinned icons, read ticks and a preview of the last message or reaction, *typing…*, an **Archived** folder, the **All / Unread / Groups** filters and search.
- **New chat:** the pencil button next to ⋯ lists your contacts; search by name or number, or start a **new group**.
- **Unlimited pins:** right-click a chat → *Pin chat*. Pins made here are kept on this computer, so there is no limit of 3; chats pinned on your phone show as pinned too. Unpinning one of those also unpins it on the phone. Right-click a pinned chat → *Move up* / *Move down* to put your pins in your own order.
- **Archive and mute:** right-click a chat → *Archive chat* / *Mute notifications* (synced with your phone).
- **Hidden chats:** right-click a chat → *Hide chat*. It leaves the list, its unread count is not shown anywhere, and it never sends a notification. Hidden chats are only on this computer, so your phone is not affected. To see them, open ⋯ → *Hidden chats*; right-click → *Unhide chat* to bring one back.
- **Search** finds chats, contacts you haven't messaged yet and the messages themselves (click a message to jump to it). Type a phone number to start a chat with someone who isn't in your contacts.
- **Online and last seen:** the chat's header says when someone is *online*, or when they were last seen (if they share it).
- **Contact and group info:** click the chat's header. It shows the profile picture, *about* text or group description, recent photos, starred messages, the group's members and admins, and settings: mute, **disappearing messages**, archive, **block / unblock**, **add / remove members** (as an admin) and **exit group**.

**Sync and desktop**
- **Link with a QR code**, like WhatsApp Web (WhatsApp → Linked devices → Link a device). The session is remembered; you only scan once.
- **History sync:** your recent chats and messages come from the phone when you link.
- **Read receipts** are sent when you open a chat (also for messages that came while your PC was asleep or offline), which opens at an *N unread messages* line when you have a lot to catch up on; read state, pins, mutes and archive status stay in sync with your phone.
- **Profile pictures** in full quality, fetched as chats scroll into view and cached for two days.
- **Windows notifications** for new messages, and reactions to yours, while the window is in the background (not for muted, archived or hidden chats). Clicking one brings the window back. You can **mute that chat right from the notification** for 15 minutes, 1 hour, 8 hours, a week or always. Its **Mark as read** button marks the chat read everywhere, your phone included, without opening the app. Choose the **notification sound** in the ⋯ menu: the Windows sound, one of 14 built-in ones or your own `.wav` / `.mp3`. Each chat can also have **its own sound**: right-click it → *Notification sound*, or use the chat's info panel.
- **Background notifications** (optional, ⋯ menu): closing the window keeps the app in the system tray so notifications keep coming, and it starts in the tray when you sign in to Windows. Click the tray icon to reopen it; right-click it to **mute all notifications** for 30 minutes, 1, 3 or 8 hours or until you unmute them, or to quit.
- **Media volume:** a slider in the ⋯ menu for voice messages, audio and videos, separate from notification sounds.
- **Online only while you're here:** contacts see you online while the window is in front, and offline 30 seconds after you switch away, so your phone keeps notifying you as usual.
- **Old media cleans itself up:** videos and files you opened in the app are kept for 30 days after you last opened them (2 GB at most). Your *Downloads* folder is never touched.
- **Unread count in the window title**, e.g. *(3) WhatsApp* (muted, archived and hidden chats don't count).
- **Light, dark or the same as Windows** (⋯ menu), with WhatsApp's colors.
- **Zoom:** Ctrl + / Ctrl − / Ctrl 0, or *Zoom* in the ⋯ menu, makes everything larger or smaller (60–200%); it's remembered.
- Only one window runs; starting it again brings the open one to the front.

Not yet: voice/video calls, status updates, channels, and linking by phone number instead of QR.

## Download

Get `whatsapp.exe` from the [latest release](../../releases/latest) (Windows 10/11, x64). Nothing to install: run it and scan the QR code from inside WhatsApp on your phone (⋮ or Settings → Linked devices → Link a device). The phone's camera app can't read it.

## Building

```powershell
.\build.ps1             # builds target\release\whatsapp.exe (a minute or two)
.\build.ps1 -Dist       # fully optimised, as published: target\dist\whatsapp.exe (about 6 minutes)
.\target\release\whatsapp.exe
.\target\release\whatsapp.exe --demo   # made-up chats, no phone needed
```

`build.ps1` needs Rust and the MSVC C++ build tools. `rust-toolchain.toml` pins the MSVC toolchain, because the protocol library's crypto doesn't build with the GNU one. It also downloads two libraries (checksum-checked) into `vendor\` and changes them a little: the protocol library ([whatsapp-rust](https://crates.io/crates/whatsapp-rust) 0.8.0) gets [one small function](patches/whatsapp-rust-pdo.rs), for asking the phone to re-upload favorite stickers whose links have expired, and the GUI library ([egui](https://crates.io/crates/egui) 0.38.0) gets [text boxes](patches/egui-text.rs) where the mouse works in Hebrew and a double-click selects one word.

Other flags: `--open <name>` opens a chat at startup, and `--theme light|dark|system` overrides the theme for one run. `--demo --notify` shows one made-up notification, `--demo --missed` delivers two messages as if they came while the computer was offline, and `--demo --live` sends made-up messages every 0.7 s, for testing; add `--history` to also get older messages arriving above, and `--jump <text>` to jump to a message after a few seconds. `--english` leaves the Hebrew demo chat out (the README screenshots use it).

## Your data

Everything stays in `%APPDATA%\whatsapp-rs`:

| File | What it is |
|---|---|
| `session-*.db` | the linked-device session (encryption keys); this is what keeps you logged in |
| `chats.json` | chats, contacts and the newest 1,500 messages of each chat |
| `avatars\` | profile pictures |
| `stickers\` | downloaded stickers |
| `audio\` | voice messages you played or recorded |
| `settings.json` | theme, notifications, sounds and volume |
| `sounds\`, `preset-sounds\` | your own notification sounds, and the built-in ones once used |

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
| `src/kinds.rs` | reads the less common message types: contacts, locations, business messages, invitations and more |
| `src/store.rs` | local chats, contacts and messages, saved as JSON |
| `src/app.rs` | the window: QR screen, chat list, conversation, composer, photo viewer |
| `src/links.rs` | finding links in text, fetching link previews |
| `src/media.rs` | image decoding, thumbnails, download paths |
| `src/audio.rs` | voice messages: microphone recording, Opus encoding and decoding, playback |
| `src/sounds.rs` | the built-in notification sounds, synthesized in code |
| `src/sys.rs` | Windows bits: file picker, notifications, tray icon, start with Windows, single instance |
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
