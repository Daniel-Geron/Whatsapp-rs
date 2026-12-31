//! Local copy of chats, contacts and messages.
//!
//! WhatsApp keeps messages only on the phone; a linked device gets them once through history
//! sync and then live. The protocol library persists the session (keys, device identity) in
//! its own SQLite file, and this module keeps what the UI shows in `chats.json`.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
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
    /// The group the quoted message is in, for a private reply to a group message.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub chat: String,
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
    /// How many times it was forwarded on its way here (from 5 it's "Forwarded many times").
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub fwd_score: u32,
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
    /// A text status's background color (ARGB); 0 = none.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub bg: u32,
    /// Your messages: who got, read and played them, and when (for *Message info*).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seen: Vec<Seen>,
    /// A view-once photo, video or voice message. Nothing of it is kept here (no picture, no
    /// keys to fetch it), so it shows as "Photo" with a ① and can't be opened, as on WhatsApp
    /// Web. `status` Played means it was opened.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once: bool,
}

/// When one person got, read and played a message of yours (Unix seconds, 0 = not yet).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub who: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub got: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub read: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub played: i64,
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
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
        // (a view-once caption shows only with the photo, so not here)
        if self.once {
            return self.once_label(true).into();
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
        // the whole message, lines joined (long ones are cut where they're shown); quotes and
        // lists are seen by the lines they start
        let mut text = crate::format::plain(&self.text).split_whitespace().collect::<Vec<_>>().join(" ");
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

    /// What a view-once message says: "Photo" in its bubble (beside the ①) and "Opened" once
    /// it was opened; where there's no ① (`long`), "View once photo" and "View once photo ·
    /// Opened".
    pub fn once_label(&self, long: bool) -> &'static str {
        let opened = self.status >= Status::Played;
        match (self.kind, long, opened) {
            (_, false, true) => "Opened",
            (Kind::Video | Kind::Gif, false, _) => "Video",
            (Kind::Video | Kind::Gif, true, false) => "View once video",
            (Kind::Video | Kind::Gif, true, true) => "View once video · Opened",
            (Kind::Voice | Kind::Audio, false, _) => "Voice message",
            (Kind::Voice | Kind::Audio, true, false) => "View once voice message",
            (Kind::Voice | Kind::Audio, true, true) => "View once voice message · Opened",
            (Kind::Image, false, _) => "Photo",
            (Kind::Image, true, false) => "View once photo",
            (Kind::Image, true, true) => "View once photo · Opened",
            (_, _, false) => "View once message",
            (_, true, true) => "View once message · Opened",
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
    /// The chat was cleared or deleted up to this time (unix secs): older messages that
    /// history sync brings again are left out.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cleared: i64,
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

    /// "Clear chat": every message up to `upto` goes (starred ones too unless `keep_starred`);
    /// the chat stays in the list.
    pub fn clear(&mut self, upto: i64, keep_starred: bool) {
        self.cleared = self.cleared.max(upto);
        self.messages.retain(|m| m.ts > upto || (keep_starred && m.starred));
        self.pins.clear();
        self.reaction = None;
        self.unread = 0;
        self.marked_unread = false;
    }

    /// "Delete chat": the messages go and the chat leaves the list until a new one comes.
    pub fn delete(&mut self, upto: i64) {
        self.clear(upto, false);
        if self.messages.is_empty() {
            self.last_ts = 0;
            self.pinned = 0;
            self.local_pin = 0;
            self.pin_order = 0;
            self.archived = false;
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
            let seen = std::mem::take(&mut old.seen);
            *old = m;
            if old.via.is_empty() {
                old.via = via;
            }
            // who got and read it: what both copies know, each first time kept
            for s in seen {
                for (st, t) in [(Status::Delivered, s.got), (Status::Read, s.read), (Status::Played, s.played)] {
                    old.note_seen(&s.who, st, t);
                }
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
        if m.ts <= self.cleared {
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
    /// Favourite chats, in the phone's order (synced with it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub favorites: Vec<String>,
    /// Call history, newest last: calls made or missed here, and the phone's (synced).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<CallRec>,
    /// The Calls tab was last looked at then (missed calls after it are counted on its button).
    #[serde(default)]
    pub calls_seen: i64,
    #[serde(skip)]
    pub dirty: bool,
}

/// One call in the history (the Calls tab).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct CallRec {
    /// The call's id (empty when not known).
    #[serde(default)]
    pub id: String,
    /// Who the call was with: a person, or the group.
    pub peer: String,
    pub from_me: bool,
    #[serde(default)]
    pub video: bool,
    pub result: CallResult,
    /// Seconds talked, for calls that connected.
    #[serde(default)]
    pub secs: i64,
    pub ts: i64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CallResult {
    #[default]
    Connected,
    Missed,
    Declined,
    /// You called and nobody answered (or you hung up while it rang).
    NoAnswer,
    Failed,
    /// Answered on another device.
    Elsewhere,
}

impl CallRec {
    /// What the Calls tab says under the name.
    pub fn label(&self) -> String {
        let kind = if self.video { "video" } else { "voice" };
        match self.result {
            CallResult::Missed => format!("Missed {kind} call"),
            CallResult::Declined if !self.from_me => "Declined".to_string(),
            CallResult::Elsewhere => "Answered on another device".to_string(),
            CallResult::Connected if self.secs > 0 => format!("{} · {}", if self.from_me { "Outgoing" } else { "Incoming" }, crate::kinds::length(self.secs)),
            _ if self.from_me => "Outgoing".to_string(),
            _ => "Incoming".to_string(),
        }
    }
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

    /// Adds a call to the history; one with the same id replaces the older record
    /// (the phone's copy and ours of the same call). Keeps the newest 500.
    pub fn add_call(&mut self, rec: CallRec) {
        let peer = self.canon(&rec.peer);
        if peer.is_empty() || self.is_me(&peer) {
            return;
        }
        let rec = CallRec { peer, ..rec };
        if let Some(old) = self.calls.iter_mut().find(|c| !rec.id.is_empty() && c.id == rec.id) {
            // ours knows how long it lasted; the phone's may not
            let secs = if rec.secs == 0 { old.secs } else { rec.secs };
            *old = CallRec { secs, ..rec };
        } else {
            self.calls.push(rec);
        }
        self.calls.sort_by_key(|c| c.ts);
        let extra = self.calls.len().saturating_sub(500);
        self.calls.drain(..extra);
        self.dirty = true;
    }

    /// Missed calls since the Calls tab was last opened.
    pub fn missed_calls(&self) -> usize {
        self.calls.iter().filter(|c| c.result == CallResult::Missed && c.ts > self.calls_seen).count()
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
                chat.cleared = chat.cleared.max(old.cleared);
            }
            for f in &mut self.favorites {
                if f == lid {
                    *f = pn.to_string();
                }
            }
            let mut seen = HashSet::new();
            self.favorites.retain(|f| seen.insert(f.clone()));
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

fn is_zero(v: &i64) -> bool {
    *v == 0
}

/// From this many forwards a message says "Forwarded many times", as on the phone.
pub const FORWARDED_MANY: u32 = 5;

/// A group message is read by at most this many people kept in *Message info*.
const SEEN_MAX: usize = 256;

impl Msg {
    /// Notes a receipt from `who` (a user JID): it got (Delivered), read or played this
    /// message at `ts`. Reading counts as getting it too, and the first time of each stays.
    pub fn note_seen(&mut self, who: &str, status: Status, ts: i64) -> bool {
        if who.is_empty() || ts <= 0 || status < Status::Delivered {
            return false;
        }
        let i = match self.seen.iter().position(|s| s.who == who) {
            Some(i) => i,
            None if self.seen.len() < SEEN_MAX => {
                self.seen.push(Seen { who: who.to_string(), ..Default::default() });
                self.seen.len() - 1
            }
            None => return false,
        };
        let s = &mut self.seen[i];
        let before = s.clone();
        let set = |t: &mut i64| {
            if *t == 0 || ts < *t {
                *t = ts;
            }
        };
        set(&mut s.got);
        if status >= Status::Read {
            set(&mut s.read);
        }
        if status == Status::Played {
            set(&mut s.played);
        }
        *s != before
    }

    /// Shows "Forwarded many times" instead of "Forwarded".
    pub fn forwarded_many(&self) -> bool {
        self.forwarded && self.fwd_score >= FORWARDED_MANY
    }

    /// The forwarding count a copy gets when you forward this. 0 means no "Forwarded" label:
    /// like the phone, a message you wrote yourself isn't marked when you forward it.
    pub fn forward_score(&self) -> u32 {
        if self.from_me && !self.forwarded { 0 } else { self.fwd_score.max(self.forwarded as u32) + 1 }
    }
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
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

    #[test]
    fn cleared_chats_keep_old_messages_out() {
        let mut c = Chat::default();
        c.upsert(msg("a", 10));
        let mut b = msg("b", 20);
        b.starred = true;
        c.upsert(b);
        c.upsert(msg("c", 30));
        c.unread = 2;
        c.clear(30, true);
        assert_eq!(c.messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["b"]);
        assert_eq!(c.unread, 0);
        // history sync brings them again: still gone; newer ones come in
        assert!(!c.upsert(msg("a", 10)));
        assert!(!c.upsert(msg("c", 30)));
        assert!(c.upsert(msg("d", 31)));
        c.last_ts = 31;
        c.delete(31);
        assert!(c.messages.is_empty());
        assert_eq!(c.last_ts, 0);
        assert!(c.upsert(msg("e", 40)));
    }

    #[test]
    fn favorites_follow_a_learned_number() {
        let mut s = Store::default();
        s.favorites = vec!["1@lid".into(), "972@s.whatsapp.net".into(), "g@g.us".into()];
        s.learn_lid("1@lid", "972@s.whatsapp.net");
        assert_eq!(s.favorites, ["972@s.whatsapp.net", "g@g.us"]);
    }

    #[test]
    fn forwarding_marks_only_other_peoples_messages() {
        let m = |from_me, forwarded, fwd_score| Msg { from_me, forwarded, fwd_score, ..Default::default() };
        assert_eq!(m(true, false, 0).forward_score(), 0, "you wrote it: no label");
        assert_eq!(m(false, false, 0).forward_score(), 1);
        assert_eq!(m(true, true, 1).forward_score(), 2, "a forward of yours, forwarded again");
        assert_eq!(m(false, true, 0).forward_score(), 2, "forwarded, count unknown");
        assert!(!m(false, true, 4).forwarded_many());
        assert!(m(false, true, 5).forwarded_many());
        assert!(!m(false, false, 9).forwarded_many());
    }

    #[test]
    fn call_history_merges_the_phones_copy_and_counts_missed() {
        let mut s = Store::default();
        s.me = "5@s.whatsapp.net".into();
        s.learn_lid("1@lid", "972@s.whatsapp.net");
        let rec = |id: &str, peer: &str, result, secs, ts| CallRec { id: id.into(), peer: peer.into(), from_me: false, video: false, result, secs, ts };
        // ours knows it lasted 90 s; the phone's copy of the same call doesn't
        s.add_call(rec("c1", "1@lid", CallResult::Connected, 90, 100));
        s.add_call(rec("c1", "972@s.whatsapp.net", CallResult::Connected, 0, 100));
        assert_eq!(s.calls.len(), 1);
        assert_eq!(s.calls[0].peer, "972@s.whatsapp.net");
        assert_eq!(s.calls[0].secs, 90);
        assert_eq!(s.calls[0].label(), "Incoming · 1:30");
        // yourself and empty peers are skipped; the list stays in time order
        s.add_call(rec("c2", "5@s.whatsapp.net", CallResult::Missed, 0, 50));
        s.add_call(rec("c3", "", CallResult::Missed, 0, 50));
        s.add_call(rec("c4", "8@s.whatsapp.net", CallResult::Missed, 0, 40));
        s.add_call(rec("", "8@s.whatsapp.net", CallResult::Missed, 0, 200));
        assert_eq!(s.calls.iter().map(|c| c.ts).collect::<Vec<_>>(), [40, 100, 200]);
        assert_eq!(s.missed_calls(), 2);
        s.calls_seen = 150;
        assert_eq!(s.missed_calls(), 1);
        assert_eq!(s.calls[2].label(), "Missed voice call");
        let out = CallRec { from_me: true, result: CallResult::NoAnswer, video: true, ..rec("x", "8@s.whatsapp.net", CallResult::Connected, 0, 1) };
        assert_eq!(out.label(), "Outgoing");
    }
}
