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
- **Send:** text (Enter sends, Shift+Enter adds a line), emoji, **reply** (double-click a message or right-click → Reply), **react**, **edit** (your messages, 15 minutes), **delete for everyone**, and **photos and files**: the **+** button, **Ctrl+V** (a copied image or screenshot, or files copied in Explorer) or **drag and drop** onto the window. A preview opens first, where you can add a caption; Enter sends. Photos go as photos, MP4 videos as videos that play in WhatsApp (with a preview frame, length and size), MP3, M4A, AAC and Opus files as audio that plays on the phone, anything else as a document. **+** → *Document* sends everything as a file, so photos keep their full quality. The **①** button there sends a photo or video as **view once**, as on the phone: they can open it once, and your copy says *Opened* when they have.
- **Formatting, as in WhatsApp:** `*bold*`, `_italic_`, `~strikethrough~`, `` `inline code` `` and ` ```monospace``` `, and lines that start with `> ` (a quote), `- ` or `* ` (a bulleted list) or `1. ` (a numbered list). Messages show it the way the phone does, and so does the message box while you type (the marks stay, fainter). Pick words in the message box for a bar of buttons that put the marks on or take them off, or use Ctrl+B / Ctrl+I / Ctrl+Shift+X. A new line in a list starts the next item, and on an empty item it ends the list.
- **Voice messages:** play them in the chat with a waveform you can click to jump, and 1× / 1.5× / 2× speed (faster, but not higher-pitched). When one ends, the next voice message right after it plays, and the sender sees that you listened (the blue microphone), as on the phone. With the message box empty, the send button becomes a microphone: click it to **record** one, then send (Enter) or throw it away (Esc).
- **More in the + menu, as on the phone:** *Camera* takes a photo with your webcam (Space or the round button), which then waits in the preview for a caption. *Audio* sends music and other recordings. *Location* sends where you are (from Windows' location service), a place you search for, or a map link you paste (Google Maps, Apple Maps, Waze, OpenStreetMap) or coordinates, with a map from OpenStreetMap to check it first. *Event* creates an event with a name, a day and time (and an end, if you like), a place and a description; people answer *Going* on their phones. *New sticker* makes a sticker from any picture: the whole picture, or its middle cut square.
- **Polls:** see the options, live vote counts and who voted (hover an option), and click to vote. **+** → *Poll* creates one, with one or several answers allowed.
- **Stickers:** stickers in chats show as real images (downloaded once and kept in a local cache). The emoji button's picker opens on **Stickers**: the ones you sent **recently** first, then your **favorite stickers from the phone**, then others from your chats; click one to send it. Drag the *Stickers* and *Emoji* tabs to swap them, and the picker opens on whichever is first. Right-click a sticker to add it to or remove it from favorites (favorites added here stay on this computer). Animated stickers play when they come into view (for a few seconds, at least once through) and again when you hover them; in the picker they play while hovered.
- **Star and forward:** right-click a message → *Star* (the ☆ on the left bar lists them all; a chat's info panel lists just that chat's) or *Forward*. The forward window shows what you're sending, searches chats and contacts, works from the keyboard, and can send a note along. Messages that came from someone else say *Forwarded* at the top (*Forwarded many times* after five or more forwards), as on the phone; a message you wrote yourself doesn't when you forward it.
- **Select several messages:** right-click a message → *Select*, then click more (Shift+click picks everything in between) to **forward, delete, star, copy or save** them together. Esc stops.
- **Pinned messages:** right-click a message → *Pin for everyone*. Pinned messages show in a bar at the top of the chat; click it to jump to them.
- **Contacts and places:** shared contacts show as cards (message them or copy the number), and **+** → *Contact* sends one. Locations show a map picture and open in Google Maps; **+** → *Location* sends one.
- **More message types:** business messages with buttons, lists and products, orders, payments, events, group invitations (with a Join button), channel invitations, scheduled calls, call logs, music, sticker packs, round video messages, photos sent as an album and documents with a caption. View-once photos, videos and voice messages show as ① *Photo*, ① *Video* or ① *Voice message* and open only on your phone, as on WhatsApp Web. Anything still unsupported says what type it is.
- **Right-to-left text:** Hebrew and Arabic are right-aligned, and mixed Hebrew/English lines are in the right order.
- **Media, inside the app:** photos and videos show sharp in the chat (downloaded in the background, like on the phone; videos over 16 MB wait for a click), and a copy sent in HD replaces the first, smaller one. Click to open photos, stickers, **videos** (with play/pause, a seek bar, Space and ←/→), **GIFs** (on a loop), **PDFs** and text files in a full-window viewer (the mouse wheel zooms photos); music sent as a file plays in the chat like a voice message. Other files open in their own app. Nothing goes to *Downloads* unless you ask (the viewer's download button, or right-click → *Save to Downloads*). **Copy a photo or sticker** with right-click → *Copy image*, or **Ctrl+C** while it's open (a profile picture shown big too), and paste it anywhere; stickers keep their see-through background. Received programs (`.exe`, scripts, shortcuts…) are never run from a click: they're saved and shown in their folder.
- **Emoji:** the picker has all the single-picture emoji (not yet flags or skin tones) in WhatsApp's categories, with tabs to jump between them and a search box (*heart*, *thumbs*, *party*…); the ones you use show first. Or type `:` and a name in the message box (`:joy`) and pick from the suggestions with Tab or Enter.
- **Hover a message** for a react button beside it and a ⌄ in its corner that opens its menu. The reaction bar shows yours highlighted (click it again to take it back), and **+** reacts with any emoji. **Click the reactions under a message** to see who reacted with what (a tab per emoji), and click your own to take it back.
- **Message info:** right-click a message of yours → *Message info* shows when it was delivered and read (and played, for a voice message); in a group, who has read it and who has only got it, with the times.
- **Keyboard:** Ctrl+N new chat, Ctrl+Shift+N new group, Ctrl+E archive, Ctrl+Shift+M mute, Ctrl+Shift+U mark as unread / read, Ctrl+Shift+P pin, Ctrl+I contact info, Esc closes the chat, and **Ctrl+/** lists every shortcut (also in the ⋮ menu and Settings). Ctrl+Tab / Ctrl+Shift+Tab (or Ctrl+PageDown / PageUp) go to the next or previous chat, Ctrl+F searches in the open chat and Ctrl+Shift+F everywhere, ↑ in an empty message box edits your last message, and **Ctrl+B / Ctrl+I / Ctrl+Shift+X** make the words picked in the message box *bold*, _italic_ or ~strikethrough~.
- **Fast scrolling:** click the mouse wheel in a chat and move the mouse up or down (the further, the faster; click again to stop), or hold the wheel and drag.
- **Selectable text:** drag across a message (Hebrew too), double-click a word (and drag on to add words) or triple-click a paragraph, Shift+click to extend, then Ctrl+C or right-click → *Copy*.

**Your chats**
- **Laid out like WhatsApp:** a bar on the left switches between **Chats**, **Calls** and **Status** (with a badge for unread chats and missed calls, and a dot for new status updates), with **Starred** and **Archived** below and **Settings** and your **Profile** at the bottom. Each chat has its own **⋮ menu** in its header: contact or group info, select messages, mute, disappearing messages, favourites, close, block, clear and delete.
- **Drafts:** text you haven't sent stays in its chat, shows in the chat list and is kept when you restart.
- **Chat list** like WhatsApp Web: pinned chats on top, unread badges (with an **@** when someone mentioned you), muted and pinned icons, read ticks and a preview of the last message or reaction, *typing…*, an **Archived** folder, the **All / Unread / Favourites / Groups** filters and search.
- **Status updates:** the **Status** tab lists your contacts' updates from the last 24 hours, new ones first. Click one to watch them full screen, one after another: photos, videos and text on its color, with a bar per update, ←/→ or the side arrows to skip, Space to pause and a box to reply (the reply goes to your chat with them). They see that you viewed it, as on the phone. **Post your own** with **+**: a **text** status on a colour you pick, or **photos and videos** with a caption. It goes to the people your status privacy on the phone allows (*My contacts*, *My contacts except…* or *Only share with…*); with a list this app can't apply (close friends), it says so instead of guessing. When you watch your own, the 👁 count at the bottom shows **who viewed it** and when.
- **Favourites:** right-click a chat → *Add to favourites* (synced with your phone), then the **Favourites** filter shows just those.
- **New chat:** the pencil button next to ⋮ lists your contacts; search by name or number, or start a **new group**.
- **Unlimited pins:** right-click a chat → *Pin chat*. Pins made here are kept on this computer, so there is no limit of 3; chats pinned on your phone show as pinned too. Unpinning one of those also unpins it on the phone. Right-click a pinned chat → *Move up* / *Move down* to put your pins in your own order.
- **Archive and mute:** right-click a chat → *Archive chat* / *Mute notifications* for 8 hours, a week or always (synced with your phone).
- **Clear and delete chats:** right-click a chat → *Clear chat* (its messages go, starred ones stay if you like) or *Delete chat*, on this computer and your phone.
- **Reply privately:** right-click someone's message in a group → *Reply privately* opens your chat with them, quoting it.
- **Hidden chats:** right-click a chat → *Hide chat*. It leaves the list, its unread count is not shown anywhere, and it never sends a notification. Hidden chats are only on this computer, so your phone is not affected. To see them, open ⋮ → *Hidden chats* (or Settings → Chats); right-click → *Unhide chat* to bring one back.
- **Search** finds chats, contacts you haven't messaged yet and the messages themselves (click a message to jump to it). Type a phone number to start a chat with someone who isn't in your contacts.
- **Online and last seen:** a green dot on someone's picture in the chat list while they're online, and the chat's header says *online* or when they were last seen (if they share it). The dots can be turned off in *Settings → Chat settings → Online dots*; the header still says *online*.
- **Profile pictures:** click one (in the chat list, the info panel or a group's member list) to see it full size, with buttons to message or call. **Profile** (your picture at the bottom left) shows yours: **change it** to a photo from your PC (cropped to a square) or remove it, and **edit your name and about** with the pencils. Group admins can change or remove the **group picture** from the group's info panel.
- **Contact and group info:** click the chat's header. It shows the profile picture, *about* text or group description, starred messages, the group's members and admins, and settings: mute, favourite, **disappearing messages**, archive, clear chat, **block / unblock**, delete chat, **add / remove members** (as an admin) and **exit group**. **Media, links and docs** opens every photo and video (by month), document and link shared in the chat. Group admins can **rename the group**, **edit its description**, **make or dismiss admins** (right-click a member) and copy the group's **invite link** (right-click it for a new one, so the old link stops working).

**Calls**
- **Voice and video calls** with people (not groups yet): the phone and camera buttons in the chat's header, in their info panel or on their profile picture. Calls use your default microphone, speakers and webcam.
- **Incoming calls** ring with a card at the top of the window (and a Windows notification with *Answer* / *Decline* when the window is in the background): decline, answer with voice, or answer with video.
- **During a call:** a full-window screen with their picture or video and yours in the corner, mute (the ring around it shows your mic level), camera on/off and hang up. Minimize it to a small green bar at the top and keep chatting. Either side can turn the camera on mid-call.
- Calls show up in the chat (*Voice call · 2:31*, *Missed video call*), and a call answered on your phone stops ringing here.
- **Calls tab:** your call history, also the calls made or missed on your phone: who, incoming ↙ or outgoing ↗ (red when missed), how long, and when, with a button to call back; several in a row are one line with a count. A badge on the tab counts missed calls. **New call** (the phone with a +) lists your contacts with voice and video buttons.

**Sync and desktop**
- **Link with a QR code**, like WhatsApp Web (WhatsApp → Linked devices → Link a device), **or with your phone number**: *Log in with phone number instead* shows a code to type on the phone (Link a device → *Link with phone number instead*), for when the scanner won't read the screen. The session is remembered; you only link once.
- **History sync:** your recent chats and messages come from the phone when you link.
- **Read receipts** are sent when you open a chat (also for messages that came while your PC was asleep or offline), which opens at an *N unread messages* line when you have a lot to catch up on; read state, pins, mutes and archive status stay in sync with your phone.
- **Profile pictures** in full quality, fetched as chats scroll into view and cached for two days.
- **Windows notifications** for new messages, and reactions to yours, while the window is in the background (not for muted, archived or hidden chats). Clicking one brings the window back. You can **reply right from the notification** (type in its box and click the arrow; the chat counts as read), or **mute that chat** from it for 15 minutes, 1 hour, 8 hours, a week or always. Its **Mark as read** button marks the chat read everywhere, your phone included, without opening the app. **Settings → Notifications** turns message and reaction notifications on or off, hides the message text (*Show previews*), and picks the **sound**: the Windows sound, one of 14 built-in ones or your own `.wav` / `.mp3`. Each chat can also have **its own sound**: right-click it → *Notification sound*, or use the chat's info panel.
- **Settings → Privacy:** who sees your last seen and online, profile photo and about, who can add you to groups, read receipts, and your **blocked contacts** (add or unblock them), the same settings as on the phone. It also shows who sees your status (change that on the phone).
- **Background notifications** (optional, Settings → Notifications): closing the window keeps the app in the system tray so notifications keep coming, and it starts in the tray when you sign in to Windows. Click the tray icon to reopen it; right-click it to **mute all notifications** for 30 minutes, 1, 3 or 8 hours or until you unmute them, or to quit.
- **Media volume:** a slider in Settings → Chats for voice messages, audio and videos, separate from notification sounds.
- **Online only while you're here:** contacts see you online while the window is in front, and offline 30 seconds after you switch away, so your phone keeps notifying you as usual.
- **Old media cleans itself up:** videos and files you opened in the app are kept for 30 days after you last opened them (2 GB at most). Your *Downloads* folder is never touched.
- **Unread count in the window title**, e.g. *(3) WhatsApp* (muted, archived and hidden chats don't count).
- **Light, dark or the same as Windows** (Settings → Chats), with WhatsApp's colors.
- **Zoom:** Ctrl + / Ctrl − / Ctrl 0, or *Zoom* in Settings → Chats, makes everything larger or smaller (60–200%); it's remembered.
- **Enter is send** (Settings → Chats) can be turned off, so Enter adds a line and Ctrl+Enter sends.
- Only one window runs; starting it again brings the open one to the front.

Not yet: group calls, channels, and status for close friends or custom lists.

## Download

Get `whatsapp.exe` from the [latest release](../../releases/latest) (Windows 10/11, x64). Nothing to install: run it and scan the QR code from inside WhatsApp on your phone (⋮ or Settings → Linked devices → Link a device). The phone's camera app can't read it; if scanning doesn't work, click *Log in with phone number instead* and type the code it shows on your phone.

## Building

```powershell
.\build.ps1             # builds target\release\whatsapp.exe (a minute or two)
.\build.ps1 -Dist       # fully optimised, as published: target\dist\whatsapp.exe (about 6 minutes)
.\target\release\whatsapp.exe
.\target\release\whatsapp.exe --demo   # made-up chats, no phone needed
```

`build.ps1` needs Rust and the MSVC C++ build tools. `rust-toolchain.toml` pins the MSVC toolchain, because the protocol library's crypto doesn't build with the GNU one. It also downloads two libraries (checksum-checked) into `vendor\` and changes them a little: the protocol library ([whatsapp-rust](https://crates.io/crates/whatsapp-rust) 0.8.0) gets [one small function](patches/whatsapp-rust-pdo.rs), for asking the phone to re-upload favorite stickers whose links have expired, and the GUI library ([egui](https://crates.io/crates/egui) 0.38.0) gets [text boxes](patches/egui-text.rs) where the mouse works in Hebrew and a double-click selects one word.

Other flags: `--open <name>` opens a chat at startup, and `--theme light|dark|system` overrides the theme for one run. `--demo --notify` shows one made-up notification, `--demo --missed` delivers two messages as if they came while the computer was offline, and `--demo --live` sends made-up messages every 0.7 s, for testing; add `--history` to also get older messages arriving above, and `--jump <text>` to jump to a message after a few seconds. `--english` leaves the Hebrew demo chat out (the README screenshots use it).

**UI tests without a window:** with `--demo`, setting `WRS_HEADLESS=<folder>` runs the app with no window at all, driven by `WRS_SCRIPT` (steps like `1:c:300,200;2:t:hello;2.5:k:Enter;3:s:sent;4:q`, i.e. seconds, then click / type / key / save a screenshot / quit; see `Script` in `src/backend.rs`). Screenshots are saved as PNGs in that folder, and what would have reached the PC (links and files opened, the clipboard, notifications, sounds, file dialogs) is written to text files there instead. Settings and chats go to a fresh folder inside it, and the microphone and webcam are never opened.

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

**Log out** in the ⋮ menu or Settings unlinks this computer from your phone and deletes the session and messages. Removing this computer under *Linked devices* on the phone does the same the next time the app connects.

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
| `src/app/panels.rs` | the left bar, Calls, Status, Settings and Profile pages, media of a chat, menu items |
| `src/app/attach.rs` | the + menu's Camera, Location, Event and New sticker windows |
| `src/place.rs` | places to send: Windows' location service, map links, OpenStreetMap search and map tiles |
| `src/links.rs` | finding links in text, fetching link previews |
| `src/media.rs` | image decoding, thumbnails, download paths |
| `src/audio.rs` | voice messages: microphone recording, Opus encoding and decoding, playback |
| `src/call.rs` | call audio: microphone and speakers at 16 kHz, Opus for the call, ring tones |
| `src/camera.rs` | call video and *Camera* photos: the webcam and Windows' H.264 encoder and decoder (Media Foundation) |
| `src/net/calls.rs` | placing, answering and ending calls through the protocol library |
| `src/sounds.rs` | the built-in notification sounds, synthesized in code |
| `src/sys.rs` | Windows bits: file picker, notifications, tray icon, start with Windows, single instance |
| `src/theme.rs` | WhatsApp colors, fonts, egui style |
| `src/bidi.rs` | right-to-left text layout for egui |
| `src/backend.rs`, `src/raster.rs` | the winit + softbuffer runner (and a window-less one for UI tests) and the CPU rasterizer |
| `src/demo.rs` | the `--demo` data |

## Legal

- **Not affiliated with WhatsApp or Meta.** WhatsApp-rs is an independent, unofficial project. It is not made, sponsored, endorsed or supported by WhatsApp LLC or Meta Platforms, Inc.
- **Trademarks.** "WhatsApp" is a trademark of WhatsApp LLC. It is used here only to say which service this client connects to. The app's icon is an original drawing (a generic chat bubble, drawn in code); no WhatsApp logos, images, sounds or other assets are included.
- **No WhatsApp code.** This repository contains no code from WhatsApp's apps. It talks to WhatsApp's servers through the independent, MIT-licensed [`whatsapp-rust`](https://github.com/oxidezap/whatsapp-rust) library, which implements the multi-device protocol that WhatsApp Web uses.
- **Terms of Service.** WhatsApp's [Terms of Service](https://www.whatsapp.com/legal/terms-of-service) don't allow accessing the service through unofficial apps. Linking this client is your own decision, and WhatsApp may restrict or ban accounts that use it. Don't use it for spam, bulk or automated messaging.
- **Your data.** Messages are end-to-end encrypted between your phone, your contacts and this computer, and are stored only in `%APPDATA%\whatsapp-rs`. Nothing is sent anywhere else: there are no analytics, telemetry or third-party servers. The one exception is **+** → *Location*: a place search goes to OpenStreetMap's search (Nominatim), and the map of the place you pick is drawn from OpenStreetMap's map tiles, only when you use it.
- **No warranty.** The software is provided "as is", under the [MIT License](LICENSE). The authors are not responsible for any loss of data, account restrictions or other damage from using it.
