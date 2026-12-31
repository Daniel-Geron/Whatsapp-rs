//! The connection to WhatsApp: runs the protocol library on a small Tokio runtime, turns its
//! events into plain [`Net`] values for the UI thread, and runs the UI's commands.

use crate::store::{Kind, Media, Msg, Quote, Status};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use whatsapp_rust::download::{DownloadLimits, Downloadable, MediaType};
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore_binary::JidExt;
use whatsapp_rust::types::events::Event;
use whatsapp_rust::types::presence::{ChatActivity, PresenceStatus, ReceiptType};
use whatsapp_rust::{ProfilePictureRequest, ProfilePictureTarget, ProfilePictureType, UploadOptions};

mod calls;
pub use calls::{CallNet, End, Phase, VideoEnds};

/// Where status updates come from.
pub const STATUS: &str = "status@broadcast";

/// What the UI learns from the network.
pub enum Net {
    Qr(String),
    /// The QR codes ran out without a scan; a click gets new ones.
    QrExpired,
    /// The code to type on the phone to link by phone number, or why there's none.
    PairCode(Result<String, String>),
    /// The favourite chats, in the phone's order (the whole list each time).
    Favorites(Vec<String>),
    Connected,
    Disconnected,
    LoggedOut(String),
    Me { pn: String, lid: String, name: String },
    /// New or changed messages (chat id as received, may be a LID).
    Items { items: Vec<(String, Item)>, live: bool },
    /// Messages that came while this computer was offline (asleep, closed, no network),
    /// delivered all at once when it connects again.
    Missed(Vec<(String, Item)>),
    History(Box<History>),
    /// Messages got, read or played by `who` (a user JID; empty for the server's own "sent")
    /// at `ts` (Unix seconds).
    Receipt { chat: String, ids: Vec<String>, status: Status, who: String, ts: i64 },
    Typing { chat: String, who: String, on: bool },
    /// Someone came online or went offline (with when, if they share their last seen).
    Presence { who: String, online: bool, last_seen: Option<i64> },
    Contact { jid: String, name: String },
    PushName { jid: String, name: String },
    /// A sticker finished downloading into the sticker cache (or failed).
    StickerFile { hash: String, ok: bool },
    /// The phone uploaded a sticker again (asked for after every copy of it failed):
    /// a fresh encoded sticker message to download it from.
    StickerReuploaded { hash: String, proto: Vec<u8> },
    /// A sticker was favorited or unfavorited on the phone.
    FavSticker { hash: String, proto: Vec<u8>, ts: i64, on: bool },
    /// The phone's favorite stickers were fetched.
    StickersSynced,
    /// A message was deleted for me on another device.
    DeletedForMe { chat: String, id: String },
    Lid { lid: String, pn: String },
    Groups(Vec<(String, String)>),
    ChatMeta { jid: String, meta: Meta },
    /// Our send finished: (chat, id, ok).
    Sent { chat: String, id: String, error: Option<String> },
    Downloaded { chat: String, id: String, result: Result<PathBuf, String> },
    /// `Ok(None)`: no picture (or it's hidden); `Err`: couldn't be fetched.
    Avatar { jid: String, bytes: Result<Option<Vec<u8>>, ()> },
    /// Full-size image bytes for the viewer (or for copying the picture).
    Image { chat: String, id: String, result: Result<Vec<u8>, String> },
    /// A picture went on the clipboard (or couldn't).
    ImageCopied(Result<(), String>),
    /// The sound of the video in the viewer, decoded.
    VideoAudio { id: String, pcm: crate::audio::Pcm },
    /// A voice / audio message, downloaded and decoded for playing.
    Audio { chat: String, id: String, result: Result<crate::audio::Pcm, String> },
    /// About / group details for the info panel.
    Info { chat: String, info: ChatInfo },
    /// A group we created (id, subject).
    GroupCreated { jid: String, subject: String },
    Error(String),
    /// Something about a call.
    Call(CallNet),
    /// Your photo ("") or a group's was changed (the new JPEG; None = removed), or why not.
    Picture { target: String, result: Result<Option<Vec<u8>>, String> },
    /// A call from the phone's call history; `peers` are who it may have been with (the
    /// UI picks the one that isn't you).
    CallLog { rec: crate::store::CallRec, peers: Vec<String> },
    /// Your privacy settings: (category, value) as WhatsApp names them ("last", "contacts").
    Privacy(Vec<(String, String)>),
    /// Your blocked contacts.
    Blocked(Vec<String>),
    /// A group's invite link, or why not.
    InviteLink { chat: String, result: Result<String, String> },
    /// Your name or about was changed (true: the about), or why not.
    ProfileSaved { about: bool, result: Result<String, String> },
}

/// What the contact / group info panel shows beyond the store.
#[derive(Clone, Default, Debug)]
pub struct ChatInfo {
    /// The contact's "about" text.
    pub about: String,
    pub description: String,
    /// Group members: (jid, admin).
    pub members: Vec<(String, bool)>,
    /// Disappearing messages timer (seconds, 0 = off), when the server says.
    pub ephemeral: Option<u32>,
    pub blocked: bool,
    /// Group creation time (unix secs).
    pub created: i64,
}

/// Something done to a chat (synced to the phone where WhatsApp syncs it).
#[derive(Clone, Debug)]
pub enum ChatAct {
    Archive(bool),
    /// Mute until this time (-1 = always, 0 = unmute).
    Mute(i64),
    Block(bool),
    Leave,
    Add(Vec<String>),
    Remove(String),
    /// Disappearing messages timer in seconds (0 = off).
    Ephemeral(u32),
    Star { id: String, sender: String, from_me: bool, on: bool },
    /// Pin a message for everyone in the chat (for 7 days) or unpin it.
    PinMsg { id: String, sender: String, from_me: bool, on: bool },
    /// Join the group (the chat this is done to) with an invitation from `admin`.
    Join { code: String, expires: i64, admin: String },
    /// Rename the group.
    Subject(String),
    /// Change the group's description ("" removes it).
    Description(String),
    /// Make a member an admin (true) or dismiss them as admin.
    Admin(String, bool),
    /// Delete a message on this device and the phone, not for anyone else.
    DeleteForMe { id: String, sender: String, from_me: bool, ts: i64 },
    /// Mark a chat read or unread on every device (the phone keeps its own unread mark).
    /// `last` is the chat's newest message: (id, sender, from_me, ts).
    MarkRead { read: bool, last: Option<(String, String, bool, i64)> },
    /// Clear the chat's messages on every device (the chat stays); `last` as above.
    Clear { keep_starred: bool, last: Option<(String, String, bool, i64)> },
    /// Delete the chat on every device.
    Delete { last: Option<(String, String, bool, i64)> },
}

pub enum Meta {
    Pinned(i64),
    Archived(bool),
    Muted(i64),
    Read(bool),
    /// Cleared up to this time (unix secs) on another device.
    Cleared(i64),
    /// Deleted up to this time on another device.
    Deleted(i64),
}

pub enum Item {
    New(Msg),
    React { target: String, who: String, emoji: String },
    Edit { target: String, text: String },
    Revoke { target: String },
    /// A message was pinned for everyone (until then) or unpinned (`until` 0).
    Pinned(crate::store::PinnedMsg),
    /// The HD copy of a photo or video sent before it (WhatsApp sends a small one first).
    Hd { target: String, msg: Box<Msg> },
    /// An encrypted poll vote: (poll id, voter, payload, iv). Decrypted with the poll's secret.
    PollVote { target: String, voter: String, payload: Vec<u8>, iv: Vec<u8> },
    /// A poll vote as option hashes (SHA-256 of the option names).
    PollChoice { target: String, voter: String, hashes: Vec<Vec<u8>> },
}

#[derive(Default)]
pub struct History {
    pub chats: Vec<HistChat>,
    pub items: Vec<(String, Item)>,
    pub push_names: Vec<(String, String)>,
    pub lids: Vec<(String, String)>,
    pub progress: Option<u32>,
}

pub struct HistChat {
    pub id: String,
    pub name: String,
    pub unread: u32,
    pub marked_unread: bool,
    pub pinned: i64,
    pub archived: bool,
    pub muted_until: i64,
    pub ts: i64,
}

/// Handle the UI holds. Cheap to call from the UI thread: every network operation runs on the
/// runtime and reports back through the channel.
pub struct Conn {
    rt: tokio::runtime::Runtime,
    client: Arc<Mutex<Option<Arc<Client>>>>,
    tx: Sender<Net>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Your contacts, for posting a status (who may see it is narrowed by your status
    /// privacy, synced from the phone).
    status_contacts: Arc<Mutex<Vec<String>>>,
}

/// Uploads media, waiting and trying again (2, 5 and 10 s later) when WhatsApp's media
/// servers are busy or down for a moment (5xx, 429, network errors), as the phone does.
async fn upload(client: &Client, data: Vec<u8>, kind: MediaType) -> Result<whatsapp_rust::upload::UploadResponse, String> {
    let waits = [2, 5, 10];
    let mut attempt = 0;
    loop {
        match client.upload(data.clone(), kind, UploadOptions::new()).await {
            Ok(up) => return Ok(up),
            Err(e) => {
                let e = e.to_string();
                let status = upload_status(&e);
                let transient = status.is_none_or(|s| s >= 500 || s == 429 || s == 408);
                if transient && attempt < waits.len() {
                    log::warn!("upload attempt {} failed ({}), trying again", attempt + 1, status.map_or("network".to_string(), |s| s.to_string()));
                    tokio::time::sleep(std::time::Duration::from_secs(waits[attempt])).await;
                    attempt += 1;
                    continue;
                }
                log::warn!("upload failed: {}", short_error(&e));
                return Err(match status {
                    Some(s) if s >= 500 => format!("WhatsApp's media servers are having trouble (error {s}). Try again in a few minutes."),
                    Some(s) => format!("WhatsApp didn't accept the upload (error {s})."),
                    None => format!("Couldn't upload: {}", short_error(&e)),
                });
            }
        }
    }
}

/// The ticks a message of yours earned, from the per-person receipts a history sync carries:
/// the least anyone got to (in a group, blue only once everyone listed has read it).
fn receipts_status(receipts: &[wa::UserReceipt]) -> Option<Status> {
    receipts
        .iter()
        .map(|u| {
            if u.played_timestamp.is_some() {
                Status::Played
            } else if u.read_timestamp.is_some() {
                Status::Read
            } else if u.receipt_timestamp.is_some() {
                Status::Delivered
            } else {
                Status::Sent
            }
        })
        .min()
}

/// The HTTP status in an upload error ("Upload failed 503 body=...").
fn upload_status(e: &str) -> Option<u16> {
    let rest = &e[e.find("Upload failed ")? + 14..];
    rest.get(..3)?.parse().ok()
}

/// An error made fit for a notice: the first line, without any server page attached, at
/// most 200 characters.
pub fn short_error(e: &str) -> String {
    let e = e.split(" body=").next().unwrap_or(e);
    let e = e.split(['<', '\n']).next().unwrap_or(e).trim();
    if e.chars().count() > 200 { format!("{}…", e.chars().take(200).collect::<String>()) } else { e.to_string() }
}

/// Whether the app wants to show as online (read when the connection comes up).
static WANT_ONLINE: AtomicBool = AtomicBool::new(true);

fn jid_str(j: &Jid) -> String {
    j.to_non_ad_string()
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Conn {
    pub fn start(tx: Sender<Net>, wake: Arc<dyn Fn() + Send + Sync>) -> Conn {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("wa-net")
            .enable_all()
            .build()
            .expect("tokio runtime");
        let conn = Conn { rt, client: Arc::new(Mutex::new(None)), tx, wake, status_contacts: Arc::default() };
        conn.connect();
        conn
    }

    fn connect(&self) {
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        let slot = self.client.clone();
        self.rt.spawn(async move {
            let emit = {
                let tx = tx.clone();
                let wake = wake.clone();
                move |n: Net| {
                    let _ = tx.send(n);
                    wake();
                }
            };
            let db = crate::store::session_db();
            let store = match SqliteStore::open(db.to_string_lossy().as_ref()).await {
                Ok(s) => s,
                Err(e) => {
                    emit(Net::Error(format!("Can't open the session database: {e}")));
                    return;
                }
            };
            let em = emit.clone();
            let bot = Bot::builder()
                .with_backend(store)
                .on_event(move |ev, client| {
                    let em = em.clone();
                    async move { handle_event(ev, client, em).await }
                })
                .build()
                .await;
            let bot = match bot {
                Ok(b) => b,
                Err(e) => {
                    emit(Net::Error(format!("Can't start: {e}")));
                    return;
                }
            };
            *slot.lock().unwrap() = Some(bot.client());
            let _ = bot.run().await;
            emit(Net::Disconnected);
        });
    }

    fn client(&self) -> Option<Arc<Client>> {
        self.client.lock().unwrap().clone()
    }

    /// A fresh message id (the same format WhatsApp uses).
    pub fn new_id(&self) -> Option<String> {
        self.client().map(|c| c.generate_message_id().to_string())
    }

    pub fn send_text(&self, chat: String, id: String, text: String, quote: Option<(Quote, bool)>, mentions: Vec<String>, link: Option<crate::store::LinkPreview>, ephemeral: u32) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let mut ctx = wa::ContextInfo::default();
            if let Some((q, _from_me)) = &quote {
                ctx.stanza_id = Some(q.id.clone());
                if !q.sender.is_empty() {
                    ctx.participant = Some(q.sender.clone());
                }
                // a private reply to a group message says which group
                if !q.chat.is_empty() {
                    ctx.remote_jid = Some(q.chat.clone());
                }
                let mut quoted = wa::Message::default();
                quoted.conversation = Some(q.text.clone());
                ctx.quoted_message = MessageField::some(quoted);
            }
            ctx.mentioned_jid = mentions;
            let msg = if quote.is_some() || !ctx.mentioned_jid.is_empty() { wa::Message::text_with_context(text, ctx) } else { wa::Message::text(text) };
            let msg = match link {
                Some(l) => with_link_preview(msg, &l),
                None => msg,
            };
            let error = send_with_id(&client, &chat, id.clone(), msg, ephemeral).await.err();
            let _ = tx.send(Net::Sent { chat, id, error });
            wake();
        });
    }

    /// Uploads a file and sends it as a photo (images) or a document. `once`: a photo or video
    /// they can open only once.
    pub fn send_file(&self, chat: String, id: String, path: PathBuf, caption: String, ephemeral: u32, how: SendAs) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        let contacts = self.status_contacts.lock().unwrap().clone();
        self.rt.spawn(async move {
            let r: Result<(), String> = async {
                let msg = media_message(&client, &path, &caption, &tx, how == SendAs::Document).await?;
                let msg = if how == SendAs::Once { view_once(msg) } else { msg };
                // let the UI show the real media message (thumbnail, file name) right away
                if let Some(Item::New(mut local)) = convert(&msg, id.clone(), true, String::new(), String::new(), now()) {
                    local.status = Status::Pending;
                    // the file is right here: opening it or showing the photo needs no download
                    if let Some(md) = local.media.as_mut() {
                        md.local = Some(path.clone());
                    }
                    let _ = tx.send(Net::Items { items: vec![(chat.clone(), Item::New(local))], live: false });
                    wake();
                }
                if chat == STATUS {
                    post_status(&client, &id, msg, contacts).await
                } else {
                    send_with_id(&client, &chat, id.clone(), msg, ephemeral).await
                }
            }
            .await;
            let _ = tx.send(Net::Sent { chat, id, error: r.err() });
            wake();
        });
    }

    /// Who sees your status updates, as set on the phone ("My contacts", …), once known.
    pub fn status_audience(&self) -> Option<String> {
        use wa::sync_action_value::status_privacy_action::StatusDistributionMode as M;
        let a = self.client()?.status().audience()?;
        let n = a.user_jid.len();
        let people = if n == 1 { "1 contact".to_string() } else { format!("{n} contacts") };
        Some(match a.mode.map(|m| m.as_known()) {
            Some(Some(M::ALLOW_LIST)) => format!("Only share with {people}"),
            Some(Some(M::DENY_LIST)) => format!("My contacts except {people}"),
            Some(Some(M::CONTACTS)) => "My contacts".into(),
            None if n == 0 => "My contacts".into(),
            Some(Some(M::CLOSE_FRIENDS)) => "Close friends".into(),
            _ => "A custom list".into(),
        })
    }

    /// Who you post a status for: your contacts (your status privacy narrows it).
    pub fn set_status_contacts(&self, contacts: Vec<String>) {
        *self.status_contacts.lock().unwrap() = contacts;
    }

    /// Posts a text status on a coloured background (0xAARRGGBB).
    pub fn post_text_status(&self, id: String, text: String, argb: u32) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        let contacts = self.status_contacts.lock().unwrap().clone();
        self.rt.spawn(async move {
            let mut t = wa::message::ExtendedTextMessage::default();
            t.text = Some(text);
            t.background_argb = Some(argb);
            t.text_argb = Some(0xFFFF_FFFF);
            t.font = Some(wa::message::extended_text_message::FontType::SYSTEM);
            let mut msg = wa::Message::default();
            msg.extended_text_message = MessageField::some(t);
            if let Some(Item::New(mut local)) = convert(&msg, id.clone(), true, String::new(), String::new(), now()) {
                local.status = Status::Pending;
                let _ = tx.send(Net::Items { items: vec![(STATUS.to_string(), Item::New(local))], live: false });
                wake();
            }
            let r = post_status(&client, &id, msg, contacts).await;
            let _ = tx.send(Net::Sent { chat: STATUS.to_string(), id, error: r.err() });
            wake();
        });
    }

    pub fn react(&self, chat: String, target: String, sender: String, from_me: bool, emoji: String) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let Ok(chat_jid) = chat.parse::<Jid>() else { return };
            let mut key = wa::MessageKey::default();
            key.remote_jid = Some(chat.clone());
            key.from_me = Some(from_me);
            key.id = Some(target);
            if chat_jid.is_group() && !from_me && !sender.is_empty() {
                key.participant = Some(sender);
            }
            if let Err(e) = client.send_reaction_raw(chat_jid, key, &emoji).await {
                let _ = tx.send(Net::Error(format!("Couldn't react: {e}")));
            }
        });
    }

    pub fn edit(&self, chat: String, target: String, text: String) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let Ok(chat_jid) = chat.parse::<Jid>() else { return };
            if let Err(e) = client.edit_message_raw(chat_jid, target, wa::Message::text(text), Default::default()).await {
                let _ = tx.send(Net::Error(format!("Couldn't edit: {e}")));
            }
        });
    }

    pub fn revoke(&self, chat: String, target: String, sender: String, from_me: bool) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let Ok(chat_jid) = chat.parse::<Jid>() else { return };
            let sender_jid = sender.parse::<Jid>().ok();
            let Ok(id) = MessageId::try_from(target.as_str()) else { return };
            let r = match MessageRef::new(&chat_jid, id, sender_jid.as_ref(), from_me) {
                Ok(r) => client.revoke_message(&r).await.map(|_| ()).map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            if let Err(e) = r {
                let _ = tx.send(Net::Error(format!("Couldn't delete: {e}")));
            }
        });
    }

    /// Sends read receipts for `(id, sender, via)` messages, back to the address each one
    /// came from: its private ID (`via`) when it had one, else the chat (and, in groups, the
    /// sender). Your phone matches the receipt to its own chat by that address.
    pub fn mark_read(&self, chat: String, ids: Vec<(String, String, String)>) {
        let Some(client) = self.client() else { return };
        self.rt.spawn(async move {
            for ((to, who), ids) in read_groups(&chat, ids) {
                let Ok(to) = to.parse::<Jid>() else { continue };
                let who = who.and_then(|w| w.parse::<Jid>().ok());
                let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
                for chunk in refs.chunks(50) {
                    if let Err(e) = client.mark_as_read(&to, who.as_ref(), chunk).await {
                        log::warn!("read receipt: {e}");
                    }
                }
            }
        });
    }

    /// Says voice messages were listened to (the sender's blue microphone, and your phone
    /// stops showing them as new), addressed like read receipts.
    pub fn mark_played(&self, chat: String, ids: Vec<(String, String, String)>) {
        let Some(client) = self.client() else { return };
        self.rt.spawn(async move {
            for ((to, who), ids) in read_groups(&chat, ids) {
                let Ok(to) = to.parse::<Jid>() else { continue };
                let who = who.and_then(|w| w.parse::<Jid>().ok());
                let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
                if let Err(e) = client.mark_as_played(&to, who.as_ref(), &refs).await {
                    log::warn!("played receipt: {e}");
                }
            }
        });
    }

    /// Shows you as online (window in front) or offline to your contacts and phone. Coming
    /// online asks again whether the people in `watch` are online: WhatsApp only tells a device
    /// that shows as online, so what came in while you were away is missing.
    pub fn set_online(&self, on: bool, watch: Vec<String>) {
        WANT_ONLINE.store(on, Ordering::Relaxed);
        let Some(client) = self.client() else { return };
        self.rt.spawn(async move {
            let r = if on { client.presence().set_available().await } else { client.presence().set_unavailable().await };
            if let Err(e) = r {
                log::warn!("presence: {e}");
            }
            if on {
                for chat in watch {
                    watch_presence(&client, &chat).await;
                }
            }
        });
    }

    pub fn typing(&self, chat: String, on: bool) {
        let Some(client) = self.client() else { return };
        self.rt.spawn(async move {
            let Ok(j) = chat.parse::<Jid>() else { return };
            let _ = client.chatstate().send(&j, if on { ChatActivity::Typing } else { ChatActivity::Idle }).await;
        });
    }

    /// Downloads a sticker into the local sticker cache (a few at a time).
    /// Downloads a sticker into the sticker cache, trying each known copy of it in turn.
    /// A copy whose download link has expired is re-uploaded by the phone first (like
    /// "Download again" in WhatsApp Web), which needs the message it came in.
    pub fn fetch_sticker(&self, hash: String, sources: Vec<StickerSource>) {
        static LIMIT: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        let limit = LIMIT.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(4))).clone();
        self.rt.spawn(async move {
            let _permit = limit.acquire().await;
            let mut err = String::from("no copy of it to download");
            let mut ok = false;
            for src in sources {
                let r = fetch_one(&client, &src).await;
                match r {
                    Ok(bytes) => {
                        ok = std::fs::write(crate::media::sticker_path(&hash), bytes).is_ok();
                        break;
                    }
                    Err(e) => err = e,
                }
            }
            if !ok {
                log::warn!("sticker {hash}: {err}");
                // Favorites synced from the phone often have an expired link and no message
                // to re-upload them from. Ask the phone itself, once per sticker per run;
                // its answer comes back as Net::StickerReuploaded.
                static ASKED: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);
                let first = ASKED.lock().map(|mut a| a.get_or_insert_default().insert(hash.clone())).unwrap_or(false);
                if let (true, Some(sha)) = (first, unhex(&hash)) {
                    use base64::Engine;
                    let b64 = base64::engine::general_purpose::STANDARD.encode(sha);
                    if let Err(e) = client.request_sticker_reupload(&[b64]).await {
                        log::warn!("sticker {hash}: asking the phone to re-upload it: {e}");
                    }
                }
            }
            let _ = tx.send(Net::StickerFile { hash, ok });
            wake();
        });
    }

    /// Sends a sticker from the local sticker cache.
    pub fn send_sticker(&self, chat: String, id: String, hash: String, ephemeral: u32) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let r: Result<(), String> = async {
                let data = std::fs::read(crate::media::sticker_path(&hash)).map_err(|e| e.to_string())?;
                let animated = crate::media::webp_animated(&data);
                let (w, h) = crate::media::load(&data).map(|i| (i.width(), i.height())).unwrap_or((512, 512));
                let up = upload(&client, data, MediaType::Sticker).await?;
                let mut s = wa::message::StickerMessage::default();
                s.url = Some(up.url);
                s.direct_path = Some(up.direct_path);
                s.media_key = Some(up.media_key.to_vec());
                s.file_enc_sha256 = Some(up.file_enc_sha256.to_vec());
                s.file_sha256 = Some(up.file_sha256.to_vec());
                s.file_length = Some(up.file_length);
                s.media_key_timestamp = Some(up.media_key_timestamp);
                s.mimetype = Some("image/webp".into());
                s.width = Some(w);
                s.height = Some(h);
                s.is_animated = Some(animated);
                s.sticker_sent_ts = Some(now() * 1000);
                let mut msg = wa::Message::default();
                msg.sticker_message = MessageField::some(s);
                if let Some(Item::New(mut local)) = convert(&msg, id.clone(), true, String::new(), String::new(), now()) {
                    local.status = Status::Pending;
                    let _ = tx.send(Net::Items { items: vec![(chat.clone(), Item::New(local))], live: false });
                    wake();
                }
                send_with_id(&client, &chat, id.clone(), msg, ephemeral).await
            }
            .await;
            let _ = tx.send(Net::Sent { chat, id, error: r.err() });
            wake();
        });
    }

    /// Replays the app-state collection that holds favorite stickers, for sessions linked
    /// before this app kept them.
    pub fn sync_stickers(&self) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            // let the initial sync after connecting finish first
            tokio::time::sleep(std::time::Duration::from_secs(8)).await;
            match client.resync_app_state_collection(whatsapp_rust::WAPatchName::RegularLow).await {
                Ok(_) => {
                    let _ = tx.send(Net::StickersSynced);
                    wake();
                }
                Err(e) => log::warn!("sticker sync: {e}"),
            }
        });
    }

    /// Unpins a chat on the phone too (phone pins sync to all linked devices).
    pub fn unpin(&self, chat: String) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let Ok(j) = chat.parse::<Jid>() else { return };
            if let Err(e) = client.chat_actions().unpin_chat(&j).await {
                let _ = tx.send(Net::Error(format!("Couldn't unpin on the phone: {e}")));
            }
        });
    }

    pub fn subscribe_presence(&self, chat: String) {
        let Some(client) = self.client() else { return };
        self.rt.spawn(async move { watch_presence(&client, &chat).await });
    }

    /// Downloads a media message. `open_after` saves it to Downloads, otherwise the bytes come
    /// back for the image viewer.
    pub fn download(&self, chat: String, id: String, proto: Vec<u8>, file_name: String, to_viewer: bool) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let r: Result<Vec<u8>, String> = async {
                let m = wa::Message::decode_from_slice(&proto).map_err(|e| e.to_string())?;
                let d: &dyn Downloadable = if let Some(x) = m.image_message.as_option() {
                    x
                } else if let Some(x) = m.video_message.as_option().or(m.ptv_message.as_option()) {
                    x
                } else if let Some(x) = m.audio_message.as_option() {
                    x
                } else if let Some(x) = m.document_message.as_option() {
                    x
                } else if let Some(x) = m.sticker_message.as_option() {
                    x
                } else {
                    return Err("nothing to download".into());
                };
                client.download(d, DownloadLimits::default()).await.map_err(|e| e.to_string())
            }
            .await;
            if to_viewer {
                let _ = tx.send(Net::Image { chat, id, result: r });
            } else {
                let result = r.and_then(|bytes| {
                    let path = crate::media::unique_download_path(&file_name);
                    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
                    crate::media::mark_from_internet(&path);
                    Ok(path)
                });
                let _ = tx.send(Net::Downloaded { chat, id, result });
            }
            wake();
        });
    }

    /// Downloads a photo in the background (a few at a time) and saves its bubble-sized
    /// copy, so the bubble shows the real photo instead of the blurry embedded thumbnail.
    /// A video is kept whole at `video`, so it also plays at once.
    pub fn fetch_preview(&self, key: String, proto: Vec<u8>, video: Option<PathBuf>) {
        static LIMIT: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
        let Some(client) = self.client() else { return };
        let wake = self.wake.clone();
        let limit = LIMIT.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(3))).clone();
        self.rt.spawn(async move {
            let _permit = limit.acquire().await;
            let Ok(m) = wa::Message::decode_from_slice(&proto) else { return };
            let d: &dyn Downloadable = if let Some(x) = m.image_message.as_option() {
                x
            } else if let Some(x) = m.video_message.as_option().or(m.ptv_message.as_option()) {
                x
            } else {
                return;
            };
            match client.download(d, DownloadLimits::default()).await {
                Ok(bytes) => {
                    let save = move || match video {
                        Some(path) => {
                            // written aside first: the viewer may look for it at any moment
                            let tmp = path.with_extension("part");
                            std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, &path).is_ok() && crate::media::save_video_preview(&key, &path)
                        }
                        None => crate::media::save_preview(&key, &bytes),
                    };
                    if tokio::task::spawn_blocking(save).await.unwrap_or(false) {
                        wake();
                    }
                }
                Err(e) => log::warn!("media preview: {}", err_chain(&e)),
            }
        });
    }

    /// Asks for a code to type on the phone instead of scanning the QR code.
    pub fn pair_phone(&self, number: String) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        // UI tests: a made-up code, so no real number is ever sent one
        if let Ok(code) = std::env::var("UI_TEST_PAIR_CODE") {
            let _ = tx.send(Net::PairCode(Ok(code)));
            wake();
            return;
        }
        self.rt.spawn(async move {
            let options = whatsapp_rust::pair_code::PairCodeOptions { phone_number: number, ..Default::default() };
            let r = client.pair_with_code(options).await.map_err(|e| {
                let e = e.to_string();
                log::warn!("pair code: {e}");
                let l = e.to_lowercase();
                if l.contains("short") || l.contains("required") {
                    "That number is too short. Type it with the country code.".to_string()
                } else if l.contains("international") {
                    "Start with the country code (like 1 or 972), not 0.".to_string()
                } else if l.contains("bad-request") || l.contains("rate") || l.contains("429") {
                    "WhatsApp refused that number for now. Check it, or wait a few minutes and try again.".to_string()
                } else {
                    format!("Couldn't get a code: {e}")
                }
            });
            let _ = tx.send(Net::PairCode(r));
            wake();
        });
    }

    /// Replaces the favourite chats on every device.
    pub fn set_favorites(&self, list: Vec<String>) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let mut value = wa::SyncActionValue::default();
            let mut fav = wa::sync_action_value::FavoritesAction::default();
            fav.favorites = list
                .into_iter()
                .map(|id| {
                    let mut f = wa::sync_action_value::favorites_action::Favorite::default();
                    f.id = Some(id);
                    f
                })
                .collect();
            value.favorites_action = MessageField::some(fav);
            value.timestamp = Some(chrono::Utc::now().timestamp_millis());
            if let Err(e) = client.send_app_state_action(&whatsapp_rust::schemas::FAVORITES, &[], &value).await {
                let _ = tx.send(Net::Error(format!("Couldn't change favourites on your phone: {e}")));
                wake();
            }
        });
    }

    /// About text / group members and settings, for the info panel.
    pub fn chat_info(&self, chat: String) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            for n in load_info(&client, &chat).await {
                let _ = tx.send(n);
            }
            wake();
        });
    }


    /// Archive, mute, block, leave, members, disappearing messages, star.
    pub fn chat_act(&self, chat: String, act: ChatAct) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let r: Result<(), String> = async {
                let j = chat.parse::<Jid>().map_err(|e| e.to_string())?;
                let s = |e: &dyn std::fmt::Display| e.to_string();
                let parse = |v: &[String]| v.iter().filter_map(|x| x.parse::<Jid>().ok()).collect::<Vec<_>>();
                match &act {
                    ChatAct::Archive(true) => client.chat_actions().archive_chat(&j, None).await.map_err(|e| s(&e)),
                    ChatAct::Archive(false) => client.chat_actions().unarchive_chat(&j, None).await.map_err(|e| s(&e)),
                    ChatAct::Mute(-1) => client.chat_actions().mute_chat(&j).await.map_err(|e| s(&e)),
                    ChatAct::Mute(0) => client.chat_actions().unmute_chat(&j).await.map_err(|e| s(&e)),
                    ChatAct::Mute(until) => client.chat_actions().mute_chat_until(&j, until * 1000).await.map_err(|e| s(&e)),
                    ChatAct::Block(true) => client.blocking().block(&j).await.map_err(|e| s(&e)),
                    ChatAct::Block(false) => client.blocking().unblock(&j).await.map_err(|e| s(&e)),
                    ChatAct::Leave => client.groups().leave(j).await.map_err(|e| s(&e)),
                    ChatAct::Subject(t) => {
                        let t = whatsapp_rust::GroupSubject::new(t.trim()).map_err(|e| s(&e))?;
                        client.groups().set_subject(j, t).await.map_err(|e| s(&e))
                    }
                    ChatAct::Description(t) => {
                        let d = if t.trim().is_empty() { None } else { Some(whatsapp_rust::GroupDescription::new(t.trim()).map_err(|e| s(&e))?) };
                        client.groups().set_description(j, d, whatsapp_rust::PreviousDescription::Resolve).await.map_err(|e| s(&e))
                    }
                    ChatAct::Admin(w, on) => {
                        let who = parse(std::slice::from_ref(w));
                        if *on { client.groups().promote_participants(j, &who).await } else { client.groups().demote_participants(j, &who).await }.map(|_| ()).map_err(|e| s(&e))
                    }
                    ChatAct::Add(v) => client.groups().add_participants(j, &parse(v)).await.map(|_| ()).map_err(|e| s(&e)),
                    ChatAct::Remove(w) => client.groups().remove_participants(j, &parse(std::slice::from_ref(w))).await.map(|_| ()).map_err(|e| s(&e)),
                    ChatAct::Ephemeral(secs) => {
                        if j.is_group() {
                            client.groups().set_ephemeral(j, *secs).await.map_err(|e| s(&e))
                        } else {
                            client.set_chat_disappearing_timer(j, *secs).await.map(|_| ()).map_err(|e| s(&e))
                        }
                    }
                    ChatAct::Star { id, sender, from_me, on } => {
                        let sj = sender.parse::<Jid>().ok();
                        let mid = MessageId::try_from(id.as_str()).map_err(|e| s(&e))?;
                        let r = MessageRef::new(&j, mid, sj.as_ref(), *from_me).map_err(|e| s(&e))?;
                        if *on { client.chat_actions().star_message(&r).await } else { client.chat_actions().unstar_message(&r).await }.map_err(|e| s(&e))
                    }
                    ChatAct::PinMsg { id, sender, from_me, on } => {
                        let sj = sender.parse::<Jid>().ok();
                        let mid = MessageId::try_from(id.as_str()).map_err(|e| s(&e))?;
                        let r = MessageRef::new(&j, mid, sj.as_ref(), *from_me).map_err(|e| s(&e))?;
                        if *on { client.pin_message(&r, Default::default()).await } else { client.unpin_message(&r).await }.map(|_| ()).map_err(|e| s(&e))
                    }
                    ChatAct::Join { code, expires, admin } => {
                        use whatsapp_rust::wacore::iq::groups::JoinGroupResult as R;
                        let admin = admin.parse::<Jid>().map_err(|e| s(&e))?;
                        match client.groups().join_with_invite_v4(j.clone(), code, *expires, admin).await.map_err(|e| s(&e))? {
                            R::Joined(g) => {
                                let name = client.groups().fetch_metadata(&g).await.ok().and_then(|m| m.subject).unwrap_or_default();
                                let _ = tx.send(Net::GroupCreated { jid: jid_str(&g), subject: name });
                            }
                            R::PendingApproval(_) => {
                                let _ = tx.send(Net::Error("Asked to join. An admin has to approve it.".into()));
                            }
                        }
                        Ok(())
                    }
                    ChatAct::DeleteForMe { id, sender, from_me, ts } => {
                        let sj = sender.parse::<Jid>().ok();
                        let mid = MessageId::try_from(id.as_str()).map_err(|e| s(&e))?;
                        let r = MessageRef::new(&j, mid, sj.as_ref(), *from_me).map_err(|e| s(&e))?;
                        client.chat_actions().delete_message_for_me(&r, true, Some(*ts)).await.map_err(|e| s(&e))
                    }
                    ChatAct::MarkRead { read, last } => {
                        let range = last_range(&j, last).map_err(|e| s(&e))?;
                        client.chat_actions().mark_chat_as_read(&j, *read, range).await.map_err(|e| s(&e))
                    }
                    ChatAct::Clear { keep_starred, last } => {
                        let range = last_range(&j, last).map_err(|e| s(&e))?;
                        let options = whatsapp_rust::ClearChatOptions::default()
                            .with_starred_messages(if *keep_starred { whatsapp_rust::StarredMessages::Keep } else { whatsapp_rust::StarredMessages::Delete })
                            .with_media(whatsapp_rust::MediaDeletion::Keep);
                        client.chat_actions().clear_chat_with_options(&j, options, range).await.map_err(|e| s(&e))
                    }
                    ChatAct::Delete { last } => {
                        let range = last_range(&j, last).map_err(|e| s(&e))?;
                        client.chat_actions().delete_chat(&j, false, range).await.map_err(|e| s(&e))
                    }
                }
            }
            .await;
            if let Err(e) = r {
                let what = match act {
                    ChatAct::Archive(_) => "archive",
                    ChatAct::Mute(_) => "change notifications",
                    ChatAct::Block(true) => "block",
                    ChatAct::Block(false) => "unblock",
                    ChatAct::Leave => "leave the group",
                    ChatAct::Subject(_) => "rename the group",
                    ChatAct::Description(_) => "change the description",
                    ChatAct::Admin(_, true) => "make them an admin",
                    ChatAct::Admin(_, false) => "dismiss them as admin",
                    ChatAct::Add(_) => "add members",
                    ChatAct::Remove(_) => "remove the member",
                    ChatAct::Ephemeral(_) => "change disappearing messages",
                    ChatAct::Star { .. } => "star the message",
                    ChatAct::PinMsg { on: true, .. } => "pin the message",
                    ChatAct::PinMsg { on: false, .. } => "unpin the message",
                    ChatAct::Join { .. } => "join the group",
                    ChatAct::DeleteForMe { .. } => "delete the message on your phone",
                    ChatAct::MarkRead { read: true, .. } => "mark the chat as read on your phone",
                    ChatAct::MarkRead { read: false, .. } => "mark the chat as unread on your phone",
                    ChatAct::Clear { .. } => "clear the chat on your phone",
                    ChatAct::Delete { .. } => "delete the chat on your phone",
                };
                let _ = tx.send(Net::Error(format!("Couldn't {what}: {e}")));
            } else if matches!(act, ChatAct::Add(_) | ChatAct::Remove(_) | ChatAct::Ephemeral(_) | ChatAct::Block(_) | ChatAct::Description(_) | ChatAct::Admin(..)) {
                for n in load_info(&client, &chat).await {
                    let _ = tx.send(n);
                }
            }
            wake();
        });
    }

    /// Creates a group with these members.
    pub fn create_group(&self, subject: String, members: Vec<String>) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            use whatsapp_rust::wacore::iq::groups::{GroupCreateOptions, GroupParticipantOptions};
            let participants: Vec<GroupParticipantOptions> = members.iter().filter_map(|m| m.parse::<Jid>().ok()).map(GroupParticipantOptions::new).collect();
            let opts = GroupCreateOptions::builder().subject(subject.clone()).participants(participants).build();
            match client.groups().create_group(opts).await {
                Ok(r) => {
                    let _ = tx.send(Net::GroupCreated { jid: jid_str(&r.metadata.id), subject });
                }
                Err(e) => {
                    let _ = tx.send(Net::Error(format!("Couldn't create the group: {e}")));
                }
            }
            wake();
        });
    }

    /// Forwards messages: `msgs` are (encoded message or empty, text, forwarding count; see
    /// `Msg::forward_score`), `targets` are chats with their disappearing-message timer, and
    /// `note` (if any) follows as a message of our own. Shows each copy in the target chat
    /// right away.
    pub fn forward(&self, targets: Vec<(String, u32)>, msgs: Vec<(Vec<u8>, String, u32)>, note: String) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            for (chat, ephemeral) in targets {
                for (proto, text, score) in &msgs {
                    let mut m = if proto.is_empty() {
                        wa::Message::text(text.clone())
                    } else {
                        match wa::Message::decode_from_slice(proto) {
                            Ok(m) => m,
                            Err(_) => continue,
                        }
                    };
                    mark_forwarded(&mut m, *score);
                    let id = client.generate_message_id().to_string();
                    if let Some(Item::New(mut local)) = convert(&m, id.clone(), true, String::new(), String::new(), now()) {
                        local.status = Status::Pending;
                        let _ = tx.send(Net::Items { items: vec![(chat.clone(), Item::New(local))], live: false });
                    }
                    wake();
                    let error = send_with_id(&client, &chat, id.clone(), m, ephemeral).await.err();
                    let _ = tx.send(Net::Sent { chat: chat.clone(), id, error });
                    wake();
                }
                if !note.is_empty() {
                    let id = client.generate_message_id().to_string();
                    let local = Msg { id: id.clone(), from_me: true, ts: now(), text: note.clone(), status: Status::Pending, ..Default::default() };
                    let _ = tx.send(Net::Items { items: vec![(chat.clone(), Item::New(local))], live: false });
                    wake();
                    let error = send_with_id(&client, &chat, id.clone(), wa::Message::text(note.clone()), ephemeral).await.err();
                    let _ = tx.send(Net::Sent { chat, id, error });
                    wake();
                }
            }
        });
    }

    /// Sends a ready-made message (already shown in the chat as `id`).
    pub fn send_raw(&self, chat: String, id: String, msg: wa::Message, ephemeral: u32) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let error = send_with_id(&client, &chat, id.clone(), msg, ephemeral).await.err();
            let _ = tx.send(Net::Sent { chat, id, error });
            wake();
        });
    }

    /// Decrypts a poll vote and hands it back as a `PollChoice`.
    #[allow(clippy::too_many_arguments)]
    pub fn decrypt_vote(&self, chat: String, poll_id: String, creator: String, secret: Vec<u8>, voter: String, voter_jid: String, payload: Vec<u8>, iv: Vec<u8>) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let (Ok(cj), Ok(vj)) = (creator.parse::<Jid>(), voter_jid.parse::<Jid>()) else { return };
            let ct = whatsapp_rust::PollVoteCiphertext { enc_payload: &payload, enc_iv: &iv };
            match client.polls().decrypt_vote_raw(ct, &secret, &poll_id, &cj, &vj).await {
                Ok(hashes) => {
                    let _ = tx.send(Net::Items { items: vec![(chat, Item::PollChoice { target: poll_id, voter, hashes })], live: false });
                    wake();
                }
                Err(e) => log::warn!("poll vote: {e}"),
            }
        });
    }

    /// Votes in a poll (an empty list takes the vote back).
    pub fn vote(&self, chat: String, poll_id: String, creator: String, secret: Vec<u8>, options: Vec<String>) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let r: Result<(), String> = async {
                let cj = chat.parse::<Jid>().map_err(|e| e.to_string())?;
                let creator = creator.parse::<Jid>().map_err(|e| e.to_string())?;
                client.polls().vote_raw(cj, &poll_id, &creator, &secret, &options).await.map(|_| ()).map_err(|e| e.to_string())
            }
            .await;
            if let Err(e) = r {
                let _ = tx.send(Net::Error(format!("Couldn't vote: {e}")));
            }
        });
    }

    /// Sends a new poll.
    pub fn create_poll(&self, chat: String, question: String, options: Vec<String>, multi: bool) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let r: Result<(), String> = async {
                let cj = chat.parse::<Jid>().map_err(|e| e.to_string())?;
                let n = if multi { options.len() as u32 } else { 1 };
                let created = client.polls().create(cj, &question, &options, n).await.map_err(|e| e.to_string())?;
                let (res, creator, secret) = created.into_parts();
                let mut text = question.clone();
                for o in &options {
                    text.push_str("\n○ ");
                    text.push_str(o);
                }
                let msg = Msg {
                    id: res.message_id.to_string(),
                    from_me: true,
                    ts: now(),
                    kind: Kind::Poll,
                    text,
                    status: Status::Sent,
                    poll: Some(crate::store::Poll { question, options, multi, secret: secret.as_bytes().to_vec(), creator: jid_str(&creator), votes: Default::default() }),
                    ..Default::default()
                };
                let _ = tx.send(Net::Items { items: vec![(chat.clone(), Item::New(msg))], live: false });
                Ok(())
            }
            .await;
            if let Err(e) = r {
                let _ = tx.send(Net::Error(format!("Couldn't send the poll: {e}")));
            }
            wake();
        });
    }

    /// Creates an event in the chat (people answer Going / Maybe / Not going on their phones).
    pub fn create_event(&self, chat: String, ev: NewEvent) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let r: Result<(), String> = async {
                let cj = chat.parse::<Jid>().map_err(|e| e.to_string())?;
                let params = whatsapp_rust::EventCreationParams::builder()
                    .name(ev.name.trim().to_string())
                    .maybe_description(Some(ev.description.trim().to_string()).filter(|d| !d.is_empty()))
                    .start_time(ev.start)
                    .maybe_end_time(ev.end)
                    .maybe_location(ev.location())
                    .extra_guests_allowed(false)
                    .build();
                let created = client.events().create(cj, params).await.map_err(|e| e.to_string())?;
                let (res, _, _) = created.into_parts();
                if let Some(Item::New(mut m)) = convert(&ev.message(), res.message_id.to_string(), true, String::new(), String::new(), now()) {
                    m.status = Status::Sent;
                    let _ = tx.send(Net::Items { items: vec![(chat.clone(), Item::New(m))], live: false });
                }
                Ok(())
            }
            .await;
            if let Err(e) = r {
                let _ = tx.send(Net::Error(format!("Couldn't create the event: {e}")));
            }
            wake();
        });
    }

    /// Downloads a voice / audio message (kept in the audio cache) and decodes it.
    pub fn fetch_audio(&self, chat: String, id: String, proto: Vec<u8>) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let r: Result<Vec<u8>, String> = async {
                let m = wa::Message::decode_from_slice(&proto).map_err(|e| e.to_string())?;
                // audio messages, and music sent as a file
                let a: &dyn Downloadable = match (m.audio_message.as_option(), m.document_message.as_option()) {
                    (Some(a), _) => a,
                    (None, Some(d)) => d,
                    _ => return Err("not an audio message".into()),
                };
                client.download(a, DownloadLimits::default()).await.map_err(|e| err_chain(&e))
            }
            .await;
            let path = crate::audio::cache_path(&id);
            let result = match r {
                Ok(bytes) => {
                    let _ = std::fs::write(&path, &bytes);
                    tokio::task::spawn_blocking(move || crate::audio::decode(&bytes)).await.map_err(|e| e.to_string()).and_then(|r| r)
                }
                Err(e) => Err(e),
            };
            let _ = tx.send(Net::Audio { chat, id, result });
            wake();
        });
    }

    /// Sends a recorded voice message (Opus in Ogg, like the phones send).
    pub fn send_voice(&self, chat: String, id: String, voice: crate::audio::Voice, ephemeral: u32) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let r: Result<(), String> = async {
                let _ = std::fs::write(crate::audio::cache_path(&id), &voice.ogg);
                let up = upload(&client, voice.ogg, MediaType::Audio).await?;
                let mut a = wa::message::AudioMessage::default();
                a.url = Some(up.url);
                a.direct_path = Some(up.direct_path);
                a.media_key = Some(up.media_key.to_vec());
                a.file_enc_sha256 = Some(up.file_enc_sha256.to_vec());
                a.file_sha256 = Some(up.file_sha256.to_vec());
                a.file_length = Some(up.file_length);
                a.media_key_timestamp = Some(up.media_key_timestamp);
                a.mimetype = Some("audio/ogg; codecs=opus".into());
                a.seconds = Some(voice.seconds);
                a.ptt = Some(true);
                a.waveform = Some(voice.waveform);
                let mut msg = wa::Message::default();
                msg.audio_message = MessageField::some(a);
                if let Some(Item::New(mut local)) = convert(&msg, id.clone(), true, String::new(), String::new(), now()) {
                    local.status = Status::Pending;
                    let _ = tx.send(Net::Items { items: vec![(chat.clone(), Item::New(local))], live: false });
                    wake();
                }
                send_with_id(&client, &chat, id.clone(), msg, ephemeral).await
            }
            .await;
            let _ = tx.send(Net::Sent { chat, id, error: r.err() });
            wake();
        });
    }

    pub fn fetch_avatar(&self, jid: String) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let mut bytes = Err(());
            if let Ok(j) = jid.parse::<Jid>() {
                // the full picture; the preview is 96 pixels wide and heavily compressed
                for size in [ProfilePictureType::Full, ProfilePictureType::Preview] {
                    let target = if j.is_group() { ProfilePictureTarget::Group(&j) } else { ProfilePictureTarget::Contact(&j) };
                    bytes = match client.pictures().lookup(ProfilePictureRequest::new(target, size)).await.map(|l| l.into_found()) {
                        Ok(Some(p)) => tokio::task::spawn_blocking(move || {
                            let mut r = ureq::get(&p.url).call().ok()?;
                            r.body_mut().with_config().limit(4 << 20).read_to_vec().ok()
                        })
                        .await
                        .ok()
                        .flatten()
                        .map(Some)
                        .ok_or(()),
                        Ok(None) => Ok(None),
                        Err(_) => Err(()),
                    };
                    if bytes.is_ok() {
                        break;
                    }
                }
            }
            let _ = tx.send(Net::Avatar { jid, bytes });
            wake();
        });
    }

    /// Sets your profile photo (`target` "") or a group's to this JPEG, or removes it (None).
    pub fn set_picture(&self, target: String, jpeg: Option<Vec<u8>>) {
        let Some(client) = self.client() else { return };
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        self.rt.spawn(async move {
            let r: Result<(), String> = async {
                let s = |e: &dyn std::fmt::Display| e.to_string();
                if target.is_empty() {
                    match jpeg.clone() {
                        Some(b) => client.profile().set_profile_picture(b).await.map(|_| ()).map_err(|e| s(&e)),
                        None => client.profile().remove_profile_picture().await.map(|_| ()).map_err(|e| s(&e)),
                    }
                } else {
                    let j: Jid = target.parse().map_err(|_| "bad group".to_string())?;
                    match jpeg.clone() {
                        Some(b) => client.groups().set_profile_picture(j, b).await.map(|_| ()).map_err(|e| s(&e)),
                        None => client.groups().remove_profile_picture(j).await.map(|_| ()).map_err(|e| s(&e)),
                    }
                }
            }
            .await;
            let result = r.map(|_| jpeg).map_err(|e| {
                log::warn!("picture: {e}");
                if e.contains("not-authorized") || e.contains("403") || e.contains("forbidden") {
                    "Only group admins can change the group photo.".to_string()
                } else {
                    "Couldn't change the photo. Try again.".to_string()
                }
            });
            let _ = tx.send(Net::Picture { target, result });
            wake();
        });
    }

    pub fn fetch_groups(&self) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            if let Ok(groups) = client.groups().list_participating().await {
                let v = groups.into_iter().filter_map(|g| Some((jid_str(&g.id), g.subject?))).collect();
                let _ = tx.send(Net::Groups(v));
                wake();
            }
        });
    }

    /// Your privacy settings and blocked contacts (for Settings → Privacy).
    pub fn privacy(&self) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            match client.fetch_privacy_settings().await {
                Ok(r) => {
                    let v = r.settings.iter().map(|x| (privacy_wire(&format!("{:?}", x.category)), privacy_wire(&format!("{:?}", x.value)))).collect();
                    let _ = tx.send(Net::Privacy(v));
                }
                Err(e) => {
                    let _ = tx.send(Net::Error(format!("Couldn't load your privacy settings: {e}")));
                }
            }
            if let Ok(list) = client.blocking().get_blocklist().await {
                let _ = tx.send(Net::Blocked(list.iter().map(|b| jid_str(&b.jid)).collect()));
            }
            wake();
        });
    }

    /// Changes one privacy setting ("last", "online", "profile", "status", "groupadd",
    /// "readreceipts") to "all", "contacts", "none" or "match_last_seen".
    pub fn set_privacy(&self, category: String, value: String) {
        use whatsapp_rust::wacore::iq::privacy::{PrivacyCategory as C, PrivacyValue as V};
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let c = match category.as_str() {
                "last" => C::Last,
                "online" => C::Online,
                "profile" => C::Profile,
                "status" => C::Status,
                "groupadd" => C::GroupAdd,
                "readreceipts" => C::ReadReceipts,
                other => C::Other(other.to_string()),
            };
            let v = match value.as_str() {
                "all" => V::All,
                "contacts" => V::Contacts,
                "none" => V::None,
                "match_last_seen" => V::MatchLastSeen,
                other => V::Other(other.to_string()),
            };
            if let Err(e) = client.set_privacy_setting(c, v).await {
                let _ = tx.send(Net::Error(format!("Couldn't change the privacy setting: {e}")));
                // show what it really is again
                if let Ok(r) = client.fetch_privacy_settings().await {
                    let v = r.settings.iter().map(|x| (privacy_wire(&format!("{:?}", x.category)), privacy_wire(&format!("{:?}", x.value)))).collect();
                    let _ = tx.send(Net::Privacy(v));
                }
            }
            wake();
        });
    }

    /// Changes your name (`about: false`) or about as your contacts see it.
    pub fn set_profile(&self, about: bool, text: String) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let r = if about {
                client.profile().set_status_text(&text).await.map_err(|e| e.to_string())
            } else {
                client.profile().set_push_name(&text).await.map(|_| ()).map_err(|e| e.to_string())
            };
            let _ = tx.send(Net::ProfileSaved { about, result: r.map(|_| text) });
            wake();
        });
    }

    /// A group's invite link (`reset`: a new one, so the old stops working).
    pub fn invite_link(&self, chat: String, reset: bool) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let r = match chat.parse::<Jid>() {
                Ok(j) => client.groups().get_invite_link(j, reset).await.map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let r = r.map(|code| if code.starts_with("http") { code } else { format!("https://chat.whatsapp.com/{code}") });
            let _ = tx.send(Net::InviteLink { chat, result: r });
            wake();
        });
    }

    pub fn logout(&self) {
        let Some(client) = self.client() else { return };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let _ = client.logout().await;
            let _ = tx.send(Net::LoggedOut("Signed out".into()));
            wake();
        });
    }

    pub fn shutdown(self) {
        if let Some(c) = self.client() {
            self.rt.block_on(async move {
                let _ = tokio::time::timeout(std::time::Duration::from_secs(2), c.shutdown()).await;
            });
        }
        self.rt.shutdown_timeout(std::time::Duration::from_millis(500));
    }
}

/// The message for a file: an MP4 video WhatsApp can play, a photo, or else a document;
/// uploaded first.
/// Builds the message for a file: a photo, video or audio WhatsApp's apps can show or play goes
/// as one, anything else (or everything, with `doc`: Attach → Document) as a file.
async fn media_message(client: &Client, path: &std::path::Path, caption: &str, tx: &Sender<Net>, doc: bool) -> Result<wa::Message, String> {
    let caption = caption.to_string();
    let data = std::fs::read(&path).map_err(|e| e.to_string())?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mime = mime_for(&name);
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let is_video_file = matches!(ext.as_str(), "mp4" | "m4v" | "mov" | "mkv" | "avi" | "webm" | "wmv" | "3gp");
    let video = (!doc && matches!(ext.as_str(), "mp4" | "m4v" | "mov")).then(|| crate::media::mp4_info(&data)).flatten().filter(|v| v.playable);
    if is_video_file && video.is_none() && !doc {
        let _ = tx.send(Net::Error(format!("Sent \"{name}\" as a file: WhatsApp only plays MP4 videos in H.264.")));
    }
    let audio = (!doc).then(|| crate::media::audio_mime(&ext, &data)).flatten();
    if !doc && audio.is_none() && crate::media::is_audio_name(&name) {
        let _ = tx.send(Net::Error(format!("Sent \"{name}\" as a file: WhatsApp plays MP3, M4A, AAC and Opus audio.")));
    }
    let msg = if let Some(v) = video {
        let thumb = crate::media::video_thumbnail(path);
        let up = upload(&client, data, MediaType::Video).await?;
        let mut vm = wa::message::VideoMessage::default();
        vm.url = Some(up.url);
        vm.direct_path = Some(up.direct_path);
        vm.media_key = Some(up.media_key.to_vec());
        vm.file_enc_sha256 = Some(up.file_enc_sha256.to_vec());
        vm.file_sha256 = Some(up.file_sha256.to_vec());
        vm.file_length = Some(up.file_length);
        vm.media_key_timestamp = Some(up.media_key_timestamp);
        vm.mimetype = Some("video/mp4".into());
        vm.seconds = Some(v.seconds);
        if v.w > 0 && v.h > 0 {
            vm.width = Some(v.w);
            vm.height = Some(v.h);
        }
        vm.jpeg_thumbnail = thumb;
        if !caption.is_empty() {
            vm.caption = Some(caption.clone());
        }
        let mut m = wa::Message::default();
        m.video_message = MessageField::some(vm);
        m
    } else if let Some(am) = audio {
        // music and other recordings (not a voice message: no waveform, played as a file)
        let seconds = crate::audio::decode(&data).ok().map(|p| p.seconds().round() as u32).filter(|s| *s > 0);
        let up = upload(&client, data, MediaType::Audio).await?;
        let mut a = wa::message::AudioMessage::default();
        a.url = Some(up.url);
        a.direct_path = Some(up.direct_path);
        a.media_key = Some(up.media_key.to_vec());
        a.file_enc_sha256 = Some(up.file_enc_sha256.to_vec());
        a.file_sha256 = Some(up.file_sha256.to_vec());
        a.file_length = Some(up.file_length);
        a.media_key_timestamp = Some(up.media_key_timestamp);
        a.mimetype = Some(am.into());
        a.seconds = seconds;
        a.ptt = Some(false);
        let mut m = wa::Message::default();
        m.audio_message = MessageField::some(a);
        m
    } else if !doc && mime.starts_with("image/") && mime != "image/gif" && mime != "image/svg+xml" {
        let (w, h, thumb) = crate::media::thumbnail(&data).unwrap_or((0, 0, vec![]));
        let up = upload(&client, data, MediaType::Image).await?;
        let mut im = wa::message::ImageMessage::default();
        im.url = Some(up.url);
        im.direct_path = Some(up.direct_path);
        im.media_key = Some(up.media_key.to_vec());
        im.file_enc_sha256 = Some(up.file_enc_sha256.to_vec());
        im.file_sha256 = Some(up.file_sha256.to_vec());
        im.file_length = Some(up.file_length);
        im.media_key_timestamp = Some(up.media_key_timestamp);
        im.mimetype = Some(mime.to_string());
        if w > 0 {
            im.width = Some(w);
            im.height = Some(h);
        }
        if !thumb.is_empty() {
            im.jpeg_thumbnail = Some(thumb);
        }
        if !caption.is_empty() {
            im.caption = Some(caption.clone());
        }
        let mut m = wa::Message::default();
        m.image_message = MessageField::some(im);
        m
    } else {
        let up = upload(&client, data, MediaType::Document).await?;
        let mut d = wa::message::DocumentMessage::default();
        d.url = Some(up.url);
        d.direct_path = Some(up.direct_path);
        d.media_key = Some(up.media_key.to_vec());
        d.file_enc_sha256 = Some(up.file_enc_sha256.to_vec());
        d.file_sha256 = Some(up.file_sha256.to_vec());
        d.file_length = Some(up.file_length);
        d.media_key_timestamp = Some(up.media_key_timestamp);
        d.mimetype = Some(mime.to_string());
        d.file_name = Some(name.clone());
        d.title = Some(name.clone());
        if !caption.is_empty() {
            d.caption = Some(caption.clone());
        }
        let mut m = wa::Message::default();
        m.document_message = MessageField::some(d);
        m
    };
    Ok(msg)
}

/// How a file goes out.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SendAs {
    /// A photo, video or audio as one, anything else as a file.
    #[default]
    Auto,
    /// A photo or video as view once (the ① button).
    Once,
    /// As a file, whatever it is (Attach → Document): a photo keeps its full quality.
    Document,
}

/// A place to send (Attach → Location), with its little map.
pub fn location_message(p: &crate::place::Place, thumb: Vec<u8>) -> wa::Message {
    let mut l = wa::message::LocationMessage::default();
    l.degrees_latitude = Some(p.lat);
    l.degrees_longitude = Some(p.lon);
    if !p.name.trim().is_empty() {
        l.name = Some(p.name.trim().to_string());
    }
    if !p.address.trim().is_empty() {
        l.address = Some(p.address.trim().to_string());
    }
    if p.accuracy > 0.0 {
        l.accuracy_in_meters = Some(p.accuracy.round() as u32);
    }
    if !thumb.is_empty() {
        l.jpeg_thumbnail = Some(thumb);
    }
    let mut m = wa::Message::default();
    m.location_message = MessageField::some(l);
    m
}

/// An event to create (Attach → Event). Times are unix seconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewEvent {
    pub name: String,
    pub description: String,
    pub start: i64,
    pub end: Option<i64>,
    pub place: String,
}

impl NewEvent {
    fn location(&self) -> Option<wa::message::LocationMessage> {
        (!self.place.trim().is_empty()).then(|| {
            let mut l = wa::message::LocationMessage::default();
            l.name = Some(self.place.trim().to_string());
            l
        })
    }

    /// The message as it shows here (the library builds the one that goes out from the same fields).
    pub fn message(&self) -> wa::Message {
        let mut e = wa::message::EventMessage::default();
        e.name = Some(self.name.trim().to_string());
        e.description = Some(self.description.trim().to_string()).filter(|d| !d.is_empty());
        e.start_time = Some(self.start);
        e.end_time = self.end;
        e.location = self.location().into();
        e.extra_guests_allowed = Some(false);
        let mut m = wa::Message::default();
        m.event_message = MessageField::some(e);
        m
    }
}

/// A photo or video as view once: marked inside and wrapped, as WhatsApp's own apps do, so
/// older and newer apps alike open it only once (the library adds the `view_once` stanza
/// marker from this). Anything else is sent as it is.
fn view_once(mut m: wa::Message) -> wa::Message {
    if let Some(i) = m.image_message.as_option_mut() {
        i.view_once = Some(true);
    } else if let Some(v) = m.video_message.as_option_mut() {
        v.view_once = Some(true);
    } else {
        return m;
    }
    let mut f = wa::message::FutureProofMessage::default();
    f.message = Some(m).into();
    let mut outer = wa::Message::default();
    outer.view_once_message_v2 = Some(f).into();
    outer
}

/// Posts a status to the people your status privacy (synced from the phone) allows. If it
/// isn't known yet, or is a list this client can't apply, nothing is posted: better than
/// showing it to someone you excluded.
async fn post_status(client: &Client, id: &str, msg: wa::Message, contacts: Vec<String>) -> Result<(), String> {
    use wa::sync_action_value::status_privacy_action::StatusDistributionMode as M;
    use whatsapp_rust::StatusPrivacySetting as P;
    let Some(a) = client.status().audience() else {
        return Err("your status privacy hasn't come from your phone yet. Open Status privacy on your phone once, then try again".into());
    };
    let listed: Vec<String> = a.user_jid.clone();
    let (to, privacy) = match a.mode.map(|m| m.as_known()) {
        Some(Some(M::ALLOW_LIST)) => (listed, P::AllowList),
        Some(Some(M::DENY_LIST)) => (contacts.into_iter().filter(|j| !listed.contains(j)).collect(), P::DenyList),
        Some(Some(M::CONTACTS)) => (contacts, P::Contacts),
        None if listed.is_empty() => (contacts, P::Contacts),
        _ => return Err("your status is shared with a list (close friends or a custom list); post it from your phone".into()),
    };
    let jids: Vec<Jid> = to.iter().filter_map(|j| j.parse::<Jid>().ok()).collect();
    if jids.is_empty() {
        return Err("nobody to show it to".into());
    }
    let mid = MessageId::try_from(id).map_err(|e| e.to_string())?;
    let opts = whatsapp_rust::StatusSendOptions::default().with_privacy(privacy).with_message_id(mid);
    client.status().send_raw(msg, &jids, opts).await.map(|_| ()).map_err(|e| e.to_string())
}

/// A privacy category or value's `Debug` name as WhatsApp spells it on the wire
/// (`ReadReceipts` → "readreceipts", `MatchLastSeen` → "match_last_seen").
fn privacy_wire(debug: &str) -> String {
    if let Some(inner) = debug.strip_prefix("Other(\"").and_then(|r| r.strip_suffix("\")")) {
        return inner.to_string();
    }
    match debug {
        "GroupAdd" => "groupadd".into(),
        "ReadReceipts" => "readreceipts".into(),
        "CallAdd" => "calladd".into(),
        "DefenseMode" => "defense".into(),
        "ContactBlacklist" => "contact_blacklist".into(),
        "MatchLastSeen" => "match_last_seen".into(),
        "OnStandard" => "on_standard".into(),
        d => d.to_lowercase(),
    }
}

/// A call history record from the phone, for the Calls tab.
fn call_rec(creator: Option<&Jid>, from_me: bool, id: &str, r: &wa::CallLogRecord) -> Option<Net> {
    use wa::call_log_record::CallResult as R;
    use crate::store::CallResult as C;
    let result = match r.call_result {
        Some(R::CONNECTED) => C::Connected,
        Some(R::REJECTED) => C::Declined,
        Some(R::ACCEPTEDELSEWHERE) => C::Elsewhere,
        Some(R::ONGOING) | Some(R::UPCOMING) => return None,
        Some(R::MISSED) => C::Missed,
        _ if from_me => C::NoAnswer,
        _ => C::Missed,
    };
    let mut ts = r.start_time.unwrap_or(0);
    if ts > 100_000_000_000 {
        ts /= 1000;
    }
    if ts <= 0 {
        return None;
    }
    let mut peers = vec![];
    if let Some(g) = r.group_jid.as_ref().filter(|g| !g.is_empty()) {
        peers.push(g.clone());
    } else {
        if !from_me {
            peers.extend(creator.map(jid_str));
        }
        peers.extend(r.participants.iter().filter_map(|p| p.user_jid.clone()));
        if from_me {
            peers.extend(creator.map(jid_str));
        }
    }
    let rec = crate::store::CallRec {
        id: r.call_id.clone().unwrap_or_else(|| id.to_string()),
        peer: String::new(),
        from_me,
        video: r.is_video.unwrap_or(false),
        result,
        secs: if result == C::Connected { r.duration.unwrap_or(0).max(0) } else { 0 },
        ts,
    };
    Some(Net::CallLog { rec, peers })
}

/// The info panel's data for a chat (plus any LID ↔ number pairs learned on the way).
async fn load_info(client: &Client, chat: &str) -> Vec<Net> {
    let Ok(j) = chat.parse::<Jid>() else { return vec![] };
    let mut out = vec![];
    let mut info = ChatInfo::default();
    if j.is_group() {
        match client.groups().fetch_metadata(&j).await {
            Ok(md) => {
                info.description = md.description.clone().unwrap_or_default();
                info.created = md.creation_time.unwrap_or(0) as i64;
                info.ephemeral = Some(md.ephemeral.as_ref().and_then(|e| e.expiration).unwrap_or(0));
                info.members = md
                    .participants
                    .iter()
                    .map(|p| {
                        let who = p.phone_number.as_ref().unwrap_or(&p.jid);
                        (jid_str(who), !matches!(p.participant_type, whatsapp_rust::wacore::iq::groups::ParticipantType::Member))
                    })
                    .collect();
                for p in &md.participants {
                    if let (Some(pn), true) = (&p.phone_number, p.jid.is_lid()) {
                        out.push(Net::Lid { lid: jid_str(&p.jid), pn: jid_str(pn) });
                    }
                }
            }
            Err(e) => return vec![Net::Error(format!("Couldn't load the group info: {e}"))],
        }
    } else {
        if let Ok(m) = client.contacts().get_user_info(std::slice::from_ref(&j)).await {
            info.about = m.values().next().and_then(|u| u.status.clone()).unwrap_or_default();
        }
        info.blocked = client.blocking().is_blocked(&j).await.unwrap_or(false);
    }
    out.push(Net::Info { chat: chat.to_string(), info });
    out
}

/// Readies a copy to forward: drops the quote it replied to, and marks it "forwarded" with
/// the forwarding count `score` (0: your own message, which isn't marked).
fn mark_forwarded(m: &mut wa::Message, score: u32) {
    macro_rules! fwd {
        ($($f:ident),*) => {
            $(if let Some(x) = m.$f.as_option_mut() {
                let c = x.context_info.get_or_insert_default();
                if score > 0 {
                    c.is_forwarded = Some(true);
                    c.forwarding_score = Some(score.max(c.forwarding_score.unwrap_or(0) + 1));
                } else {
                    c.is_forwarded = None;
                    c.forwarding_score = None;
                }
                c.quoted_message = Default::default();
                c.stanza_id = None;
                c.participant = None;
                return;
            })*
        };
    }
    if let Some(t) = m.conversation.take() {
        let mut e = wa::message::ExtendedTextMessage::default();
        e.text = Some(t);
        m.extended_text_message = MessageField::some(e);
    }
    fwd!(extended_text_message, image_message, video_message, audio_message, document_message, sticker_message, location_message, contact_message, contacts_array_message);
}

async fn send_with_id(client: &Client, chat: &str, id: String, msg: wa::Message, ephemeral: u32) -> Result<(), String> {
    let jid = chat.parse::<Jid>().map_err(|e| e.to_string())?;
    let mut opts = SendOptions::default();
    if let Ok(mid) = MessageId::try_from(id.as_str()) {
        opts = opts.with_message_id(mid);
    }
    if ephemeral > 0 {
        opts = opts.with_ephemeral_expiration(ephemeral);
    }
    client.send(SendRequest::new(&jid, msg).with_options(opts)).await.map(|_| ()).map_err(|e| e.to_string())
}

pub fn mime_for(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "zip" => "application/zip",
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        "ogg" | "opus" => "audio/ogg",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

// ------------------------------------------------------------------ events

/// Read receipts grouped by where they go: (chat to address, group member) -> ids.
fn read_groups(chat: &str, ids: Vec<(String, String, String)>) -> Vec<((String, Option<String>), Vec<String>)> {
    // a status update's "seen" goes to status@broadcast, naming who posted it
    let group = chat.ends_with("@g.us") || chat == STATUS;
    let mut out: Vec<((String, Option<String>), Vec<String>)> = vec![];
    for (id, sender, via) in ids {
        let key = if group {
            (chat.to_string(), Some(if via.is_empty() { sender } else { via }))
        } else {
            (if via.is_empty() { chat.to_string() } else { via }, None)
        };
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(id),
            None => out.push((key, vec![id])),
        }
    }
    out
}

/// Asks WhatsApp to say when this person is online. Under their number and, when it's known,
/// their private ID (LID) too: since WhatsApp moved to LIDs, many people's online status comes
/// only to a subscription by LID (which is what WhatsApp Web uses for them).
async fn watch_presence(client: &Client, chat: &str) {
    let Ok(j) = chat.parse::<Jid>() else { return };
    if j.is_group() || chat.ends_with("@broadcast") || chat.ends_with("@newsletter") {
        return;
    }
    if let Err(e) = client.presence().subscribe(j.clone()).await {
        log::warn!("presence subscribe: {e}");
    }
    if let Ok(Some(e)) = client.get_lid_pn_entry(&j).await {
        let other = if chat.ends_with("@lid") { format!("{}@s.whatsapp.net", e.phone_number) } else { format!("{}@lid", e.lid) };
        if let Ok(o) = other.parse::<Jid>() {
            let _ = client.presence().subscribe(o).await;
        }
    }
}

/// Tells the app a LID's phone number when the library knows it, so a receipt, reaction or
/// read mark addressed to the LID lands in the phone-number chat, not a new empty one.
async fn learn_lid(client: &Client, jid: &Jid, emit: &impl Fn(Net)) {
    if !jid_str(jid).ends_with("@lid") {
        return;
    }
    if let Ok(Some(e)) = client.get_lid_pn_entry(jid).await {
        emit(Net::Lid { lid: format!("{}@lid", e.lid), pn: format!("{}@s.whatsapp.net", e.phone_number) });
    }
}

/// The "up to this message" part of chat-wide actions (read, clear, delete): the chat's
/// newest message as (id, sender, from_me, unix secs).
fn last_range(chat: &Jid, last: &Option<(String, String, bool, i64)>) -> Result<Option<wa::sync_action_value::SyncActionMessageRange>, String> {
    let Some((id, sender, from_me, ts)) = last else { return Ok(None) };
    let sj = sender.parse::<Jid>().ok();
    let mid = MessageId::try_from(id.as_str()).map_err(|e| e.to_string())?;
    let r = MessageRef::new(chat, mid, sj.as_ref(), *from_me).map_err(|e| e.to_string())?;
    Ok(Some(whatsapp_rust::message_range(*ts, None, [(r, *ts)])))
}

/// Unix seconds from a sync action's time, which may be in milliseconds.
fn secs(t: i64) -> i64 {
    if t > 100_000_000_000 { t / 1000 } else { t }
}

async fn handle_event(ev: Arc<Event>, client: Arc<Client>, emit: impl Fn(Net) + Clone + Send + Sync + 'static) {
    // events about a chat can name it by its LID; learn the phone number first
    match &*ev {
        Event::Messages(batch) => {
            let mut seen = std::collections::HashSet::new();
            for m in batch.iter() {
                for j in [&m.info.source.chat, &m.info.source.sender] {
                    if seen.insert(jid_str(j)) {
                        learn_lid(&client, j, &emit).await;
                    }
                }
            }
        }
        Event::Receipt(r) => {
            learn_lid(&client, &r.source.chat, &emit).await;
            learn_lid(&client, &r.source.sender, &emit).await;
        }
        Event::PinUpdate(e) => learn_lid(&client, &e.jid, &emit).await,
        Event::ArchiveUpdate(e) => learn_lid(&client, &e.jid, &emit).await,
        Event::MuteUpdate(e) => learn_lid(&client, &e.jid, &emit).await,
        Event::MarkChatAsReadUpdate(e) => learn_lid(&client, &e.jid, &emit).await,
        Event::DeleteMessageForMeUpdate(e) => learn_lid(&client, &e.chat_jid, &emit).await,
        Event::DeleteChatUpdate(e) => learn_lid(&client, &e.jid, &emit).await,
        Event::ClearChatUpdate(e) => learn_lid(&client, &e.jid, &emit).await,
        _ => {}
    }
    match &*ev {
        Event::PairingQrCode(q) => emit(Net::Qr(q.code.clone())),
        Event::PairingQrCodesExhausted(_) => emit(Net::QrExpired),
        Event::PairSuccess(_) | Event::Connected(_) => {
            emit(Net::Connected);
            if matches!(&*ev, Event::Connected(_)) {
                let pn = client.pn().map(|j| jid_str(&j)).unwrap_or_default();
                let lid = client.lid().map(|j| jid_str(&j)).unwrap_or_default();
                let mut name = client.push_name();
                // Builds before this fix forced the profile name to "Windows" on every start.
                // Replay the critical app state block so the phone's real name comes back.
                if name == "Windows" {
                    let _ = client.resync_app_state_collection(whatsapp_rust::WAPatchName::CriticalBlock).await;
                    name = client.push_name();
                }
                emit(Net::Me { pn, lid, name });
                if WANT_ONLINE.load(Ordering::Relaxed) {
                    let _ = client.presence().set_available().await;
                } else {
                    let _ = client.presence().set_unavailable().await;
                }
            }
        }
        Event::Disconnected(_) => emit(Net::Disconnected),
        Event::LoggedOut(l) => emit(Net::LoggedOut(format!("{:?}", l.reason))),
        Event::Messages(batch) => {
            let live = matches!(batch.origin, BatchOrigin::Live);
            let mut items = vec![];
            for m in batch.iter() {
                let src = &m.info.source;
                if src.is_from_me {
                    reuploaded_stickers(&m.message, &emit);
                }
                let mut chat = jid_str(&src.chat);
                // learn LID <-> phone pairs, so one person is one chat
                for (a, b) in [(Some(&src.sender), src.sender_alt.as_ref()), (src.recipient.as_ref(), src.recipient_alt.as_ref())] {
                    if let (Some(a), Some(b)) = (a, b) {
                        let (a, b) = (jid_str(a), jid_str(b));
                        if a.ends_with("@lid") && b.ends_with("@s.whatsapp.net") {
                            emit(Net::Lid { lid: a, pn: b });
                        } else if b.ends_with("@lid") && a.ends_with("@s.whatsapp.net") {
                            emit(Net::Lid { lid: b, pn: a });
                        }
                    }
                }
                // status updates stay together under status@broadcast; other broadcast lists
                // show as the sender's chat
                if chat.ends_with("@broadcast") && chat != STATUS {
                    chat = jid_str(&src.sender);
                }
                let sender = if src.is_from_me { String::new() } else { jid_str(&src.sender) };
                if !src.is_from_me && !m.info.push_name.is_empty() {
                    emit(Net::PushName { jid: jid_str(&src.sender), name: m.info.push_name.to_string() });
                }
                if let Some(item) = convert(
                    &m.message,
                    m.info.id.to_string(),
                    src.is_from_me,
                    sender,
                    m.info.push_name.to_string(),
                    m.info.timestamp.as_secs(),
                ) {
                    let item = match item {
                        Item::New(mut msg) => {
                            msg.status = if msg.from_me { Status::Sent } else { Status::Delivered };
                            Item::New(msg)
                        }
                        other => other,
                    };
                    items.push((chat, item));
                }
            }
            if !items.is_empty() {
                emit(if live { Net::Items { items, live } } else { Net::Missed(items) });
            }
        }
        // a message this device can't read: view-once ones are only for the phone, others may
        // come again after the sender's device is asked for them
        Event::UndecryptableMessage(u) if u.decrypt_fail_mode != whatsapp_rust::types::events::DecryptFailMode::Hide => {
            let src = &u.info.source;
            let chat = jid_str(&src.chat);
            if chat.ends_with("@broadcast") || chat.ends_with("@newsletter") {
                return;
            }
            let once = u.unavailable_type == whatsapp_rust::types::events::UnavailableType::ViewOnce;
            // a view-once one says what it is (photo, video, voice message), as on the phone
            let kind = match u.info.media_type.as_ref().map(|t| t.as_str()) {
                _ if !once => Kind::Other,
                Some("image" | "instant_image") => Kind::Image,
                Some("video" | "gif" | "ptv") => Kind::Video,
                Some("ptt" | "audio") => Kind::Voice,
                _ => Kind::Other,
            };
            let msg = Msg {
                id: u.info.id.to_string(),
                from_me: src.is_from_me,
                sender: if src.is_from_me { String::new() } else { jid_str(&src.sender) },
                push_name: u.info.push_name.to_string(),
                ts: u.info.timestamp.as_secs(),
                kind,
                text: if once { String::new() } else { "⏳ Waiting for this message. This may take a while.".into() },
                status: if src.is_from_me { Status::Sent } else { Status::Delivered },
                waiting: !once,
                once,
                ..Default::default()
            };
            emit(Net::Items { items: vec![(chat, Item::New(msg))], live: true });
        }
        Event::Receipt(r) => {
            let status = match r.r#type {
                ReceiptType::Delivered => Status::Delivered,
                ReceiptType::Read | ReceiptType::ReadSelf => Status::Read,
                ReceiptType::Played | ReceiptType::PlayedSelf => Status::Played,
                _ => return,
            };
            let chat = jid_str(&r.source.chat);
            let ids = r.message_ids.iter().map(|i| i.to_string()).collect();
            if matches!(r.r#type, ReceiptType::ReadSelf) {
                // we read it on another device
                emit(Net::ChatMeta { jid: chat, meta: Meta::Read(true) });
                return;
            }
            // the receipt's sender is who got or read it (the member, in a group)
            let who = jid_str(&r.source.sender);
            emit(Net::Receipt { chat, ids, status, who, ts: r.timestamp.as_secs() });
        }
        Event::ServerAck(a) => {
            if a.class.as_deref() == Some("message") && a.error.is_none() {
                if let Some(from) = &a.from {
                    emit(Net::Receipt { chat: jid_str(from), ids: vec![a.id.clone()], status: Status::Sent, who: String::new(), ts: now() });
                }
            }
        }
        Event::ChatPresence(p) => {
            let on = !matches!(p.state, ChatActivity::Idle);
            emit(Net::Typing { chat: jid_str(&p.source.chat), who: jid_str(&p.source.sender), on });
        }
        Event::IncomingCall(c) => calls::on_incoming(c, &client, &emit).await,
        Event::MissedCall(m) => calls::on_missed(m, &client, &emit).await,
        Event::CallEndedElsewhere(e) => calls::on_elsewhere(e, &emit),
        Event::CallLogSync(c) => {
            if let Some(n) = call_rec(Some(&c.call_creator_jid), c.from_me, &c.call_id, &c.record) {
                emit(n);
            }
        }
        Event::CallLogHistory(c) => {
            if let Some(n) = c.from_me.and_then(|me| call_rec(c.call_creator_jid.as_ref(), me, "", &c.record)) {
                emit(n);
            }
        }
        Event::Presence(p) => {
            // often from the LID: the app needs its number to show it in the chat
            learn_lid(&client, &p.from, &emit).await;
            let online = matches!(p.status, PresenceStatus::Available);
            emit(Net::Presence { who: jid_str(&p.from), online, last_seen: p.last_seen.map(|t| t.as_secs()) });
        }
        Event::ContactUpdate(c) => {
            let jid = jid_str(&c.jid);
            let a = &c.action;
            if let (Some(lid), Some(pn)) = (a.lid_jid.as_ref(), a.pn_jid.as_ref()) {
                emit(Net::Lid { lid: lid.clone(), pn: pn.clone() });
            }
            let name = a.full_name.clone().or_else(|| a.first_name.clone()).unwrap_or_default();
            if !name.is_empty() {
                emit(Net::Contact { jid, name });
            }
        }
        Event::FavoriteStickerUpdate(u) => {
            use base64::Engine;
            let a = &u.action;
            let Ok(sha) = base64::engine::general_purpose::STANDARD.decode(&u.filehash) else { return };
            let mut s = wa::message::StickerMessage::default();
            s.url = a.url.clone();
            s.direct_path = a.direct_path.clone();
            s.media_key = a.media_key.clone();
            s.file_enc_sha256 = a.file_enc_sha256.clone();
            s.file_sha256 = Some(sha.clone());
            s.file_length = a.file_length;
            s.mimetype = a.mimetype.clone();
            s.width = a.width;
            s.height = a.height;
            let mut m = wa::Message::default();
            m.sticker_message = MessageField::some(s);
            emit(Net::FavSticker { hash: hex(&sha), proto: m.encode_to_vec(), ts: u.timestamp.as_secs(), on: a.is_favorite.unwrap_or(false) });
        }
        Event::PinUpdate(p) => {
            let pinned = if p.action.pinned.unwrap_or(false) { p.timestamp.as_secs() } else { 0 };
            emit(Net::ChatMeta { jid: jid_str(&p.jid), meta: Meta::Pinned(pinned) });
        }
        Event::DeleteMessageForMeUpdate(d) => {
            emit(Net::DeletedForMe { chat: jid_str(&d.chat_jid), id: d.message_id.clone() });
        }
        Event::ArchiveUpdate(a) => {
            emit(Net::ChatMeta { jid: jid_str(&a.jid), meta: Meta::Archived(a.action.archived.unwrap_or(false)) });
        }
        Event::MuteUpdate(m) => {
            let until = if m.action.muted.unwrap_or(false) {
                match m.action.mute_end_timestamp {
                    Some(t) if t > 0 => t / if t > 100_000_000_000 { 1000 } else { 1 },
                    _ => -1,
                }
            } else {
                0
            };
            emit(Net::ChatMeta { jid: jid_str(&m.jid), meta: Meta::Muted(until) });
        }
        Event::MarkChatAsReadUpdate(r) => {
            emit(Net::ChatMeta { jid: jid_str(&r.jid), meta: Meta::Read(r.action.read.unwrap_or(false)) });
        }
        Event::DeleteChatUpdate(d) => {
            let upto = d.action.message_range.as_option().and_then(|r| r.last_message_timestamp).map(secs).unwrap_or_else(|| d.timestamp.as_secs());
            emit(Net::ChatMeta { jid: jid_str(&d.jid), meta: Meta::Deleted(upto) });
        }
        Event::ClearChatUpdate(c) => {
            let upto = c.action.message_range.as_option().and_then(|r| r.last_message_timestamp).map(secs).unwrap_or_else(|| c.timestamp.as_secs());
            emit(Net::ChatMeta { jid: jid_str(&c.jid), meta: Meta::Cleared(upto) });
        }
        Event::FavoritesUpdate(f) => {
            emit(Net::Favorites(f.action.favorites.iter().filter_map(|x| x.id.clone()).collect()));
        }
        Event::GroupUpdate(_) => {
            // subjects can change; a cheap refresh of all subjects
            let c = client.clone();
            let em = emit.clone();
            if let Ok(groups) = c.groups().list_participating().await {
                em(Net::Groups(groups.into_iter().filter_map(|g| Some((jid_str(&g.id), g.subject?))).collect()));
            }
        }
        Event::HistorySync(hs) => {
            let hs = (**hs).clone();
            let em = emit.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if let Some(h) = hs.get() {
                    let mut out = convert_history(h);
                    out.progress = hs.progress();
                    em(Net::History(Box::new(out)));
                }
            })
            .await;
        }
        _ => {}
    }
}

fn status_of(s: Option<wa::web_message_info::Status>) -> Status {
    use wa::web_message_info::Status as S;
    match s {
        Some(S::ERROR) => Status::Error,
        Some(S::PENDING) => Status::Pending,
        Some(S::SERVER_ACK) => Status::Sent,
        Some(S::DELIVERY_ACK) => Status::Delivered,
        Some(S::READ) => Status::Read,
        Some(S::PLAYED) => Status::Played,
        _ => Status::Sent,
    }
}

fn convert_history(h: &wa::HistorySync) -> History {
    let mut out = History::default();
    for p in &h.pushnames {
        if let (Some(id), Some(name)) = (&p.id, &p.pushname) {
            if !name.is_empty() {
                out.push_names.push((id.clone(), name.clone()));
            }
        }
    }
    for m in &h.phone_number_to_lid_mappings {
        if let (Some(pn), Some(lid)) = (&m.pn_jid, &m.lid_jid) {
            out.lids.push((lid.clone(), pn.clone()));
        }
    }
    for c in &h.conversations {
        let id = c.id.clone();
        if id.is_empty() {
            continue;
        }
        let status = id == STATUS;
        if let (Some(lid), Some(pn)) = (&c.lid_jid, &c.pn_jid) {
            out.lids.push((lid.clone(), pn.clone()));
        } else if id.ends_with("@lid") {
            if let Some(pn) = &c.pn_jid {
                out.lids.push((id.clone(), pn.clone()));
            }
        } else if id.ends_with("@s.whatsapp.net") {
            if let Some(lid) = &c.lid_jid {
                out.lids.push((lid.clone(), id.clone()));
            }
        }
        let name = c.name.clone().or_else(|| c.display_name.clone()).unwrap_or_default();
        let mute = c.mute_end_time.unwrap_or(0) as i64;
        out.chats.push(HistChat {
            id: id.clone(),
            name,
            unread: c.unread_count.unwrap_or(0),
            marked_unread: c.marked_as_unread.unwrap_or(false),
            pinned: c.pinned.unwrap_or(0) as i64,
            archived: c.archived.unwrap_or(false),
            muted_until: if mute > 100_000_000_000 { mute / 1000 } else { mute },
            ts: c.conversation_timestamp.or(c.last_msg_timestamp).unwrap_or(0) as i64,
        });
        for hm in &c.messages {
            let Some(w) = hm.message.as_option() else { continue };
            let Some(key) = w.key.as_option() else { continue };
            let Some(msg) = w.message.as_option() else { continue };
            let from_me = key.from_me.unwrap_or(false);
            let sender = if from_me {
                String::new()
            } else {
                key.participant.clone().or_else(|| w.participant.clone()).unwrap_or_else(|| id.clone())
            };
            let sender = sender.split(':').next().map(|u| {
                // strip a device suffix ("123:4@s.whatsapp.net")
                if let Some((user, server)) = sender.split_once('@') {
                    format!("{}@{}", user.split(':').next().unwrap_or(user), server)
                } else {
                    u.to_string()
                }
            });
            let sender = sender.unwrap_or_default();
            let Some(item) = convert(
                msg,
                key.id.clone().unwrap_or_default(),
                from_me,
                sender,
                w.push_name.clone().unwrap_or_default(),
                w.message_timestamp.unwrap_or(0) as i64,
            ) else {
                continue;
            };
            let mut poll_choices = vec![];
            let item = match item {
                Item::New(mut m) => {
                    // the phone keeps who got and read it in the receipts, not always in `status`
                    if from_me {
                        // and when each person got and read it, for Message info
                        for u in &w.user_receipt {
                            for (st, t) in [(Status::Delivered, u.receipt_timestamp), (Status::Read, u.read_timestamp), (Status::Played, u.played_timestamp)] {
                                m.note_seen(&u.user_jid, st, t.unwrap_or(0));
                            }
                        }
                    }
                    m.status = if from_me {
                        status_of(w.status).max(receipts_status(&w.user_receipt).unwrap_or(Status::Sent))
                    } else if status {
                        // a status update you haven't seen yet says so
                        status_of(w.status).max(Status::Delivered)
                    } else {
                        Status::Read
                    };
                    m.starred = w.starred.unwrap_or(false);
                    for pu in &w.poll_updates {
                        let (Some(k), Some(v)) = (pu.poll_update_message_key.as_option(), pu.vote.as_option()) else { continue };
                        let voter = if k.from_me.unwrap_or(false) {
                            "me".to_string()
                        } else {
                            k.participant.clone().or_else(|| k.remote_jid.clone()).unwrap_or_default()
                        };
                        poll_choices.push(Item::PollChoice { target: m.id.clone(), voter, hashes: v.selected_options.clone() });
                    }
                    for r in &w.reactions {
                        let (Some(k), Some(t)) = (r.key.as_option(), &r.text) else { continue };
                        if t.is_empty() {
                            continue;
                        }
                        let who = if k.from_me.unwrap_or(false) {
                            "me".to_string()
                        } else {
                            k.participant.clone().or_else(|| k.remote_jid.clone()).unwrap_or_default()
                        };
                        m.reactions.push((who, t.clone()));
                    }
                    Item::New(m)
                }
                other => other,
            };
            out.items.push((id.clone(), item));
            out.items.extend(poll_choices.into_iter().map(|c| (id.clone(), c)));
        }
    }
    // HD copies after everything else, so the photo or video they belong to is there
    let (hd, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut out.items).into_iter().partition(|(_, i)| matches!(i, Item::Hd { .. }));
    out.items = rest;
    out.items.extend(hd);
    out
}

/// A poll option's hash, as votes name them.
pub fn option_hash(name: &str) -> [u8; 32] {
    whatsapp_rust::wacore::poll::compute_option_hash(name)
}

/// A message's quote, and whether it was forwarded (with how many times).
fn ctx_quote(ctx: Option<&wa::ContextInfo>) -> (Option<Quote>, bool, u32) {
    let Some(c) = ctx else { return (None, false, 0) };
    let forwarded = c.is_forwarded.unwrap_or(false);
    let score = if forwarded { c.forwarding_score.unwrap_or(1).max(1) } else { 0 };
    let quote = c.stanza_id.as_ref().map(|id| {
        let text = c
            .quoted_message
            .as_option()
            .map(|q| {
                let mut s = String::new();
                if let Some(Item::New(m)) = convert(q, String::new(), false, String::new(), String::new(), 0) {
                    s = m.preview();
                }
                s
            })
            .unwrap_or_default();
        // a private reply to a group message names the group
        let chat = c.remote_jid.clone().filter(|j| j.ends_with("@g.us") || j == STATUS).unwrap_or_default();
        Quote { id: id.clone(), sender: c.participant.clone().unwrap_or_default(), text, chat }
    });
    (quote, forwarded, score)
}


/// One known copy of a sticker: its message proto, and the message it came in
/// (chat, id, sender, from me) when there is one.
#[derive(Clone)]
pub struct StickerSource {
    pub proto: Vec<u8>,
    pub origin: Option<(String, String, String, bool)>,
}

/// An error with all its causes, "a: b: c".
fn err_chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut s = e.to_string();
    let mut cur = e.source();
    while let Some(c) = cur {
        s += &format!(": {c}");
        cur = c.source();
    }
    s
}

/// Downloads the encrypted file (checked against its encrypted hash) and decrypts it,
/// checking only the media key's MAC, not the plaintext hash.
async fn keyed_only(client: &Arc<Client>, path: &str, key: &[u8; 32], enc_sha: Option<&[u8]>, len: u64) -> Option<Vec<u8>> {
    use whatsapp_rust::wacore::download::MediaDecryptStream;
    let enc_sha = enc_sha.filter(|h| h.len() == 32)?;
    // "plaintext" here means: no decryption, and the hash is checked on the downloaded bytes
    let raw = whatsapp_rust::download::DownloadParams::plaintext(path, enc_sha, len, MediaType::Sticker).ok()?;
    let enc = client.download(&raw, DownloadLimits::default()).await.ok()?;
    let mut dec = MediaDecryptStream::new(key, MediaType::Sticker, false, false).ok()?;
    let mut out = Vec::with_capacity(enc.len());
    dec.push(&enc, &mut out).ok()?;
    dec.finish(None, None, &mut out).ok()?;
    Some(out)
}

async fn fetch_one(client: &Arc<Client>, src: &StickerSource) -> Result<Vec<u8>, String> {
    let m = wa::Message::decode_from_slice(&src.proto).map_err(|e| e.to_string())?;
    let s = m.get_base_message().sticker_message.as_option().ok_or("not a sticker")?.clone();
    let key: [u8; 32] = s.media_key.clone().unwrap_or_default().try_into().map_err(|_| "no media key".to_string())?;
    let sha = s.file_sha256.clone().unwrap_or_default();
    // the same file, checked by its key and content hash only: the encrypted-file hash
    // doesn't hold for re-uploaded copies (and some synced favorites)
    let relaxed = |path: &str| whatsapp_rust::download::DownloadParams::reupload(path, &key, &sha, s.file_length.unwrap_or(0), MediaType::Sticker);
    let first = match s.direct_path.as_deref().filter(|p| !p.is_empty()) {
        Some(path) => match client.download(&s, DownloadLimits::default()).await {
            Ok(b) => return Ok(b),
            Err(e) => {
                let e = err_chain(&e);
                if e.contains("mismatch for decrypted") {
                    // Decrypts and passes the key check but isn't byte-for-byte the file the
                    // phone described (favorites synced from the phone, apparently re-encoded).
                    // The key check alone proves it's the real sticker.
                    if let Some(b) = keyed_only(client, path, &key, s.file_enc_sha256.as_deref(), s.file_length.unwrap_or(0)).await {
                        return Ok(b);
                    }
                } else if e.contains("mismatch for encrypted") {
                    if let Ok(p) = relaxed(path) {
                        if let Ok(b) = client.download(&p, DownloadLimits::default()).await {
                            return Ok(b);
                        }
                    }
                }
                e
            }
        },
        None => "no download link".to_string(),
    };
    // expired (or never had a link): ask the phone to upload it again
    let Some((chat, id, sender, from_me)) = &src.origin else { return Err(first) };
    let chat_jid = chat.parse::<Jid>().map_err(|e| e.to_string())?;
    let sender_jid = sender.parse::<Jid>().ok();
    let mid = MessageId::try_from(id.as_str()).map_err(|e| e.to_string())?;
    let target = MessageRef::new(&chat_jid, mid, sender_jid.as_ref(), *from_me).map_err(|e| e.to_string())?;
    let req = whatsapp_rust::MediaReuploadRequest { target, media_key: &key };
    match client.media_reupload().request(&req).await {
        Ok(whatsapp_rust::MediaRetryResult::Success { direct_path, .. }) => {
            let p = relaxed(&direct_path).map_err(|e| e.to_string())?;
            client.download(&p, DownloadLimits::default()).await.map_err(|e| format!("{first}; after re-upload: {}", err_chain(&e)))
        }
        Ok(whatsapp_rust::MediaRetryResult::NotFound) => Err(format!("{first}; the phone no longer has it")),
        Ok(_) => Err(format!("{first}; the phone couldn't re-upload it")),
        Err(e) => Err(format!("{first}; re-upload: {e}")),
    }
}

/// Turns a text message into one carrying a link preview card (an extended text message).
fn with_link_preview(mut msg: wa::Message, l: &crate::store::LinkPreview) -> wa::Message {
    let mut e = msg.extended_text_message.take().unwrap_or_default();
    if e.text.is_none() {
        e.text = msg.conversation.take();
    }
    msg.conversation = None;
    let text = e.text.clone().unwrap_or_default();
    // matchedText is the link as written in the text
    let matched = crate::links::find(&text).into_iter().find(|(_, u)| *u == l.url).map(|(r, _)| text[r].to_string()).unwrap_or_else(|| l.url.clone());
    e.matched_text = Some(matched);
    e.title = Some(l.title.clone());
    if !l.description.is_empty() {
        e.description = Some(l.description.clone());
    }
    if !l.thumb.is_empty() {
        e.jpeg_thumbnail = Some(l.thumb.clone());
    }
    e.preview_type = Some(wa::message::extended_text_message::PreviewType::NONE);
    msg.extended_text_message = MessageField::some(e);
    msg
}

/// Fresh copies of stickers in our phone's answer to `request_sticker_reupload`.
fn reuploaded_stickers(msg: &wa::Message, emit: &impl Fn(Net)) {
    let Some(r) = msg.protocol_message.as_option().and_then(|p| p.peer_data_operation_request_response_message.as_option()) else { return };
    for res in &r.peer_data_operation_result {
        let Some(s) = res.sticker_message.as_option() else { continue };
        let Some(sha) = s.file_sha256.as_ref().filter(|h| h.len() == 32) else { continue };
        let mut m = wa::Message::default();
        m.sticker_message = MessageField::some(s.clone());
        emit(Net::StickerReuploaded { hash: hex(sha), proto: m.encode_to_vec() });
    }
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    (0..s.len()).step_by(2).map(|i| s.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok())).collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The sticker cache key (hex SHA-256 of the file) of an encoded sticker message.
pub fn sticker_hash(proto: &[u8]) -> String {
    wa::Message::decode_from_slice(proto)
        .ok()
        .and_then(|m| m.get_base_message().sticker_message.as_option().and_then(|s| s.file_sha256.as_ref().map(|h| hex(h))))
        .unwrap_or_default()
}

fn encode_base(m: &wa::Message) -> Vec<u8> {
    m.encode_to_vec()
}

/// What a message is an addition to, if anything: (how, the first message's id).
fn association(msg: &wa::Message) -> Option<(wa::message_association::AssociationType, String)> {
    let inner = msg.associated_child_message.as_option().and_then(|f| f.message.as_option());
    [Some(msg), Some(msg.get_base_message()), inner].into_iter().flatten().find_map(|m| {
        let a = m.message_context_info.as_option()?.message_association.as_option()?;
        Some((a.association_type?, a.parent_message_key.as_option()?.id.clone()?))
    })
}

/// Turns a decrypted message into something the store understands.
pub fn convert(msg: &wa::Message, id: String, from_me: bool, sender: String, push_name: String, ts: i64) -> Option<Item> {
    use wa::message_association::AssociationType as A;
    let mut item = convert_plain(msg, id, from_me, sender, push_name, ts)?;
    // view once: only the kind is kept, nothing to show it or fetch it with (on WhatsApp Web
    // too it opens only on the phone, and yours can't be opened again)
    if let Item::New(m) = &mut item {
        if m.media.is_some() && msg.is_view_once() {
            m.once = true;
            m.media = None;
            m.link = None;
        }
    }
    match (item, association(msg)) {
        (Item::New(m), Some((A::HD_VIDEO_DUAL_UPLOAD | A::HD_IMAGE_DUAL_UPLOAD, target))) if m.media.is_some() => Some(Item::Hd { target, msg: Box::new(m) }),
        // the same video again in a format not every PC can play; the first one stays
        (Item::New(_), Some((A::HEVC_VIDEO_DUAL_UPLOAD, _))) => None,
        (item, _) => Some(item),
    }
}

fn convert_plain(msg: &wa::Message, id: String, from_me: bool, sender: String, push_name: String, ts: i64) -> Option<Item> {
    let m = msg.get_base_message();
    if let Some(p) = m.protocol_message.as_option() {
        use wa::message::protocol_message::Type as T;
        let target = p.key.as_option().and_then(|k| k.id.clone())?;
        return match p.r#type {
            Some(T::REVOKE) => Some(Item::Revoke { target }),
            Some(T::MESSAGE_EDIT) => {
                let text = p.edited_message.as_option().map(|e| {
                    let e = e.get_base_message();
                    e.text_content().or_else(|| e.get_caption()).unwrap_or("").to_string()
                })?;
                Some(Item::Edit { target, text })
            }
            _ => None,
        };
    }
    if let Some(u) = m.poll_update_message.as_option() {
        let target = u.poll_creation_message_key.as_option().and_then(|k| k.id.clone())?;
        let v = u.vote.as_option()?;
        let voter = if from_me { "me".to_string() } else { sender };
        return Some(Item::PollVote { target, voter, payload: v.enc_payload.clone()?, iv: v.enc_iv.clone()? });
    }
    if let Some(r) = m.reaction_message.as_option() {
        let target = r.key.as_option().and_then(|k| k.id.clone())?;
        let who = if from_me { "me".to_string() } else { sender };
        return Some(Item::React { target, who, emoji: r.text.clone().unwrap_or_default() });
    }
    if let Some(p) = m.pin_in_chat_message.as_option() {
        use wa::message::pin_in_chat_message::Type as T;
        let id = p.key.as_option().and_then(|k| k.id.clone())?;
        let secs = [m, msg].into_iter().find_map(|m| m.message_context_info.as_option()?.message_add_on_duration_in_secs).filter(|s| *s > 0).unwrap_or(7 * 86400);
        let on = p.r#type == Some(T::PinForAll);
        return Some(Item::Pinned(crate::store::PinnedMsg { id, ts, until: if on { ts + i64::from(secs) } else { 0 } }));
    }
    if let Some(inner) = m.comment_message.as_option().and_then(|c| c.message.as_option()) {
        return convert(inner, id, from_me, sender, push_name, ts);
    }
    // an edit can also arrive as `edited_message` wrapping a protocol message
    if let Some(e) = m.edited_message.as_option().and_then(|w| w.message.as_option()) {
        return convert(e, id, from_me, sender, push_name, ts);
    }
    // wrappers around an ordinary message: documents with a caption, photos of an album,
    // animated stickers, @-mentions of a group, forwarded bot replies, new poll formats
    for w in [
        &m.document_with_caption_message,
        &m.associated_child_message,
        &m.lottie_sticker_message,
        &m.group_mentioned_message,
        &m.bot_forwarded_message,
        &m.poll_creation_message_v4,
        &m.question_message,
        &m.bot_task_message,
        &m.newsletter_scheduled_message,
    ] {
        if let Some(inner) = w.as_option().and_then(|f| f.message.as_option()) {
            return convert(inner, id, from_me, sender, push_name, ts);
        }
    }

    if let Some(x) = crate::kinds::read(m) {
        // a photo or file at the top is an ordinary one with this text as its caption
        let mut header = x.header;
        if let Some(h) = &mut header {
            let t = Some(x.text.clone());
            if let Some(i) = h.image_message.as_option_mut() {
                i.caption = t;
            } else if let Some(v) = h.video_message.as_option_mut() {
                v.caption = t;
            } else if let Some(d) = h.document_message.as_option_mut() {
                d.caption = t;
            }
        }
        let mut out = match header.and_then(|h| convert_plain(&h, id.clone(), from_me, sender.clone(), push_name.clone(), ts)) {
            Some(Item::New(m)) => m,
            _ => Msg { id, from_me, sender, push_name, ts, kind: x.kind, ..Default::default() },
        };
        let (q, fwd, score) = ctx_quote(x.ctx.as_ref());
        out.mentions = x.ctx.map(|c| c.mentioned_jid).unwrap_or_default();
        (out.quote, out.forwarded, out.fwd_score) = (q, fwd, score);
        out.text = x.text;
        out.cards = x.cards;
        out.text_in_card = x.text_in_card && !out.cards.is_empty();
        out.raw = x.raw.map(|r| encode_base(&r)).unwrap_or_default();
        if out.text.trim().is_empty() && out.cards.is_empty() && out.media.is_none() {
            return Some(Item::New(unsupported(m, out)));
        }
        return Some(Item::New(out));
    }

    let mut out = Msg { id, from_me, sender, push_name, ts, ..Default::default() };
    let media = |thumb: Option<&Vec<u8>>, mime: Option<&String>, size: Option<u64>| Media {
        thumb: thumb.cloned().unwrap_or_default(),
        proto: encode_base(m),
        mime: mime.cloned().unwrap_or_default(),
        size: size.unwrap_or(0),
        ..Default::default()
    };
    let ctx;
    if let Some(t) = &m.conversation {
        out.text = t.clone();
        ctx = None;
    } else if let Some(t) = m.extended_text_message.as_option() {
        out.text = t.text.clone().unwrap_or_default();
        out.bg = t.background_argb.unwrap_or(0);
        ctx = t.context_info.as_option();
        let title = t.title.clone().unwrap_or_default();
        let thumb = t.jpeg_thumbnail.clone().unwrap_or_default();
        let url = t.matched_text.clone().unwrap_or_default();
        if !url.is_empty() && (!title.is_empty() || !thumb.is_empty()) {
            // the sender picks this, so only ever a web link (never file: or an app's scheme)
            let lower = url.to_ascii_lowercase();
            let url = if lower.starts_with("http://") || lower.starts_with("https://") { url } else { format!("https://{url}") };
            out.link = Some(crate::store::LinkPreview { url, title, description: t.description.clone().unwrap_or_default(), thumb });
        }
    } else if let Some(i) = m.image_message.as_option() {
        out.kind = Kind::Image;
        out.text = i.caption.clone().unwrap_or_default();
        let mut md = media(i.jpeg_thumbnail.as_ref(), i.mimetype.as_ref(), i.file_length);
        md.w = i.width.unwrap_or(0);
        md.h = i.height.unwrap_or(0);
        out.media = Some(md);
        ctx = i.context_info.as_option();
    } else if let Some(v) = m.video_message.as_option().or(m.ptv_message.as_option()) {
        out.kind = if v.gif_playback.unwrap_or(false) { Kind::Gif } else { Kind::Video };
        out.text = v.caption.clone().unwrap_or_default();
        let mut md = media(v.jpeg_thumbnail.as_ref(), v.mimetype.as_ref(), v.file_length);
        md.w = v.width.unwrap_or(0);
        md.h = v.height.unwrap_or(0);
        md.seconds = v.seconds.unwrap_or(0);
        md.file_name = format!("video-{}.mp4", out.id);
        out.media = Some(md);
        ctx = v.context_info.as_option();
    } else if let Some(a) = m.audio_message.as_option() {
        out.kind = if a.ptt.unwrap_or(false) { Kind::Voice } else { Kind::Audio };
        let mut md = media(None, a.mimetype.as_ref(), a.file_length);
        md.seconds = a.seconds.unwrap_or(0);
        md.waveform = a.waveform.clone().unwrap_or_default();
        let ext = if md.mime.contains("ogg") { "ogg" } else if md.mime.contains("mpeg") { "mp3" } else { "m4a" };
        md.file_name = format!("audio-{}.{ext}", out.id);
        out.media = Some(md);
        ctx = a.context_info.as_option();
    } else if let Some(d) = m.document_message.as_option() {
        out.kind = Kind::Document;
        out.text = d.caption.clone().unwrap_or_default();
        let mut md = media(d.jpeg_thumbnail.as_ref(), d.mimetype.as_ref(), d.file_length);
        md.file_name = crate::media::display_file_name(&d.file_name.clone().or_else(|| d.title.clone()).unwrap_or_else(|| "document".into()));
        out.media = Some(md);
        ctx = d.context_info.as_option();
    } else if let Some(s) = m.sticker_message.as_option() {
        out.kind = Kind::Sticker;
        let mut md = media(s.png_thumbnail.as_ref(), s.mimetype.as_ref(), s.file_length);
        md.w = s.width.unwrap_or(0);
        md.h = s.height.unwrap_or(0);
        md.hash = s.file_sha256.as_ref().map(|h| hex(h)).unwrap_or_default();
        out.media = Some(md);
        ctx = s.context_info.as_option();
    } else if let Some(p) =
        m.poll_creation_message.as_option().or(m.poll_creation_message_v2.as_option()).or(m.poll_creation_message_v3.as_option()).or(m.poll_creation_message_v5.as_option()).or(m.poll_creation_message_v6.as_option())
    {
        out.kind = Kind::Poll;
        let secret = msg
            .message_context_info
            .as_option()
            .or(m.message_context_info.as_option())
            .and_then(|c| c.message_secret.clone())
            .unwrap_or_default();
        out.poll = Some(crate::store::Poll {
            question: p.name.clone().unwrap_or_default(),
            options: p.options.iter().filter_map(|o| o.option_name.clone()).collect(),
            multi: p.selectable_options_count.unwrap_or(0) != 1,
            secret,
            creator: if from_me { String::new() } else { out.sender.clone() },
            votes: Default::default(),
        });
        let mut t = p.name.clone().unwrap_or_default();
        for o in &p.options {
            if let Some(n) = &o.option_name {
                t.push_str("\n○ ");
                t.push_str(n);
            }
        }
        out.text = t;
        ctx = p.context_info.as_option();
    } else if let Some(e) = m.event_message.as_option() {
        let mut t = format!("📅 {}", e.name.clone().unwrap_or_else(|| "Event".into()));
        if e.is_canceled.unwrap_or(false) {
            t.push_str(" (canceled)");
        }
        if let Some(s) = e.start_time.filter(|s| *s > 0) {
            t.push_str("\n");
            t.push_str(&local_time(s));
            if let Some(end) = e.end_time.filter(|e| *e > s) {
                t.push_str(" – ");
                // the same day: just the time it ends
                let day = |x: i64| local_time(x).rsplit_once(", ").map(|(d, _)| d.to_string());
                match (day(s), day(end)) {
                    (Some(a), Some(b)) if a == b => t.push_str(local_time(end).rsplit_once(", ").map_or("", |(_, h)| h)),
                    _ => t.push_str(&local_time(end)),
                }
            }
        }
        if let Some(l) = e.location.as_option().and_then(|l| l.name.clone()).filter(|n| !n.is_empty()) {
            t.push_str(&format!("
📍 {l}"));
        }
        if let Some(d) = e.description.clone().filter(|d| !d.is_empty()) {
            t.push_str(&format!("

{d}"));
        }
        if let Some(j) = e.join_link.clone().filter(|j| !j.is_empty()) {
            t.push_str(&format!("
{j}"));
        }
        out.text = t;
        ctx = e.context_info.as_option();
    } else if let Some(c) = m.scheduled_call_creation_message.as_option() {
        let when = c.scheduled_timestamp_ms.map(|ms| local_time(ms / 1000)).unwrap_or_default();
        out.text = format!("📞 Scheduled call: {}
{when}", c.title.clone().unwrap_or_default());
        ctx = None;
    } else if m.request_phone_number_message.is_set() {
        out.kind = Kind::System;
        out.text = "Asked for your phone number".into();
        ctx = None;
    } else if m.status_mention_message.is_set() || m.group_status_mention_message.is_set() {
        out.kind = Kind::System;
        out.text = "Mentioned this chat in a status update".into();
        ctx = None;
    } else if m.album_message.is_set()
        || m.placeholder_message.is_set()
        || m.enc_reaction_message.is_set()
        || m.enc_event_response_message.is_set()
        || m.enc_comment_message.is_set()
        || m.secret_encrypted_message.is_set()
        || m.message_history_bundle.is_set()
        || m.message_history_notice.is_set()
        || m.status_notification_message.is_set()
        || m.split_payment_update_message.is_set()
        || m.poll_add_option_message.is_set()
        || m.group_root_key_share.is_set()
        || m.root_secret_distribute_message.is_set()
        || m.request_location_update_message.is_set()
        || m.sticker_sync_rmr_message.is_set()
    {
        // an album's photos, votes, encrypted reactions… arrive as messages of their own
        return None;
    } else if m.sender_key_distribution_message.is_set()
        || m.keep_in_chat_message.is_set()
        || m.message_context_info.is_set() && is_empty_content(m)
    {
        return None;
    } else if is_empty_content(m) {
        return None;
    } else {
        return Some(Item::New(unsupported(m, out)));
    }
    let (q, fwd, score) = ctx_quote(ctx);
    out.mentions = ctx.map(|c| c.mentioned_jid.clone()).unwrap_or_default();
    out.quote = q;
    out.forwarded = fwd;
    out.fwd_score = score;
    Some(Item::New(out))
}

/// Says what kind of message it is that can't be shown.
fn unsupported(m: &wa::Message, mut out: Msg) -> Msg {
    let what = message_type(m);
    log::warn!("unsupported message type {what}");
    out.kind = Kind::Other;
    out.text = format!("This message ({what}) isn't supported here. Open WhatsApp on your phone to see it.");
    out
}

/// The name of the first field set in a message, to say what an unsupported one is.
fn message_type(m: &wa::Message) -> String {
    match serde_json::to_value(m) {
        Ok(serde_json::Value::Object(o)) => o
            .into_iter()
            .find(|(k, v)| !v.is_null() && !k.contains("context") && !matches!(v, serde_json::Value::Array(a) if a.is_empty()))
            .map(|(k, _)| k.trim_end_matches("_message").trim_end_matches("Message").replace('_', " "))
            .unwrap_or_else(|| "unknown".into()),
        _ => "unknown".into(),
    }
}

pub fn local_time(secs: i64) -> String {
    use chrono::TimeZone;
    chrono::Local.timestamp_opt(secs, 0).single().map(|t| t.format("%a %d %b %Y, %H:%M").to_string()).unwrap_or_default()
}

fn is_empty_content(m: &wa::Message) -> bool {
    m.encode_to_vec().len() < 4 || (m.conversation.is_none() && !m.extended_text_message.is_set() && m.message_context_info.is_set() && {
        let mut c = m.clone();
        c.message_context_info = MessageField::none();
        c.encode_to_vec().is_empty()
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn read_receipts_go_back_where_messages_came_from() {
        use super::read_groups;
        let m = |id: &str, s: &str, v: &str| (id.to_string(), s.to_string(), v.to_string());
        // a chat shown under the number, with messages that came from the private ID
        let g = read_groups("1@s.whatsapp.net", vec![m("a", "", "9@lid"), m("b", "", ""), m("c", "", "9@lid")]);
        assert_eq!(g, vec![(("9@lid".into(), None), vec!["a".into(), "c".into()]), (("1@s.whatsapp.net".into(), None), vec!["b".into()])]);
        // groups: the chat stays, the member is the address they wrote from
        let g = read_groups("5@g.us", vec![m("a", "1@s.whatsapp.net", "9@lid"), m("b", "2@s.whatsapp.net", "")]);
        assert_eq!(g[0], (("5@g.us".into(), Some("9@lid".into())), vec!["a".into()]));
        assert_eq!(g[1], (("5@g.us".into(), Some("2@s.whatsapp.net".into())), vec!["b".into()]));
    }

    #[test]
    fn history_receipts_give_the_ticks() {
        use super::{receipts_status, wa, Status};
        let r = |rc: Option<i64>, rd: Option<i64>| {
            let mut u = wa::UserReceipt::default();
            u.receipt_timestamp = rc;
            u.read_timestamp = rd;
            u
        };
        assert_eq!(receipts_status(&[]), None);
        assert_eq!(receipts_status(&[r(Some(1), None)]), Some(Status::Delivered));
        assert_eq!(receipts_status(&[r(Some(1), Some(2))]), Some(Status::Read));
        // a group: one has read it, one only got it
        assert_eq!(receipts_status(&[r(Some(1), Some(2)), r(Some(1), None)]), Some(Status::Delivered));
    }

    #[test]
    fn forwards_carry_the_label_and_the_count() {
        use super::*;
        let parse = |m: &wa::Message| match convert(m, "X".into(), false, "a@s.whatsapp.net".into(), String::new(), 1) {
            Some(Item::New(m)) => m,
            _ => panic!("not a message"),
        };
        // your own message: no label, and the quote it replied to is dropped
        let mut ctx = wa::ContextInfo::default();
        ctx.stanza_id = Some("Q".into());
        let mut own = wa::Message::text_with_context("hi".to_string(), ctx);
        assert!(parse(&own).quote.is_some());
        mark_forwarded(&mut own, 0);
        let m = parse(&own);
        assert!(!m.forwarded && m.quote.is_none());
        assert_eq!(m.text, "hi");
        // someone else's: "Forwarded", counted
        let mut other = wa::Message::text("hi".to_string());
        mark_forwarded(&mut other, 1);
        let m = parse(&other);
        assert!(m.forwarded && !m.forwarded_many());
        assert_eq!((m.fwd_score, m.text.as_str()), (1, "hi"));
        // a photo that came with its own count goes on counting from it
        let mut c = wa::ContextInfo::default();
        c.is_forwarded = Some(true);
        c.forwarding_score = Some(4);
        let mut img = wa::message::ImageMessage::default();
        img.context_info = MessageField::some(c);
        let mut photo = wa::Message::default();
        photo.image_message = MessageField::some(img);
        assert_eq!(parse(&photo).fwd_score, 4);
        mark_forwarded(&mut photo, 2);
        let m = parse(&photo);
        assert_eq!(m.fwd_score, 5);
        assert!(m.forwarded_many());
    }

    #[test]
    fn privacy_names_match_the_wire() {
        assert_eq!(privacy_wire("ReadReceipts"), "readreceipts");
        assert_eq!(privacy_wire("GroupAdd"), "groupadd");
        assert_eq!(privacy_wire("MatchLastSeen"), "match_last_seen");
        assert_eq!(privacy_wire("Contacts"), "contacts");
        assert_eq!(privacy_wire("Other(\"calladd2\")"), "calladd2");
    }

    #[test]
    fn upload_errors_are_short() {
        let e = "Upload failed 503 body=<!DOCTYPE html>\n<html lang=\"en\">\n<head><title>Error</title>";
        assert_eq!(super::upload_status(e), Some(503));
        assert_eq!(super::short_error(e), "Upload failed 503");
        assert_eq!(super::upload_status("connection reset"), None);
        assert_eq!(super::short_error(&"x".repeat(300)).chars().count(), 201);
    }

    use super::*;

    fn text_of(m: &wa::Message) -> Option<(Kind, String)> {
        match convert(m, "X".into(), false, "a@s.whatsapp.net".into(), String::new(), 1) {
            Some(Item::New(m)) => Some((m.kind, m.text)),
            _ => None,
        }
    }

    #[test]
    fn places_and_events_made_here() {
        // a place goes with its name, address and little map, and shows as a map card
        let p = crate::place::Place { lat: 32.0753, lon: 34.7745, name: " Dizengoff Center ".into(), address: "Tel Aviv".into(), accuracy: 0.0 };
        let m = location_message(&p, vec![1, 2, 3]);
        let l = m.location_message.as_option().unwrap();
        assert_eq!((l.degrees_latitude, l.degrees_longitude), (Some(32.0753), Some(34.7745)));
        assert_eq!(l.name.as_deref(), Some("Dizengoff Center"));
        assert_eq!(l.jpeg_thumbnail.as_deref(), Some(&[1u8, 2, 3][..]));
        assert_eq!(l.accuracy_in_meters, None);
        let Some(Item::New(got)) = convert(&m, "L".into(), true, String::new(), String::new(), 1) else { panic!() };
        assert_eq!(got.kind, Kind::Location);
        assert!(got.cards.first().is_some_and(|c| c.map && c.title == "Dizengoff Center" && c.thumb == vec![1, 2, 3]));
        // where you are: no name, how sure
        let here = crate::place::Place { lat: 1.5, lon: 2.5, accuracy: 38.6, ..Default::default() };
        let l = location_message(&here, vec![]).location_message.unwrap();
        assert_eq!((l.name, l.accuracy_in_meters, l.jpeg_thumbnail), (None, Some(39), None));

        // an event on one day shows when it ends as just the time
        use chrono::TimeZone;
        let start = chrono::Local.with_ymd_and_hms(2027, 1, 16, 19, 0, 0).unwrap().timestamp();
        let ev = NewEvent { name: " Pizza night ".into(), description: String::new(), start, end: Some(start + 2 * 3600), place: "Mom's".into() };
        let m = ev.message();
        let e = m.event_message.as_option().unwrap();
        assert_eq!((e.name.as_deref(), e.description.as_deref()), (Some("Pizza night"), None));
        assert_eq!(e.location.as_option().and_then(|l| l.name.as_deref()), Some("Mom's"));
        let (_, t) = text_of(&m).unwrap();
        assert!(t.contains("Pizza night") && t.contains("Sat 16 Jan 2027, 19:00 – 21:00") && t.contains("Mom's"), "{t}");
        // over two days, both dates
        let ev = NewEvent { end: Some(start + 26 * 3600), ..ev };
        let (_, t) = text_of(&ev.message()).unwrap();
        assert!(t.contains("19:00 – Sun 17 Jan 2027, 21:00"), "{t}");
    }

    #[test]
    fn view_once_goes_out_marked_and_keeps_nothing_here() {
        let mut im = wa::message::ImageMessage::default();
        im.caption = Some("just for you".into());
        im.jpeg_thumbnail = Some(vec![1, 2, 3]);
        let mut m = wa::Message::default();
        m.image_message = MessageField::some(im);
        let out = view_once(m);
        assert!(out.is_view_once());
        let inner = out.view_once_message_v2.as_option().and_then(|f| f.message.as_option()).expect("wrapped");
        assert_eq!(inner.image_message.as_option().and_then(|i| i.view_once), Some(true));
        // ours, as the app shows it: "Photo" with the ①, no picture to show or keys to fetch it
        let Some(Item::New(local)) = convert(&out, "X".into(), true, String::new(), String::new(), 1) else { panic!("not a message") };
        assert!(local.once && local.media.is_none());
        assert_eq!(local.kind, Kind::Image);
        assert_eq!(local.preview(), "View once photo");
        assert_eq!(local.once_label(false), "Photo");
        let opened = Msg { status: Status::Played, ..local };
        assert_eq!((opened.preview().as_str(), opened.once_label(false)), ("View once photo · Opened", "Opened"));
        // a video too; a file can't be view once and goes as it is
        let mut v = wa::Message::default();
        v.video_message = MessageField::some(wa::message::VideoMessage::default());
        assert_eq!(text_of(&view_once(v)).map(|t| t.0), Some(Kind::Video));
        let mut d = wa::Message::default();
        d.document_message = MessageField::some(wa::message::DocumentMessage::default());
        assert!(!view_once(d).is_view_once());
        // an ordinary photo is untouched
        let mut p = wa::Message::default();
        p.image_message = MessageField::some(wa::message::ImageMessage::default());
        let Some(Item::New(plain)) = convert(&p, "Y".into(), false, "a@s.whatsapp.net".into(), String::new(), 1) else { panic!() };
        assert!(!plain.once && plain.media.is_some());
    }

    #[test]
    fn hd_copies_name_their_first_version() {
        use wa::message_association::AssociationType as A;
        let make = |kind: A, outside: bool| {
            let mut key = wa::MessageKey::default();
            key.id = Some("FIRST".into());
            let mut a = wa::MessageAssociation::default();
            a.association_type = Some(kind);
            a.parent_message_key = MessageField::some(key);
            let mut info = wa::MessageContextInfo::default();
            info.message_association = MessageField::some(a);
            let mut v = wa::message::VideoMessage::default();
            v.width = Some(1280);
            let mut inner = wa::Message::default();
            inner.video_message = MessageField::some(v);
            let mut m = wa::Message::default();
            if outside {
                m.message_context_info = MessageField::some(info);
            } else {
                inner.message_context_info = MessageField::some(info);
            }
            let mut f = wa::message::FutureProofMessage::default();
            f.message = MessageField::some(inner);
            m.associated_child_message = MessageField::some(f);
            convert(&m, "X".into(), false, "a@s.whatsapp.net".into(), String::new(), 1)
        };
        for outside in [true, false] {
            match make(A::HD_VIDEO_DUAL_UPLOAD, outside) {
                Some(Item::Hd { target, msg }) => assert_eq!((target.as_str(), msg.media.unwrap().w), ("FIRST", 1280)),
                _ => panic!("not an HD copy"),
            }
            assert!(make(A::HEVC_VIDEO_DUAL_UPLOAD, outside).is_none());
            // photos of an album stay messages of their own
            assert!(matches!(make(A::MEDIA_ALBUM, outside), Some(Item::New(_))));
        }
    }

    #[test]
    fn wrapped_and_new_message_types() {
        // a document with a caption is wrapped in a future-proof message
        let mut d = wa::message::DocumentMessage::default();
        d.file_name = Some("a.pdf".into());
        d.caption = Some("see this".into());
        let mut inner = wa::Message::default();
        inner.document_message = MessageField::some(d);
        let mut fp = wa::message::FutureProofMessage::default();
        fp.message = MessageField::some(inner);
        let mut m = wa::Message::default();
        m.document_with_caption_message = MessageField::some(fp);
        assert_eq!(text_of(&m), Some((Kind::Document, "see this".into())));

        // round video notes are videos
        let mut m = wa::Message::default();
        m.ptv_message = MessageField::some(wa::message::VideoMessage::default());
        assert_eq!(text_of(&m).map(|t| t.0), Some(Kind::Video));

        // events show their name
        let mut e = wa::message::EventMessage::default();
        e.name = Some("Picnic".into());
        let mut m = wa::Message::default();
        m.event_message = MessageField::some(e);
        assert!(text_of(&m).unwrap().1.contains("Picnic"));

        // the album header is not a message of its own
        let mut m = wa::Message::default();
        m.album_message = MessageField::some(wa::message::AlbumMessage::default());
        assert_eq!(text_of(&m), None);
    }

    #[test]
    fn unsupported_types_are_named() {
        let mut m = wa::Message::default();
        let mut c = wa::message::Call::default();
        c.call_reason = Some("testing".into());
        m.call = MessageField::some(c);
        let (k, t) = text_of(&m).unwrap();
        assert_eq!(k, Kind::Other);
        assert!(t.contains("(call)"), "{t}");
    }

    #[test]
    fn business_messages_keep_their_picture_text_and_buttons() {
        use crate::store::CardAct;
        use wa::hydrated_template_button::{HydratedButton as B, HydratedQuickReplyButton, HydratedURLButton};
        use wa::message::template_message::{hydrated_four_row_template::Title, HydratedFourRowTemplate};
        let mut h = HydratedFourRowTemplate::default();
        h.title = Some(Title::ImageMessage(Default::default()));
        h.hydrated_content_text = Some("Your order is ready".into());
        let mut q = HydratedQuickReplyButton::default();
        q.display_text = Some("Thanks".into());
        let mut u = HydratedURLButton::default();
        (u.display_text, u.url) = (Some("Track".into()), Some("https://example.com/t".into()));
        for b in [B::QuickReplyButton(Box::new(q)), B::UrlButton(Box::new(u))] {
            let mut x = wa::HydratedTemplateButton::default();
            x.hydrated_button = Some(b);
            h.hydrated_buttons.push(x);
        }
        let mut t = wa::message::TemplateMessage::default();
        t.hydrated_template = MessageField::some(h);
        let mut m = wa::Message::default();
        m.template_message = MessageField::some(t);
        let Some(Item::New(m)) = convert(&m, "X".into(), false, "a@s.whatsapp.net".into(), String::new(), 1) else { panic!() };
        assert_eq!((m.kind, m.text.as_str()), (Kind::Image, "Your order is ready"));
        let acts: Vec<&CardAct> = m.cards[0].buttons.iter().map(|b| &b.act).collect();
        assert_eq!(acts, [&CardAct::Reply, &CardAct::Open("https://example.com/t".into())]);
        // the picture alone can be downloaded and forwarded, with the text as its caption
        let inner = wa::Message::decode_from_slice(&m.media.unwrap().proto).unwrap();
        assert_eq!(inner.image_message.as_option().unwrap().caption.as_deref(), Some("Your order is ready"));
    }

    #[test]
    fn pins_say_what_and_until_when() {
        use wa::message::pin_in_chat_message::Type as T;
        let make = |t: T| {
            let mut p = wa::message::PinInChatMessage::default();
            let mut k = wa::MessageKey::default();
            k.id = Some("TARGET".into());
            p.key = MessageField::some(k);
            p.r#type = Some(t);
            let mut m = wa::Message::default();
            m.pin_in_chat_message = MessageField::some(p);
            match convert(&m, "X".into(), false, "a@s.whatsapp.net".into(), String::new(), 100) {
                Some(Item::Pinned(p)) => (p.id, p.until),
                _ => panic!(),
            }
        };
        assert_eq!(make(T::PinForAll), ("TARGET".into(), 100 + 7 * 86400));
        assert_eq!(make(T::UnpinForAll), ("TARGET".into(), 0));
    }
}
