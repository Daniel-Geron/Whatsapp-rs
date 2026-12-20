//! Local copy of chats, contacts and messages.
//!
//! WhatsApp keeps messages only on the phone; a linked device gets them once through history
//! sync and then live. The protocol library persists the session (keys, device identity) in
//! its own SQLite file, and this module keeps what the UI shows in `chats.json`.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// Most messages kept per chat (newest win). Keeps the file and memory small.
pub const KEEP_PER_CHAT: usize = 1500;

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| ".".into());
    let d = base.join("whatsapp-rs");
    let _ = std::fs::create_dir_all(&d);
    d
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, PartialOrd, Ord)]
pub enum Status {
    Error,
    #[default]
    Pending,
    Sent,
    Delivered,
    Read,
    Played,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Kind {
    #[default]
    Text,
    Image,
    Video,
    Gif,
    Audio,
    Voice,
    Document,
    Sticker,
    Location,
    Contact,
    Poll,
    /// "Messages are end-to-end encrypted", group events…
    System,
    /// Something this client can't show; the text says what it is.
    Other,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Quote {
    pub id: String,
    #[serde(default)]
    pub sender: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Media {
    /// Small inline JPEG preview (from the message itself; no download needed).
    #[serde(default, with = "b64", skip_serializing_if = "Vec::is_empty")]
    pub thumb: Vec<u8>,
    /// The encoded `wa::Message` (unwrapped) carrying the media keys, for downloading.
    #[serde(default, with = "b64", skip_serializing_if = "Vec::is_empty")]
    pub proto: Vec<u8>,
    #[serde(default)]
    pub file_name: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub size: u64,
    /// Stickers: hex SHA-256 of the file, the key of the local sticker cache.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hash: String,
    #[serde(default)]
    pub w: u32,
    #[serde(default)]
    pub h: u32,
    #[serde(default)]
    pub seconds: u32,
    /// Voice messages: loudness bars (0-100) as the sender's phone measured them.
    #[serde(default, with = "b64", skip_serializing_if = "Vec::is_empty")]
    pub waveform: Vec<u8>,
    /// The HD copy that followed a photo or video has taken the place of the first one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hd: bool,
    /// Where the downloaded file was saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<PathBuf>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Msg {
    pub id: String,
    pub from_me: bool,
    /// Author (user JID without device), empty for our own messages.
    #[serde(default)]
    pub sender: String,
    /// The private ID (LID) the message came from, when the chat or sender is shown under a
    /// phone number instead. Read receipts must go back to this address, or the phone can't
    /// match them to its chat and keeps the messages unread.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub via: String,
    #[serde(default)]
    pub push_name: String,
    /// Unix seconds.
    pub ts: i64,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<Quote>,
    #[serde(default)]
    pub status: Status,
    /// (reactor JID, emoji)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<(String, String)>,
    #[serde(default)]
    pub edited: bool,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default)]
    pub forwarded: bool,
    #[serde(default)]
    pub starred: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<Media>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<Poll>,
    /// The preview card of a link in the text (made by the sender's app).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkPreview>,
    /// Boxes under the text: contacts, places, invitations, buttons.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<Card>,
    /// The cards say it all; the text is only for previews and searching.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub text_in_card: bool,
    /// Contacts and places: the encoded message, for forwarding.
    #[serde(default, with = "b64", skip_serializing_if = "Vec::is_empty")]
    pub raw: Vec<u8>,
    /// Couldn't be decrypted yet; the real message takes its place when it comes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waiting: bool,
    /// People @mentioned in the text (their JIDs; the text has "@" + the JID's number).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
}

/// A box in a message: a contact, a place, an invitation, or just buttons (see `kinds.rs`).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Card {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sub: String,
    /// Small JPEG picture.
    #[serde(default, with = "b64", skip_serializing_if = "Vec::is_empty")]
    pub thumb: Vec<u8>,
    /// The picture is a map: shown wide across the top, with a pin in the middle.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub map: bool,
    /// A person: shown with a profile picture (theirs, if `jid` is known).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub person: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub jid: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<CardButton>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CardButton {
    pub label: String,
    pub act: CardAct,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum CardAct {
    /// Opens a web page.
    Open(String),
    /// Opens a chat with this person.
    Chat(String),
    Copy(String),
    /// Answers with the button's text.
    Reply,
    Join { group: String, code: String, expires: i64 },
}

/// A message pinned to the top of a chat, or unpinned again (`until` 0).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct PinnedMsg {
    pub id: String,
    pub ts: i64,
    pub until: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct LinkPreview {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// Small JPEG of the page's picture.
    #[serde(default, with = "b64", skip_serializing_if = "Vec::is_empty")]
    pub thumb: Vec<u8>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Poll {
    pub question: String,
    pub options: Vec<String>,
    /// More than one answer allowed.
    #[serde(default)]
    pub multi: bool,
    /// The poll's message secret: votes are encrypted with it.
    #[serde(default, with = "b64", skip_serializing_if = "Vec::is_empty")]
    pub secret: Vec<u8>,
    /// Who created it, as the poll was addressed (phone number or LID); empty = us.
    #[serde(default)]
    pub creator: String,
    /// Voter ("me" for us) → the options they chose.
    #[serde(default)]
    pub votes: HashMap<String, Vec<usize>>,
}

impl Poll {
    /// (votes per option, people who voted)
    pub fn tally(&self) -> (Vec<usize>, usize) {
        let mut n = vec![0; self.options.len()];
        for v in self.votes.values() {
            for &i in v {
                if let Some(c) = n.get_mut(i) {
                    *c += 1;
                }
            }
        }
        (n, self.votes.values().filter(|v| !v.is_empty()).count())
    }
}

impl Msg {
    /// One-line description for the chat list and notifications.
    pub fn preview(&self) -> String {
        if self.revoked {
            return if self.from_me { "You deleted this message".into() } else { "This message was deleted".into() };
        }
        let label = match self.kind {
            Kind::Image => "📷 Photo",
            Kind::Video => "🎥 Video",
            Kind::Gif => "GIF",
            Kind::Audio => "🎵 Audio",
            Kind::Voice => "🎤 Voice message",
            Kind::Document => "📄 Document",
            Kind::Sticker => "Sticker",
            Kind::Location => "📍 Location",
            Kind::Contact => "👤 Contact",
            Kind::Poll => "📊 Poll",
            _ => "",
        };
        // the whole message, lines joined (long ones are cut where they're shown)
        let mut text = crate::format::plain(&self.text.split_whitespace().collect::<Vec<_>>().join(" "));
        if let Some((i, _)) = text.char_indices().nth(400) {
            text.truncate(i);
            text.push('…');
        }
        let text = text.as_str();
        match (label.is_empty(), text.is_empty()) {
            (true, _) => text.to_string(),
            (false, true) => {
                if self.kind == Kind::Document && !self.media.as_ref().map_or(true, |m| m.file_name.is_empty()) {
                    format!("📄 {}", self.media.as_ref().unwrap().file_name)
                } else {
                    label.to_string()
                }
            }
            (false, false) => format!("{} {}", label.split(' ').next().unwrap_or(""), text),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Reacted {
    /// "me" or the person's JID.
    pub who: String,
    pub emoji: String,
    /// The message reacted to.
    pub target: String,
    pub ts: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Chat {
    pub id: String,
    /// Group subject or the name history sync gave the conversation.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub unread: u32,
    #[serde(default)]
    pub marked_unread: bool,
    /// Pin time (unix secs); 0 = not pinned.
    #[serde(default)]
    pub pinned: i64,
    /// Pinned on this computer only (unix secs, 0 = no). Unlimited, unlike the phone's 3.
    #[serde(default)]
    pub local_pin: i64,
    /// Hidden on this computer: not in the chat list, no notifications, no unread counts.
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub archived: bool,
    /// Messages pinned for everyone in the chat.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<PinnedMsg>,
    /// Muted until (unix secs); -1 = forever; 0 = not muted.
    #[serde(default)]
    pub muted_until: i64,
    /// Your own order for pinned chats (set by Move up / down); 0 = by pin time.
    #[serde(default)]
    pub pin_order: i64,
    /// Disappearing messages timer (seconds); 0 = off.
    #[serde(default)]
    pub ephemeral: u32,
    /// Last activity, for sorting chats without messages.
    #[serde(default)]
    pub last_ts: i64,
    #[serde(default)]
    pub messages: Vec<Msg>,
    /// Messages deleted for me: history sync must not bring them back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted: Vec<String>,
    /// The latest reaction, shown in the chat list until a newer message comes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reaction: Option<Reacted>,
    /// Typing indicator: (who, until unix secs). Not saved.
    #[serde(skip)]
    pub typing: Option<(String, i64)>,
}

impl Chat {
    pub fn is_group(&self) -> bool {
        self.id.ends_with("@g.us")
    }

    pub fn muted(&self, now: i64) -> bool {
        self.muted_until == -1 || self.muted_until > now
    }

    /// When it was pinned (here or on the phone); 0 = not pinned.
    pub fn pin_ts(&self) -> i64 {
        let t = self.pinned.max(self.local_pin);
        if t > 0 && self.pin_order != 0 { self.pin_order } else { t }
    }

    pub fn sort_ts(&self) -> i64 {
        self.messages.last().map_or(self.last_ts, |m| m.ts.max(self.last_ts))
    }

    /// Pins or unpins a message. Whatever happened last wins, in whichever order it's heard of.
    pub fn pin(&mut self, p: PinnedMsg) {
        match self.pins.iter_mut().find(|x| x.id == p.id) {
            Some(x) if x.ts > p.ts => {}
            Some(x) => *x = p,
            None => self.pins.push(p),
        }
        self.pins.sort_by_key(|p| p.ts);
        let extra = self.pins.len().saturating_sub(20);
        self.pins.drain(..extra);
    }

    /// The (up to 3) messages pinned now that are still here, oldest pin first.
    pub fn pinned_now(&self, now: i64) -> Vec<String> {
        let v: Vec<String> = self.pins.iter().filter(|p| p.until > now && self.find(&p.id).is_some_and(|i| !self.messages[i].revoked)).map(|p| p.id.clone()).collect();
        v[v.len().saturating_sub(3)..].to_vec()
    }

    pub fn find(&self, id: &str) -> Option<usize> {
        self.messages.iter().rposition(|m| m.id == id)
    }

    /// Puts the HD copy of a photo or video in place of the first, smaller one. Returns false
    /// if the first one isn't here.
    pub fn set_hd(&mut self, target: &str, child: &Msg) -> bool {
        let Some(i) = self.find(target) else { return false };
        if let (Some(old), Some(new)) = (self.messages[i].media.as_mut(), child.media.as_ref()) {
            let (local, name) = (old.local.take(), std::mem::take(&mut old.file_name));
            let thumb = if new.thumb.is_empty() { std::mem::take(&mut old.thumb) } else { new.thumb.clone() };
            *old = Media { local, file_name: name, thumb, hd: true, ..new.clone() };
        }
        // it may have been stored as a message of its own before
        self.messages.retain(|m| m.id != child.id);
        true
    }

    /// Inserts or replaces a message, keeping time order. Returns true if it was new.
    /// Removes a message here only ("Delete for me"); true if it was here.
    pub fn delete_for_me(&mut self, id: &str) -> bool {
        if !self.deleted.iter().any(|d| d == id) {
            self.deleted.push(id.to_string());
            if self.deleted.len() > 1000 {
                self.deleted.remove(0);
            }
        }
        match self.find(id) {
            Some(i) => {
                self.messages.remove(i);
                true
            }
            None => false,
        }
    }

    pub fn upsert(&mut self, m: Msg) -> bool {
        if self.deleted.contains(&m.id) {
            return false;
        }
        if let Some(i) = self.find(&m.id) {
            if m.waiting {
                return false;
            }
            if self.messages[i].waiting {
                // counts as new: this is when there's something to read
                self.messages.remove(i);
                return self.upsert(m);
            }
            let old = &mut self.messages[i];
            // keep things learned later (receipts, reactions, edits, downloads)
            let status = old.status.max(m.status);
            let reactions = std::mem::take(&mut old.reactions);
            let local = old.media.as_mut().and_then(|x| x.local.take());
            let hd = old.media.take().filter(|x| x.hd);
            let (edited, revoked, text) = (old.edited, old.revoked, std::mem::take(&mut old.text));
            let via = std::mem::take(&mut old.via);
            *old = m;
            if old.via.is_empty() {
                old.via = via;
            }
            old.status = status;
            if old.reactions.is_empty() {
                old.reactions = reactions;
            }
            if hd.is_some() && old.media.is_some() {
                old.media = hd;
            }
            if let (Some(md), Some(l)) = (old.media.as_mut(), local) {
                md.local = Some(l);
            }
            if edited {
                old.edited = true;
                old.text = text;
            }
            old.revoked |= revoked;
            return false;
        }
        let pos = self.messages.partition_point(|x| x.ts <= m.ts);
        self.messages.insert(pos, m);
        if self.messages.len() > KEEP_PER_CHAT {
            let n = self.messages.len() - KEEP_PER_CHAT;
            self.messages.drain(..n);
        }
        true
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Contact {
    /// Name saved in the phone's address book.
    #[serde(default)]
    pub name: String,
    /// The name the person set for themselves.
    #[serde(default)]
    pub push_name: String,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Store {
    /// Our own phone JID (user@s.whatsapp.net) and LID.
    #[serde(default)]
    pub me: String,
    #[serde(default)]
    pub me_lid: String,
    #[serde(default)]
    pub my_name: String,
    #[serde(default)]
    pub contacts: HashMap<String, Contact>,
    /// LID user JID -> phone user JID, so a person shows up as one chat.
    #[serde(default)]
    pub lid_pn: HashMap<String, String>,
    #[serde(default)]
    pub chats: HashMap<String, Chat>,
    /// Favorite stickers, newest first: synced from the phone plus ones added here.
    #[serde(default)]
    pub stickers: Vec<FavSticker>,
    /// The phone's favorite stickers were fetched once (sessions linked before stickers
    /// existed here never got them).
    #[serde(default)]
    pub stickers_synced: bool,
    /// Messages typed but not sent yet, per chat, and the "@Name"s picked in them.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub drafts: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub draft_mentions: HashMap<String, Vec<(String, String)>>,
    #[serde(skip)]
    pub dirty: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct FavSticker {
    pub hash: String,
    /// An encoded `wa::Message` with a sticker message, for downloading it.
    #[serde(default, with = "b64")]
    pub proto: Vec<u8>,
    #[serde(default)]
    pub ts: i64,
}

/// The protocol library's session database (keys, device identity). A new link gets a new
/// file, so a database that is still locked after a logout is never reused.
pub fn session_db() -> PathBuf {
    let marker = data_dir().join("session.txt");
    let name = std::fs::read_to_string(&marker).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    data_dir().join(name.unwrap_or_else(|| "session.db".into()))
}

/// Forgets the current session: deletes its database (best effort) and points to a new one.
pub fn new_session_db() {
    let old = session_db();
    for ext in ["", "-wal", "-shm"] {
        let mut p = old.clone().into_os_string();
        p.push(ext);
        let _ = std::fs::remove_file(PathBuf::from(p));
    }
    // clean up older leftovers too
    if let Ok(rd) = std::fs::read_dir(data_dir()) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with("session") && n.contains(".db") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let name = format!("session-{}.db", chrono::Utc::now().timestamp());
    let _ = std::fs::write(data_dir().join("session.txt"), name);
}

fn path() -> PathBuf {
    data_dir().join("chats.json")
}

impl Store {
    pub fn load() -> Store {
        let mut s: Store = std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        // stickers saved before the sticker cache existed
        for c in s.chats.values_mut() {
            for m in &mut c.messages {
                if let (Kind::Sticker, Some(md)) = (m.kind, m.media.as_mut()) {
                    if md.hash.is_empty() {
                        md.hash = crate::net::sticker_hash(&md.proto);
                    }
                }
            }
        }
        s
    }

    /// Adds or removes a favorite sticker; true when it changed something.
    pub fn set_favorite(&mut self, hash: &str, proto: Vec<u8>, ts: i64, on: bool) -> bool {
        let at = self.stickers.iter().position(|f| f.hash == hash);
        match (at, on) {
            (None, true) => {
                self.stickers.insert(0, FavSticker { hash: hash.to_string(), proto, ts });
                self.stickers.sort_by(|a, b| b.ts.cmp(&a.ts));
            }
            (Some(i), false) => {
                self.stickers.remove(i);
            }
            _ => return false,
        }
        self.dirty = true;
        true
    }

    pub fn save(&mut self) {
        if let Ok(b) = serde_json::to_vec(self) {
            let tmp = path().with_extension("tmp");
            if std::fs::write(&tmp, b).is_ok() {
                let _ = std::fs::rename(&tmp, path());
            }
        }
        self.dirty = false;
    }

    pub fn wipe() {
        let _ = std::fs::remove_file(path());
    }

    /// Canonical id for a JID string: phone number JID when the LID is known.
    pub fn canon(&self, jid: &str) -> String {
        if jid.ends_with("@lid") {
            if let Some(pn) = self.lid_pn.get(jid) {
                return pn.clone();
            }
        }
        jid.to_string()
    }

    /// The private ID (LID) known for a phone-number JID.
    pub fn lid_of(&self, pn: &str) -> Option<&str> {
        self.lid_pn.iter().find(|(_, p)| p.as_str() == pn).map(|(l, _)| l.as_str())
    }

    pub fn learn_lid(&mut self, lid: &str, pn: &str) {
        if lid.ends_with("@lid") && pn.ends_with("@s.whatsapp.net") && self.lid_pn.get(lid).map(String::as_str) != Some(pn) {
            self.lid_pn.insert(lid.to_string(), pn.to_string());
            // merge a chat that was created under the LID before we knew the number
            if let Some(old) = self.chats.remove(lid) {
                let chat = self.chat(pn);
                for m in old.messages {
                    chat.upsert(m);
                }
                chat.unread += old.unread;
                if chat.name.is_empty() {
                    chat.name = old.name;
                }
                chat.last_ts = chat.last_ts.max(old.last_ts);
            }
            // the same person under their number: message senders and reactions, so a
            // reaction changed later replaces theirs instead of showing twice
            for c in self.chats.values_mut() {
                for m in &mut c.messages {
                    if m.sender == lid {
                        m.sender = pn.to_string();
                    }
                    if m.reactions.iter().any(|(w, _)| w == lid) {
                        for r in &mut m.reactions {
                            if r.0 == lid {
                                r.0 = pn.to_string();
                            }
                        }
                        dedupe_reactions(&mut m.reactions);
                    }
                }
            }
            if let Some(c) = self.contacts.remove(lid) {
                let e = self.contacts.entry(pn.to_string()).or_default();
                if e.name.is_empty() {
                    e.name = c.name;
                }
                if e.push_name.is_empty() {
                    e.push_name = c.push_name;
                }
            }
            self.dirty = true;
        }
    }

    /// Same person, phone-number id; "me" and our own JIDs stay "me".
    pub fn canon_reactor(&self, who: &str) -> String {
        let w = self.canon(who);
        if who == "me" || (!self.me.is_empty() && w == self.me) || (!self.me_lid.is_empty() && who == self.me_lid) { "me".into() } else { w }
    }

    pub fn chat(&mut self, id: &str) -> &mut Chat {
        self.chats.entry(id.to_string()).or_insert_with(|| Chat { id: id.to_string(), ..Default::default() })
    }

    pub fn is_me(&self, jid: &str) -> bool {
        !jid.is_empty() && (jid == self.me || jid == self.me_lid)
    }

    /// Display name of a person: address book name, then their own name, then the number.
    pub fn person_name(&self, jid: &str) -> String {
        let jid = self.canon(jid);
        if self.is_me(&jid) {
            return "You".into();
        }
        if let Some(c) = self.contacts.get(&jid) {
            if !c.name.is_empty() {
                return c.name.clone();
            }
            if !c.push_name.is_empty() {
                return format!("~ {}", c.push_name);
            }
        }
        pretty_number(&jid)
    }

    pub fn chat_name(&self, chat: &Chat) -> String {
        if chat.is_group() || chat.id.ends_with("@newsletter") {
            if !chat.name.is_empty() {
                return chat.name.clone();
            }
            return "Group".into();
        }
        if chat.id == self.me {
            return format!("{} (You)", if self.my_name.is_empty() { pretty_number(&self.me) } else { self.my_name.clone() });
        }
        if let Some(c) = self.contacts.get(&chat.id) {
            if !c.name.is_empty() {
                return c.name.clone();
            }
        }
        if !chat.name.is_empty() {
            return chat.name.clone();
        }
        if let Some(c) = self.contacts.get(&chat.id) {
            if !c.push_name.is_empty() {
                return c.push_name.clone();
            }
        }
        pretty_number(&chat.id)
    }

    /// Chats sorted the WhatsApp way: pinned first (most recently pinned on top), then by
    /// last activity.
    pub fn sorted_ids(&self) -> Vec<String> {
        let mut v: Vec<&Chat> = self.chats.values().filter(|c| !c.messages.is_empty() || c.last_ts > 0 || c.pin_ts() > 0).collect();
        v.sort_by(|a, b| {
            (b.pin_ts() > 0)
                .cmp(&(a.pin_ts() > 0))
                .then(b.pin_ts().cmp(&a.pin_ts()))
                .then(b.sort_ts().cmp(&a.sort_ts()))
                .then(a.id.cmp(&b.id))
        });
        v.into_iter().map(|c| c.id.clone()).collect()
    }
}

/// "+972 50-123-4567"-ish from a JID; LIDs (hidden numbers) get a neutral label.
pub fn pretty_number(jid: &str) -> String {
    let user = jid.split('@').next().unwrap_or(jid);
    let user = user.split(':').next().unwrap_or(user);
    if jid.ends_with("@lid") {
        return "Unknown contact".into();
    }
    if user.chars().all(|c| c.is_ascii_digit()) && !user.is_empty() {
        format!("+{user}")
    } else {
        user.to_string()
    }
}

mod b64 {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        Ok(STANDARD.decode(s).unwrap_or_default())
    }
}

/// One reaction per person: the last one wins.
pub fn dedupe_reactions(r: &mut Vec<(String, String)>) {
    let mut seen = std::collections::HashSet::new();
    let mut keep: Vec<(String, String)> = r.drain(..).rev().filter(|(w, _)| seen.insert(w.clone())).collect();
    keep.reverse();
    *r = keep;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, ts: i64) -> Msg {
        Msg { id: id.into(), ts, text: id.into(), ..Default::default() }
    }

    #[test]
    fn learning_a_number_merges_a_persons_reactions() {
        let mut s = Store::default();
        let mut m = msg("a", 10);
        m.sender = "1@lid".into();
        m.reactions = vec![("1@lid".into(), "👍".into()), ("2@lid".into(), "😂".into()), ("972@s.whatsapp.net".into(), "❤".into())];
        s.chat("g@g.us").upsert(m);
        s.learn_lid("1@lid", "972@s.whatsapp.net");
        let m = &s.chats["g@g.us"].messages[0];
        assert_eq!(m.sender, "972@s.whatsapp.net");
        assert_eq!(m.reactions, vec![("2@lid".to_string(), "😂".to_string()), ("972@s.whatsapp.net".to_string(), "❤".to_string())]);
        s.me = "5@s.whatsapp.net".into();
        s.me_lid = "6@lid".into();
        assert_eq!(s.canon_reactor("6@lid"), "me");
        assert_eq!(s.canon_reactor("5@s.whatsapp.net"), "me");
        assert_eq!(s.canon_reactor("1@lid"), "972@s.whatsapp.net");
    }

    #[test]
    fn a_waiting_message_makes_room_for_the_real_one() {
        let mut c = Chat::default();
        assert!(c.upsert(Msg { waiting: true, ..msg("a", 5) }));
        assert!(c.upsert(Msg { text: "hi".into(), ..msg("a", 5) }));
        // a late notice doesn't replace it
        assert!(!c.upsert(Msg { waiting: true, ..msg("a", 5) }));
        assert_eq!((c.messages.len(), c.messages[0].text.as_str()), (1, "hi"));
    }

    #[test]
    fn pins_follow_whatever_came_last() {
        let mut c = Chat::default();
        for i in ["a", "b", "c", "d"] {
            c.upsert(msg(i, 1));
        }
        let pin = |id: &str, ts: i64, until: i64| PinnedMsg { id: id.into(), ts, until };
        c.pin(pin("a", 10, 0));
        c.pin(pin("a", 5, 100)); // pinned before it was unpinned
        assert!(c.pinned_now(50).is_empty());
        for (i, id) in ["a", "b", "c", "d", "gone"].iter().enumerate() {
            c.pin(pin(id, 20 + i as i64, 100));
        }
        assert_eq!(c.pinned_now(50), vec!["b", "c", "d"]);
        assert!(c.pinned_now(200).is_empty());
    }

    #[test]
    fn upsert_keeps_order_and_merges() {
        let mut c = Chat::default();
        assert!(c.upsert(msg("b", 20)));
        assert!(c.upsert(msg("a", 10)));
        assert!(c.upsert(msg("c", 30)));
        assert_eq!(c.messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        c.messages[1].status = Status::Read;
        c.messages[1].reactions.push(("x".into(), "👍".into()));
        let mut again = msg("b", 20);
        again.status = Status::Sent;
        assert!(!c.upsert(again));
        assert_eq!(c.messages[1].status, Status::Read);
        assert_eq!(c.messages[1].reactions.len(), 1);
    }

    #[test]
    fn hd_copy_replaces_the_first() {
        let video = |id: &str, ts, w| Msg { kind: Kind::Video, media: Some(Media { w, file_name: format!("{id}.mp4"), ..Default::default() }), ..msg(id, ts) };
        let mut c = Chat::default();
        let hd = video("hd", 12, 1280);
        assert!(!c.set_hd("sd", &hd));
        c.upsert(video("sd", 10, 624));
        c.upsert(hd.clone());
        assert!(c.set_hd("sd", &hd));
        assert_eq!(c.messages.len(), 1);
        // history bringing the first one again doesn't undo it
        c.upsert(video("sd", 10, 624));
        let md = c.messages[0].media.as_ref().unwrap();
        assert_eq!((md.w, md.file_name.as_str()), (1280, "sd.mp4"));
    }

    #[test]
    fn pins_sort_first_newest_on_top_unlimited() {
        let mut s = Store::default();
        for (i, id) in ["a", "b", "c", "d", "e", "f"].iter().enumerate() {
            s.chat(id).upsert(msg(id, 100 + i as i64));
        }
        s.chat("a").local_pin = 10;
        s.chat("b").pinned = 30; // pinned on the phone
        s.chat("c").local_pin = 20;
        s.chat("d").local_pin = 40;
        assert_eq!(s.sorted_ids(), ["d", "b", "c", "a", "f", "e"]);
        // moving "a" above "c" swaps their keys
        let (ka, kc) = (s.chats["a"].pin_ts(), s.chats["c"].pin_ts());
        s.chat("a").pin_order = kc;
        s.chat("c").pin_order = ka;
        assert_eq!(s.sorted_ids(), ["d", "b", "a", "c", "f", "e"]);
    }

    #[test]
    fn lid_merge() {
        let mut s = Store::default();
        s.chat("123@lid").upsert(msg("a", 1));
        s.chat("972500000000@s.whatsapp.net").upsert(msg("b", 2));
        s.learn_lid("123@lid", "972500000000@s.whatsapp.net");
        assert!(!s.chats.contains_key("123@lid"));
        assert_eq!(s.chats["972500000000@s.whatsapp.net"].messages.len(), 2);
        assert_eq!(s.canon("123@lid"), "972500000000@s.whatsapp.net");
    }
}
