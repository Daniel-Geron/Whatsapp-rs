//! The window: pairing screen, chat list and conversation.

use crate::bidi;
use crate::media;
use crate::net::{ChatAct, ChatInfo, Conn, Item, Meta, Net, STATUS, SendAs};
use crate::links;
use crate::store::{Kind, LinkPreview, Msg, Quote, Status, Store};
use crate::theme::{self, Pal, bold, font, icon};
use chrono::{Datelike, Local, TimeZone, Timelike};
use egui::{
    Align2, Color32, CornerRadius, Id, Key, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui,
    pos2, vec2,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

mod attach;
mod panels;
use panels::{Page, RAIL_W, Tab, mi, mi_col};

/// Videos up to this size download as they come into view, for a sharp picture in the chat.
const AUTO_VIDEO: u64 = 16 << 20;
/// Seconds after the window loses focus before you show as offline.
const ONLINE_GRACE: u64 = 30;
/// The keyboard shortcuts window (Ctrl+/ or ⋯ → Keyboard shortcuts): what, and the keys
/// (each inner list is one way to do it).
const KEYS: &[(&str, &[&[&str]])] = &[
    ("New chat", &[&["Ctrl", "N"]]),
    ("New group", &[&["Ctrl", "Shift", "N"]]),
    ("Next / previous chat", &[&["Ctrl", "Tab"], &["Ctrl", "Shift", "Tab"]]),
    ("Search in this chat", &[&["Ctrl", "F"]]),
    ("Search all chats", &[&["Ctrl", "Shift", "F"]]),
    ("Archive chat", &[&["Ctrl", "E"]]),
    ("Mute chat", &[&["Ctrl", "Shift", "M"]]),
    ("Mark as unread / read", &[&["Ctrl", "Shift", "U"]]),
    ("Pin chat", &[&["Ctrl", "Shift", "P"]]),
    ("Contact or group info", &[&["Ctrl", "I"]]),
    ("Close the chat", &[&["Esc"]]),
    ("New line", &[&["Shift", "Enter"]]),
    ("Edit your last message", &[&["↑"]]),
    ("Bold / italic / strikethrough", &[&["Ctrl", "B"], &["Ctrl", "I"], &["Ctrl", "Shift", "X"]]),
    ("Emoji by name", &[&[":name"]]),
    ("Paste a picture or files", &[&["Ctrl", "V"]]),
    ("Copy the photo or sticker that's open", &[&["Ctrl", "C"]]),
    ("Zoom in / out / normal", &[&["Ctrl", "+"], &["Ctrl", "−"], &["Ctrl", "0"]]),
    ("Fast scrolling", &[&["Middle click"]]),
    ("This list", &[&["Ctrl", "/"]]),
];

/// Draws keys as little keycaps ending at `right`, centered on `y`; returns where they start.
fn keycaps(p: &egui::Painter, pal: Pal, keys: &[&[&str]], right: f32, y: f32) -> f32 {
    let (face, edge) = if pal.dark { (theme::hex(0x2a3942), theme::hex(0x111b21)) } else { (theme::hex(0xf0f2f5), theme::hex(0xc8cfd4)) };
    let mut x = right;
    for (i, way) in keys.iter().enumerate().rev() {
        for k in way.iter().rev() {
            let g = p.layout_no_wrap(k.to_string(), font(12.0), pal.text);
            let w = g.size().x + 14.0;
            let cap = Rect::from_min_size(pos2(x - w, y - 12.0), vec2(w, 24.0));
            p.rect_filled(cap.translate(vec2(0.0, 2.0)), 6.0, edge);
            p.rect_filled(cap, 6.0, face);
            p.galley(pos2(cap.center().x - g.size().x / 2.0, y - g.size().y / 2.0), g, pal.text);
            x -= w + 4.0;
        }
        if i > 0 {
            let g = p.layout_no_wrap("or".into(), font(12.0), pal.dim);
            x -= 4.0;
            p.galley(pos2(x - g.size().x, y - g.size().y / 2.0), g.clone(), pal.dim);
            x -= g.size().x + 8.0;
        }
    }
    x
}

/// How far Ctrl + / Ctrl − zoom out and in.
const ZOOM_MIN: f32 = 0.6;
const ZOOM_MAX: f32 = 2.0;
const QUICK_REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

enum Phase {
    /// Waiting for the first event from the library.
    Starting,
    /// Not linked yet: show the QR code.
    Pairing { qr: Option<(String, TextureHandle)> },
    /// The codes ran out; click to get new ones.
    Expired,
    Ready,
}

#[derive(PartialEq, Clone, Copy)]
enum Filter {
    All,
    Unread,
    Favorites,
    Groups,
}

/// Linking by phone number instead of the QR code.
#[derive(Default)]
struct LinkPhone {
    number: String,
    /// Waiting for the code.
    asking: bool,
    /// The code to type on the phone.
    code: Option<String>,
    error: Option<String>,
    /// Ask for a code as soon as the new session is up (only one code per session).
    pending: bool,
}

/// How long "Mute notifications" mutes for (seconds; -1 = always), as in WhatsApp.
const MUTE_FOR: [(&str, i64); 3] = [("8 hours", 8 * 3600), ("1 week", 7 * 86400), ("Always", -1)];

enum Avatar {
    Loading,
    None,
    Tex(TextureHandle),
}

struct Attach {
    chat: String,
    files: Vec<PathBuf>,
    tex: Option<TextureHandle>,
    focus: bool,
    /// Send the photo or video as view once (the ① button).
    once: bool,
    /// Picked with Attach → Document: everything goes as a file.
    doc: bool,
}

/// The full-window viewer: a photo, a sticker, a video or GIF, or a document.
struct Viewer {
    chat: String,
    id: String,
    kind: Kind,
    /// The document's file name (decides PDF / text / other).
    name: String,
    tex: Option<TextureHandle>,
    /// An animated sticker's frames and when it started.
    anim: Option<(Vec<(TextureHandle, u32)>, Instant)>,
    video: Option<crate::video::Video>,
    doc: Option<crate::docview::Doc>,
    /// The file, once it's on this PC (sent from here, or fetched into the media cache).
    path: Option<PathBuf>,
    error: Option<String>,
    /// Zoom over the fitted size (1 = fits the window) and how far it's dragged from the middle.
    zoom: f32,
    pan: egui::Vec2,
    /// This pass's mouse wheel (scroll, ctrl/pinch zoom factor), kept from the chat behind.
    wheel: (f32, f32),
}

impl Viewer {
    fn new(chat: String, id: String, kind: Kind, name: String) -> Viewer {
        Viewer { chat, id, kind, name, tex: None, anim: None, video: None, doc: None, path: None, error: None, zoom: 1.0, pan: egui::Vec2::ZERO, wheel: (0.0, 1.0) }
    }
}

/// A picture to put on the clipboard.
enum Picture {
    File(PathBuf),
    /// `--demo`'s made-up stickers, which have no file.
    Pixels(egui::ColorImage),
}

#[derive(Clone)]
enum Action {
    Open(String),
    /// Send again a message of yours that failed (chat, id).
    Retry(String, String),
    Reply(String, String),
    React(String, String, String),
    /// Who got and read a message of yours, and when (chat, id).
    MsgInfo(String, String),
    Copy(String),
    Edit(String, String),
    Delete(String, String),
    /// Delete a message on this computer and the phone only.
    DeleteForMe(String, String),
    /// "Delete message?": (chat, ids, can delete for everyone).
    AskDelete(String, Vec<String>, bool),
    Download(String, String, bool),
    /// Save a copy in Downloads without opening it.
    Save(String, String),
    /// Put a photo or sticker on the clipboard: (chat, id).
    CopyImage(String, String),
    /// Put someone's profile picture on the clipboard.
    CopyPhoto(String),
    OpenFile(PathBuf),
    View(String, String),
    JumpTo(String),
    MarkUnread(String),
    MarkRead(String),
    /// A button on a card: (chat, message, its label, what it does).
    Card(String, String, String, crate::store::CardAct),
    /// Pin a message for everyone in the chat, or unpin it.
    PinMsg(String, String, bool),
    Pin(String, bool),
    Hide(String, bool),
    SendSticker(String, String),
    /// (hash, encoded sticker message, favorite)
    FavSticker(String, Vec<u8>, bool),
    /// Play / pause a voice or audio message.
    Play(String, String),
    /// Play a voice or audio message from a point (0-1).
    Seek(String, String, f32),
    /// Next playback speed (1x → 1.5x → 2x).
    Speed,
    /// Pick / unpick a poll option: (chat, poll id, option).
    Vote(String, String, usize),
    Archive(String, bool),
    /// Mute forever / unmute.
    /// Mute until this time (-1 = always, 0 = unmute).
    Mute(String, i64),
    /// A chat's own notification sound (see `Settings::chat_sounds`); None = the default.
    ChatSound(String, Option<String>),
    /// Pick a sound file for this chat.
    PickChatSound(String),
    /// Star / unstar a message.
    Star(String, String),
    /// Star (true) or unstar several messages of a chat.
    StarMany(String, Vec<String>, bool),
    Forward(String, String),
    /// Forward several messages: (chat, id) in the order they're sent.
    ForwardMany(Vec<(String, String)>),
    /// Start picking messages of a chat, with this one picked.
    Select(String, String),
    /// Move a pinned chat up (true) or down in the list.
    MovePin(String, bool),
    /// Show / hide the info panel for a chat.
    Info(String),
    /// Add a chat to the favourites (true) or take it out.
    Favorite(String, bool),
    /// Call a person (true: a video call).
    Call(String, bool),
    /// Show a profile picture big.
    ViewPhoto(String),
    /// Pick a new photo for yourself ("") or a group; or remove it.
    ChangePhoto(String),
    RemovePhoto(String),
    /// Reply to a group message in a private chat with its sender: (group, message).
    ReplyPrivately(String, String),
    /// "Clear this chat?"
    AskClear(String),
    /// Something done to a chat that may ask "are you sure?" first.
    Act(String, ChatAct),
    Ask(String, String, String, ChatAct),
}

#[derive(Clone)]
struct StickerRef {
    hash: String,
    proto: Vec<u8>,
    fav: bool,
}

pub struct App {
    conn: Option<Conn>,
    tx: Sender<Net>,
    rx: Receiver<Net>,
    wake: Arc<dyn Fn() + Send + Sync>,
    demo: bool,
    store: Store,
    phase: Phase,
    connected: bool,
    /// History sync progress and when the last chunk came.
    syncing: Option<(u32, Instant)>,
    /// When the connection dropped (the banner waits a few seconds, so quick reconnects
    /// don't make the list jump).
    offline_since: Option<Instant>,
    open: Option<String>,
    search: String,
    /// Window title (with the unread count) last set.
    title: String,
    /// (query, when, matching contacts, matching messages) for the search results.
    search_cache: Option<(String, Instant, Vec<(String, String)>, Vec<(String, String)>)>,
    filter: Filter,
    archived_view: bool,
    hidden_view: bool,
    /// The open chat was scrolled to the bottom last frame.
    at_bottom: bool,
    /// Scrolling the chat with the middle mouse button.
    pan: Option<Pan>,
    /// Messages picked to forward, star, copy, save or delete together.
    select: Option<Selection>,
    /// How far the checkboxes have slid in (0-1).
    select_k: f32,
    /// The reaction bar opened from a message's hover button or the menu's "+".
    react_bar: Option<ReactBar>,
    /// Who reacted to a message, opened by clicking its reactions.
    react_list: Option<ReactList>,
    /// The emoji panels' search text.
    emoji_q: String,
    /// The highlighted ":name" suggestion, and the draft it was closed at with Esc (they
    /// stay closed until the text changes).
    emoji_sel: usize,
    emoji_shut: Option<String>,
    /// Online / last seen (unix seconds) of people whose chats were opened.
    presence: HashMap<String, (bool, Option<i64>)>,
    /// The keyboard shortcuts window.
    keys_open: bool,
    /// The zoom last frame (0 before the first), to notice Ctrl + / Ctrl −.
    zoom_seen: f32,
    /// (chat, content height) of the conversation last frame.
    last_content: (String, f32),
    /// The message at the top of the conversation view and its height in the content
    /// (chat, message id, y). When things above it change height (older messages, photos
    /// loading, history sync), the view is moved by the same amount so it doesn't slide.
    anchor: Option<(String, String, f32)>,
    /// A scroll offset to apply on the next pass (set together with a discarded pass).
    scroll_to: Option<f32>,
    /// Height of the conversation view last frame (to scroll exactly to the bottom).
    last_view_h: f32,
    /// A message to bring into view (reply quote or search result clicked).
    jump: Option<String>,
    /// Where the unread messages began when the chat was opened: (chat, first unread id, count).
    unread_mark: Option<(String, String, u32)>,
    /// When the window lost focus (you show as offline a little after).
    unfocused_since: Option<Instant>,
    /// Whether WhatsApp was last told you're online.
    online: bool,
    drafts: HashMap<String, String>,
    reply_to: Option<(String, String)>,
    /// The group the message being replied to is in, for a private reply (`reply_to` then
    /// names the private chat).
    reply_from: Option<String>,
    /// The login screen shows the phone number way instead of the QR code.
    link_phone: Option<LinkPhone>,
    /// Status updates showing full screen.
    story: Option<Story>,
    /// The call that's on (or ringing).
    call: Option<Call>,
    /// A profile picture shown big, since when; and it at that size.
    photo: Option<(String, Instant)>,
    photo_tex: Option<(String, TextureHandle)>,
    /// A photo picked to become yours ("") or a group's, made ready off the UI thread.
    photo_pick: Arc<std::sync::Mutex<Option<(String, Result<Vec<u8>, String>)>>>,
    editing: Option<(String, String)>,
    avatars: HashMap<String, Avatar>,
    /// The picture shown large (contact or group info), in full quality.
    big_avatar: Option<(String, TextureHandle)>,
    avatar_fetches: usize,
    thumbs: HashMap<String, Option<TextureHandle>>,
    /// Animated stickers: frames by sticker hash, kept only while one is playing.
    anim_frames: HashMap<String, Rc<Vec<(TextureHandle, u32)>>>,
    /// Decoded off the UI thread; None when the file isn't animated after all.
    anim_decoded: Arc<std::sync::Mutex<HashMap<String, Option<Vec<(egui::ColorImage, u32)>>>>>,
    anim_decoding: HashSet<String>,
    /// Sticker hashes known to be still pictures.
    anim_still: HashSet<String>,
    /// Stickers on screen that are playing: place -> (hash, started, last pass drawn).
    anim_playing: HashMap<String, (String, Instant, u64)>,
    /// Places that played their turn (they play again when hovered).
    anim_played: HashSet<String>,
    /// Messages that arrived while their chat was open, for the slide-in: (chat, its newest
    /// message id when last drawn, id → when it arrived).
    born: (String, String, HashMap<String, f64>),
    viewer: Option<Viewer>,
    notices: Vec<(String, Instant)>,
    last_save: Instant,
    focused: bool,
    stick_bottom: bool,
    /// How many of the newest messages the open chat shows.
    shown: usize,
    typing_sent: Option<(String, Instant)>,
    emoji_open: bool,
    /// Rows the message box needed last frame (it grows with them, up to 6).
    composer_rows: usize,
    /// The picker shows stickers instead of emoji.
    sticker_tab: bool,
    /// Sections of the sticker picker, built when it opens.
    sticker_list: Option<Vec<(&'static str, Vec<StickerRef>)>>,
    sticker_fetching: HashSet<String>,
    /// Downloads asked for with "Save": saved, not opened.
    save_only: HashSet<String>,
    /// Photos ("chat/id") being fetched to go on the clipboard.
    copy_pending: HashSet<String>,
    /// Sharp photo previews on screen, with the pass they were last drawn in.
    previews: HashMap<String, (Option<TextureHandle>, u64)>,
    /// Photo previews being made (a failed one stays, so it isn't retried every frame).
    preview_fetching: HashSet<String>,
    /// Previews read from disk this pass; a few per pass keeps scrolling smooth.
    preview_loads: (u64, u32),
    /// "@Name"s picked in a group's draft: chat -> ("@Name", JID).
    draft_mentions: HashMap<String, Vec<(String, String)>>,
    /// The highlighted row of the @mention list, and groups whose members were asked for.
    mention_sel: usize,
    mention_asked: HashSet<String>,
    /// Link previews for the draft: fetched pages (None: the page has nothing to show).
    link_fetched: Arc<std::sync::Mutex<HashMap<String, Option<LinkPreview>>>>,
    /// The link being typed and since when (fetched once it stays the same for a moment).
    link_typing: Option<(String, Instant)>,
    link_requested: HashSet<String>,
    /// Previews closed with ✕: the message goes without one.
    link_dismissed: HashSet<String>,
    /// Reactions, edits and deletions whose message hasn't arrived yet, by (chat, message id).
    waiting: HashMap<(String, String), Vec<Item>>,
    /// Stickers the phone uploaded again this run (hash -> fresh encoded message).
    sticker_fresh: HashMap<String, Vec<u8>>,
    /// Sticker hash → the messages it appears in (time, chat, index), rebuilt every 30 s.
    sticker_index: Option<(Instant, HashMap<String, Vec<(i64, String, usize)>>)>,
    pal: Pal,
    groups_fetched: bool,
    pending_sends: HashSet<String>,
    /// View-once photos and videos sent since the app started: message id -> the file, for
    /// *Try again* (the message itself keeps nothing of it).
    once_files: HashMap<String, PathBuf>,
    /// Receipts that came before their message: message id -> ticks.
    early_receipts: HashMap<String, (Status, Vec<(String, Status, i64)>)>,
    highlight: Option<(String, Instant)>,
    focus_composer: bool,
    /// Selected text in a message: (chat, message id, anchor, cursor), in characters.
    msg_sel: Option<(String, String, usize, usize)>,
    /// What the click that started `msg_sel` selected; dragging always keeps it selected.
    msg_sel_from: (std::ops::Range<usize>, bidi::Unit),
    /// Files from the Open dialog, the clipboard or a drop, prepared on a worker thread.
    picked: Arc<std::sync::Mutex<Vec<media::Staged>>>,
    /// Attach → Camera, while it's open.
    snap: Option<attach::Snap>,
    /// Answers from the location workers (where you are, a search, a map).
    place_msgs: Arc<std::sync::Mutex<Vec<attach::PlaceMsg>>>,
    /// A sticker made from a picture (Attach → New sticker), to show before it's sent.
    sticker_made: Arc<std::sync::Mutex<Option<attach::Made>>>,
    /// A sound file chosen in the (off-thread) Open dialog, waiting to be applied.
    /// A picked sound file, and the chat it's for (None = the default sound).
    sound_pick: Arc<std::sync::Mutex<Option<(Option<String>, PathBuf)>>>,
    /// Files waiting in the send preview.
    attach: Option<Attach>,
    settings: Settings,
    /// `--demo --live`: fake incoming traffic, to watch the UI under load.
    demo_live: Option<(Instant, u32)>,
    /// The voice / audio message playing, if any.
    player: Option<crate::audio::Player>,
    /// (chat, id, where to start 0-1) of a message to play once its audio is ready.
    want_play: Option<(String, String, f32)>,
    /// Voice messages being downloaded for playing.
    audio_loading: HashSet<String>,
    /// Playback speed of voice messages: 1, 1.5 or 2.
    speed: f32,
    /// A voice message being recorded, and for which chat.
    recorder: Option<(String, crate::audio::Recorder)>,
    /// The dialog on top (new poll, new group, forward, add members).
    dialog: Option<Dialog>,
    /// What the left column shows.
    side: Side,
    /// The new chat panel's search.
    contact_q: String,
    /// Searching inside the open chat.
    find: Option<Find>,
    /// A menu was open when this frame began: Escape only closes that.
    menu_open: bool,
    /// The newest message seen at the bottom of the open chat: (chat, message id).
    seen: (String, String),
    /// Where the open chat was scrolled to last frame, and when that last moved.
    scrolled: (String, f32, Option<Instant>),
    /// The emoji picker's recent row, as it was when the picker opened.
    recent_emoji: Vec<String>,
    /// The contact / group info panel is open next to the chat.
    info_open: bool,
    /// The side panel last open (drawn while it slides away).
    side_shown: Side,
    /// Info panel data per chat, as last fetched.
    infos: HashMap<String, ChatInfo>,
    /// What the rail picked: Chats, Calls, Status, Settings or Profile.
    tab: Tab,
    /// The new chat panel is "New call": each contact has call buttons.
    new_call: bool,
    /// Starred messages of this chat only (from its info panel); None = all.
    starred_chat: Option<String>,
    /// Your name (false) or about (true) being edited, and the text so far.
    profile_edit: Option<(bool, String)>,
    /// Your privacy settings, (category, value), once fetched.
    privacy: Option<Vec<(String, String)>>,
    /// Your blocked contacts, once fetched.
    blocked: Option<Vec<String>>,
    /// A group's name (false) or description (true) being edited: (chat, which, text).
    info_edit: Option<(String, bool, String)>,
    /// The info panel shows the media, links and docs of the chat (and which tab of them).
    info_media: Option<u8>,
    /// The info panel shows *Message info* for this message of the open chat.
    msg_info: Option<String>,
    /// A text status being written: the text and which background colour.
    status_text: Option<(String, usize)>,
    /// Files being picked are for this chat (a status), not the open one.
    stage_for: Arc<std::sync::Mutex<Option<String>>>,
}

#[derive(PartialEq, Clone, Copy)]
enum Side {
    /// Nothing over what the rail picked.
    Chats,
    NewChat,
    Starred,
    /// A page of Settings.
    Page(Page),
}

/// Where a call is, as its screen shows it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallState {
    /// Ringing here.
    Incoming,
    Calling,
    Ringing,
    Connecting,
    Active,
    Ended,
}

/// A call, from the first ring to the last beep.
struct Call {
    id: String,
    /// Who: their chat. A group call also names its group.
    chat: String,
    group: Option<String>,
    incoming: bool,
    /// With video (offered as a video call, or answered as one).
    video: bool,
    state: CallState,
    /// When it started (or was answered), and when talking began.
    since: Instant,
    talking: Option<Instant>,
    muted: bool,
    /// Shrunk to a pill at the top, so the chats can be used meanwhile.
    small: bool,
    audio: Option<crate::call::CallAudio>,
    camera: Option<crate::camera::Camera>,
    /// Stands in for a camera there isn't: they get no picture from you, you still see theirs.
    no_camera: Option<whatsapp_rust::async_channel::Sender<Vec<u8>>>,
    peer: Option<crate::camera::PeerVideo>,
    /// Their camera is on; they ask to make it a video call.
    peer_on: bool,
    peer_asks: bool,
    /// Their picture and yours on screen, with the frame number each shows.
    peer_tex: Option<(u64, TextureHandle)>,
    own_tex: Option<(u64, TextureHandle)>,
    /// How it ended and when (the screen stays a moment).
    ended: Option<(Instant, String)>,
    /// A pretend call (the demo).
    demo: bool,
}

impl Call {
    fn new(id: String, chat: String, group: Option<String>, incoming: bool, video: bool, state: CallState, demo: bool) -> Call {
        Call {
            id,
            chat,
            group,
            incoming,
            video,
            state,
            since: Instant::now(),
            talking: None,
            muted: false,
            small: false,
            audio: None,
            camera: None,
            no_camera: None,
            peer: None,
            peer_on: false,
            peer_asks: false,
            peer_tex: None,
            own_tex: None,
            ended: None,
            demo,
        }
    }
}

/// What was clicked on a call's screen.
enum CallAct {
    None,
    Answer(bool),
    Decline,
    HangUp,
    Mute,
    Camera,
    Small(bool),
    NotNow,
}

/// Status updates being watched, one after another as in WhatsApp.
struct Story {
    /// Whose updates play, in order ("" = yours), and whose are showing.
    people: Vec<String>,
    who: usize,
    /// Their updates (message ids, oldest first) and the one showing.
    ids: Vec<String>,
    at: usize,
    /// Seconds the one showing has been on screen, and when that was last added to (by the
    /// clock: a frame can run more than one pass).
    t: f32,
    tick: Option<Instant>,
    paused: bool,
    /// The update the viewer was opened for, and the one marked seen.
    opened: Option<String>,
    marked: Option<String>,
    reply: String,
    /// Esc was pressed (taken first thing in the frame, before the panels behind see it).
    esc: bool,
    /// Your own update's "Viewed by" list is open (the update waits meanwhile).
    viewers: bool,
}

/// One person's status updates of the last 24 hours.
struct StatusPerson {
    /// "" for yours.
    who: String,
    /// Oldest first, and which were seen.
    ids: Vec<String>,
    seen: Vec<bool>,
    last: i64,
}

enum Dialog {
    Poll { chat: String, question: String, options: Vec<String>, multi: bool },
    /// Pick people or chats: for a new group, forwarding, or adding members.
    Pick(Picker),
    /// "Are you sure?" for blocking, leaving or removing someone.
    Confirm { text: String, button: String, chat: String, act: ChatAct },
    /// Delete a message: for everyone (when still allowed) or for me.
    Delete { chat: String, ids: Vec<String>, everyone: bool },
    /// "Clear this chat?", with "Keep starred messages".
    Clear { chat: String, keep_starred: bool },
    /// "Log out?"
    Logout,
    /// Attach → Location, Event and New sticker (see `attach.rs`).
    Location(Box<attach::LocDlg>),
    Event(Box<attach::EventDlg>),
    Sticker(Box<attach::StickerDlg>),
}

/// The search bar inside a chat.
#[derive(Default)]
struct Find {
    q: String,
    /// Messages that match, newest first, and which one is shown.
    hits: Vec<String>,
    at: usize,
    /// What `hits` was worked out for: the search and how many messages there were.
    done: (String, usize),
    /// Put the cursor in the box.
    focus: bool,
}

/// Where `q` (lowercase) occurs in `text`, as character ranges; a line break matches a space.
fn find_text(text: &str, q: &str) -> Vec<std::ops::Range<usize>> {
    let low = |c: char| if c == '\n' { ' ' } else { c.to_lowercase().next().unwrap_or(c) };
    let hay: Vec<char> = text.chars().map(low).collect();
    let needle: Vec<char> = q.chars().map(low).collect();
    let mut v = vec![];
    let mut i = 0;
    while !needle.is_empty() && i + needle.len() <= hay.len() {
        if hay[i..].starts_with(&needle) {
            v.push(i..i + needle.len());
            i += needle.len();
        } else {
            i += 1;
        }
    }
    v
}

/// The state of the dialog that picks people or chats.
struct Picker {
    kind: Pick,
    /// (JID, name); the first `recent` are chats, the rest contacts without one.
    items: Vec<(String, String)>,
    recent: usize,
    picked: Vec<String>,
    q: String,
    /// The new group's name.
    subject: String,
    /// A message to send along with what's forwarded.
    note: String,
    /// The row the arrow keys are on, and whether they moved there since the last pick.
    cur: usize,
    moved: bool,
    /// The search changed: show the list from the top.
    to_top: bool,
}

impl Picker {
    fn new(kind: Pick, items: Vec<(String, String)>, recent: usize) -> Picker {
        Picker { kind, items, recent, picked: vec![], q: String::new(), subject: String::new(), note: String::new(), cur: 0, moved: false, to_top: false }
    }

    fn toggle(&mut self, jid: &str) {
        match self.picked.iter().position(|x| x == jid) {
            Some(i) => {
                self.picked.remove(i);
            }
            None => self.picked.push(jid.to_string()),
        }
    }

    /// Enough is filled in to go ahead.
    fn ready(&self) -> bool {
        !self.picked.is_empty() && (!matches!(self.kind, Pick::NewGroup) || !self.subject.trim().is_empty())
    }
}

/// Which of `items` match a search (by name or number), as indices. Names with a word that
/// starts with the search come first; otherwise the order stays.
fn pick_matches(items: &[(String, String)], q: &str) -> Vec<usize> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return (0..items.len()).collect();
    }
    let digits: String = q.chars().filter(|c| c.is_ascii_digit()).collect();
    let mut v: Vec<(bool, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, (jid, name))| {
            let n = name.to_lowercase();
            let hit = n.contains(&q) || (digits.len() >= 3 && jid.contains(&digits));
            let starts = n.starts_with(&q) || n.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&q));
            hit.then_some((!starts, i))
        })
        .collect();
    v.sort();
    v.into_iter().map(|(_, i)| i).collect()
}

#[derive(Clone)]
enum Pick {
    NewGroup,
    /// Forward these (chat, message id).
    Forward(Vec<(String, String)>),
    AddMembers(String),
    /// Send these people's contact cards to the chat.
    Contacts(String),
    /// Block these people (Settings → Privacy → Blocked contacts).
    Block,
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Settings {
    /// "system", "light" or "dark"
    #[serde(default)]
    theme: String,
    /// Windows notifications for new messages while the window is in the background.
    #[serde(default = "yes")]
    notifications: bool,
    /// The notification sound: empty = the Windows sound, "preset:<id>" = a built-in one
    /// (see `sounds.rs`), otherwise the file name of your own sound in the data folder.
    #[serde(default)]
    sound: String,
    /// Your own sound's file name (in `sounds\`), kept while a built-in one is picked.
    #[serde(default)]
    custom: String,
    /// Keep running in the tray after the window is closed, and start with Windows, so
    /// notifications still come.
    #[serde(default)]
    background: bool,
    /// All notifications are muted until then (picked in the tray menu): unix seconds,
    /// -1 = until unmuted, 0 = not muted.
    #[serde(default)]
    quiet_until: i64,
    /// Per-chat notification sounds (chat id → sound): "windows", "none", "preset:<id>" or
    /// a file name in `sounds\`. Chats not listed use `sound`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    chat_sounds: std::collections::BTreeMap<String, String>,
    /// Volume of voice messages, audio and videos (0–1); notification sounds aren't affected.
    #[serde(default = "full")]
    media_volume: f32,
    /// Emoji picked lately, newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recent_emoji: Vec<String>,
    /// The picker's Emoji tab was dragged before Stickers. The picker opens on the first tab.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    emoji_first: bool,
    /// Ctrl + / Ctrl − zoom (1 = normal).
    #[serde(default = "full")]
    zoom: f32,
    /// New message notifications show the text (off: just "New message").
    #[serde(default = "yes")]
    previews: bool,
    /// A notification when someone reacts to your message.
    #[serde(default = "yes")]
    reaction_alerts: bool,
    /// Enter sends (Shift+Enter: new line); off: Enter is a new line, Ctrl+Enter sends.
    #[serde(default = "yes")]
    enter_sends: bool,
    /// A green dot on the photos in the chat list of people who are online. ("online" at the top
    /// of an open chat shows either way.)
    #[serde(default = "yes")]
    online_dots: bool,
}

/// Scrolling with the middle mouse button, as in a browser: click the wheel and move the
/// mouse (any click ends it), or hold it and drag. Further from the start is faster.
struct Pan {
    chat: String,
    from: egui::Pos2,
    since: f64,
    last: f64,
    /// How far to scroll this frame (down is positive).
    by: f32,
    /// Over, but the click that ended it is still held: it mustn't reach the chat.
    ending: bool,
}

/// Where a message (or reaction, edit…) comes from.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Origin {
    /// Just now, while connected.
    Live,
    /// While this computer was offline, delivered when it connected again.
    Missed,
    /// History, or a copy of something already handled.
    Old,
}

/// The reactions offered for one message, over its hover button (or where the menu was).
/// `full` shows every emoji instead of the six quick ones.
struct ReactBar {
    chat: String,
    id: String,
    at: Rect,
    full: bool,
}

/// Who reacted to a message and with what, opened by clicking the reactions under it, as in
/// WhatsApp. `tab` shows one emoji's people (None = all). Your own row takes yours back.
struct ReactList {
    chat: String,
    id: String,
    at: Rect,
    tab: Option<String>,
}

/// Messages picked with *Select* in their menu. A click picks or drops one, Shift+click
/// everything from the last one clicked; Esc or the bar's close button ends it.
struct Selection {
    chat: String,
    ids: Vec<String>,
    anchor: Option<String>,
}

/// A click on a message while picking: picks or drops it, or with an `anchor` (Shift+click)
/// picks everything between the two (not the system lines).
fn toggle_pick(ids: &mut Vec<String>, anchor: Option<&str>, list: &[Msg], mid: &str) {
    let pos = |id: &str| list.iter().position(|m| m.id == id);
    if let Some((a, b)) = anchor.and_then(|a| Some((pos(a)?, pos(mid)?))) {
        for m in &list[a.min(b)..=a.max(b)] {
            if m.kind != Kind::System && !ids.contains(&m.id) {
                ids.push(m.id.clone());
            }
        }
    } else if let Some(i) = ids.iter().position(|i| i == mid) {
        ids.remove(i);
    } else {
        ids.push(mid.to_string());
    }
}

/// What a file goes as when sent view once: a photo or an MP4 video. Anything else goes as a
/// file, which can't be view once.
fn once_kind(path: &std::path::Path) -> Option<Kind> {
    let name = path.file_name()?.to_string_lossy().to_string();
    let mime = crate::net::mime_for(&name);
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if mime.starts_with("image/") && mime != "image/gif" {
        Some(Kind::Image)
    } else if matches!(ext.as_str(), "mp4" | "m4v" | "mov") {
        Some(Kind::Video)
    } else {
        None
    }
}

/// WhatsApp's view-once mark: a "1" in a ring that's open at the top right.
fn once_mark(p: &egui::Painter, c: egui::Pos2, r: f32, col: Color32) {
    let n = 24;
    let pts: Vec<egui::Pos2> = (0..=n)
        .map(|i| {
            // from 12 o'clock round to about 2 o'clock, leaving that bit open
            let a = -std::f32::consts::FRAC_PI_2 - (i as f32 / n as f32) * std::f32::consts::TAU * 0.86;
            c + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new((r * 0.16).max(1.2), col)));
    p.text(c + vec2(0.0, r * 0.04), Align2::CENTER_CENTER, "1", bold(r * 1.15), col);
}

/// A message of yours that can still be deleted for everyone.
fn can_revoke(m: &Msg) -> bool {
    m.from_me && !m.revoked && now() - m.ts < 2 * 86400 && m.kind != Kind::System
}

/// Points per second at a distance from where the wheel was clicked.
fn pan_speed(d: f32) -> f32 {
    let far = (d.abs() - 10.0).max(0.0);
    d.signum() * (4.0 * far + 0.045 * far * far)
}

fn full() -> f32 {
    1.0
}

fn yes() -> bool {
    true
}

impl Settings {
    fn path() -> PathBuf {
        crate::store::data_dir().join("settings.json")
    }
    fn load() -> Settings {
        let mut s: Settings = std::fs::read(Self::path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(Settings { notifications: true, media_volume: 1.0, zoom: 1.0, previews: true, reaction_alerts: true, enter_sends: true, online_dots: true, ..Default::default() });
        if s.custom.is_empty() && !s.sound.is_empty() && !s.sound.starts_with("preset:") {
            s.custom = s.sound.clone();
        }
        s
    }
    fn save(&self) {
        if let Ok(b) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(Self::path(), b);
        }
    }
    /// Turns running in the background (tray icon, start with Windows) on or off to match.
    /// `autostart: false` (demo mode) leaves Windows' startup list alone.
    fn apply_background(&self, ctx: &egui::Context, autostart: bool) {
        crate::backend::KEEP_RUNNING.store(self.background, std::sync::atomic::Ordering::SeqCst);
        let c = ctx.clone();
        crate::sys::tray(self.background, Arc::new(move || c.request_repaint()));
        if autostart {
            crate::sys::set_autostart(self.background);
        }
    }
    fn apply(&self, ctx: &egui::Context) {
        crate::audio::set_media_volume(self.media_volume);
        ctx.set_theme(match self.theme.as_str() {
            "light" => egui::ThemePreference::Light,
            "dark" => egui::ThemePreference::Dark,
            _ => egui::ThemePreference::System,
        });
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn initials(name: &str) -> String {
    let n = name.trim_start_matches("~ ").trim_start_matches('+');
    if n.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return String::new();
    }
    let mut it = n.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_alphanumeric()));
    let mut s: String = it.next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    if let Some(c) = it.next() {
        s.extend(c.to_uppercase());
    }
    s
}

/// The text around the first match of `q`, on one line.
fn snippet(text: &str, q: &str) -> String {
    let flat = text.replace('\n', " ");
    let chars: Vec<char> = flat.chars().collect();
    let lower: Vec<char> = flat.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect();
    let qc: Vec<char> = q.chars().collect();
    if qc.is_empty() {
        return flat;
    }
    let at = (0..lower.len().saturating_sub(qc.len() - 1)).find(|&i| lower[i..].starts_with(&qc)).unwrap_or(0);
    if at < 25 {
        flat
    } else {
        format!("…{}", chars[at - 20..].iter().collect::<String>())
    }
}

/// A typed phone number as a chat id: "+972 50-123-4567", or "050…" with your own country code.
fn number_jid(q: &str, me: &str) -> Option<String> {
    let t = q.trim();
    if t.is_empty() || !t.chars().all(|c| c.is_ascii_digit() || " +-()".contains(c)) {
        return None;
    }
    let mut d: String = t.chars().filter(|c| c.is_ascii_digit()).collect();
    if d.len() < 8 || d.len() > 15 {
        return None;
    }
    if !t.starts_with('+') && d.starts_with('0') {
        if me.starts_with("972") {
            d = format!("972{}", &d[1..]);
        } else {
            return None;
        }
    }
    Some(format!("{d}@s.whatsapp.net"))
}

fn fmt_time(ts: i64) -> String {
    Local.timestamp_opt(ts, 0).single().map(|t| t.format("%H:%M").to_string()).unwrap_or_default()
}

fn fmt_list_time(ts: i64) -> String {
    let Some(t) = Local.timestamp_opt(ts, 0).single() else { return String::new() };
    let today = Local::now().date_naive();
    let d = t.date_naive();
    if d == today {
        t.format("%H:%M").to_string()
    } else if d == today.pred_opt().unwrap_or(today) {
        "Yesterday".into()
    } else if (today - d).num_days() < 7 {
        t.format("%A").to_string()
    } else {
        t.format("%d/%m/%Y").to_string()
    }
}

fn fmt_day(ts: i64) -> String {
    let Some(t) = Local.timestamp_opt(ts, 0).single() else { return String::new() };
    let today = Local::now().date_naive();
    let d = t.date_naive();
    if d == today {
        "TODAY".into()
    } else if d == today.pred_opt().unwrap_or(today) {
        "YESTERDAY".into()
    } else if (today - d).num_days() < 7 {
        t.format("%A").to_string().to_uppercase()
    } else if d.year() == today.year() {
        t.format("%-d %B").to_string()
    } else {
        t.format("%-d %B %Y").to_string()
    }
}

/// "last seen today at 21:40", "… yesterday at …", "… Monday at …" or "… 03/12/2026", as of `today`.
fn fmt_last_seen(ts: i64, today: chrono::NaiveDate) -> String {
    let Some(t) = Local.timestamp_opt(ts, 0).single() else { return String::new() };
    let d = t.date_naive();
    let at = t.format("%H:%M");
    if d == today {
        format!("last seen today at {at}")
    } else if d == today.pred_opt().unwrap_or(today) {
        format!("last seen yesterday at {at}")
    } else if d < today && (today - d).num_days() < 7 {
        format!("last seen {} at {at}", t.format("%A"))
    } else {
        format!("last seen {}", t.format("%d/%m/%Y"))
    }
}

/// "Today at 21:40", "Yesterday at 08:15" (status updates are at most a day old).
fn fmt_when(ts: i64, today: chrono::NaiveDate) -> String {
    let Some(t) = Local.timestamp_opt(ts, 0).single() else { return String::new() };
    let at = t.format("%H:%M");
    if t.date_naive() == today { format!("Today at {at}") } else { format!("Yesterday at {at}") }
}

/// The ring around a status avatar: a piece per update, green until it's seen.
fn status_ring(p: &egui::Painter, c: egui::Pos2, r: f32, seen: &[bool], new: Color32, old: Color32) {
    let n = seen.len().max(1);
    let gap = if n > 1 { 0.18 } else { 0.0 };
    let tau = std::f32::consts::TAU;
    for (i, s) in seen.iter().enumerate() {
        let a0 = -tau / 4.0 + i as f32 * tau / n as f32 + gap / 2.0;
        let a1 = a0 + tau / n as f32 - gap;
        let steps = ((a1 - a0) * r / 3.0).ceil().max(2.0) as usize;
        let pts: Vec<egui::Pos2> = (0..=steps)
            .map(|k| {
                let a = a0 + (a1 - a0) * k as f32 / steps as f32;
                c + vec2(a.cos(), a.sin()) * r
            })
            .collect();
        p.add(egui::Shape::line(pts, Stroke::new(2.5, if *s { old } else { new })));
    }
}

/// The Status button's icon: a broken ring around a dot.
/// The ⋮ of a menu button.
fn dots(p: &egui::Painter, c: egui::Pos2, col: Color32) {
    for k in [-1.0, 0.0, 1.0] {
        p.circle_filled(c + vec2(0.0, k * 5.5), 2.0, col);
    }
}

fn status_icon(p: &egui::Painter, c: egui::Pos2, r: f32, col: Color32) {
    let tau = std::f32::consts::TAU;
    for i in 0..4 {
        let a0 = -tau / 4.0 + i as f32 * tau / 4.0 + 0.22;
        let a1 = a0 + tau / 4.0 - 0.44;
        let pts: Vec<egui::Pos2> = (0..=6).map(|k| c + vec2((a0 + (a1 - a0) * k as f32 / 6.0).cos(), (a0 + (a1 - a0) * k as f32 / 6.0).sin()) * r).collect();
        p.add(egui::Shape::line(pts, Stroke::new(1.6, col)));
    }
    p.circle_filled(c, r * 0.4, col);
}

fn day_of(ts: i64) -> i64 {
    Local.timestamp_opt(ts, 0).single().map(|t| t.date_naive().num_days_from_ce() as i64).unwrap_or(0)
}

fn qr_texture(ctx: &egui::Context, code: &str) -> Option<TextureHandle> {
    let q = qrcode::QrCode::new(code.as_bytes()).ok()?;
    let w = q.width();
    let colors = q.to_colors();
    let scale = 6;
    let border = 3;
    let n = (w + border * 2) * scale;
    let mut pixels = vec![Color32::WHITE; n * n];
    for y in 0..w {
        for x in 0..w {
            if colors[y * w + x] == qrcode::Color::Dark {
                for dy in 0..scale {
                    for dx in 0..scale {
                        let px = (x + border) * scale + dx;
                        let py = (y + border) * scale + dy;
                        pixels[py * n + px] = Color32::from_rgb(0x12, 0x14, 0x16);
                    }
                }
            }
        }
    }
    Some(ctx.load_texture("qr", egui::ColorImage::new([n, n], pixels), TextureOptions::NEAREST))
}

impl App {
    pub fn new(ctx: &egui::Context, demo: bool) -> App {
        theme::setup_fonts(ctx);
        theme::setup_style(ctx);
        let (tx, rx) = channel();
        let c2 = ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || c2.request_repaint());
        let mut store = if demo { crate::demo::store() } else { Store::load() };
        let conn = if demo { None } else { Some(Conn::start(tx.clone(), wake.clone())) };
        let demo_toast = demo && std::env::args().any(|a| a == "--notify");
        if !demo || demo_toast {
            crate::sys::register_notifications();
        }
        let c3 = ctx.clone();
        let _ = crate::sys::TOAST_WAKE.set(Box::new(move || c3.request_repaint()));
        if demo_toast {
            crate::sys::notify("Dana Levi", "Are we still on for tonight?", "972501111111@s.whatsapp.net", false);
        }
        let ready = demo || !store.me.is_empty();
        let mut settings = Settings::load();
        if let Some(i) = std::env::args().position(|a| a == "--theme") {
            settings.theme = std::env::args().nth(i + 1).unwrap_or_default();
        }
        settings.apply(ctx);
        crate::sys::set_quiet(settings.quiet_until);
        if demo {
            settings.background = std::env::args().any(|a| a == "--keep-running");
            settings.apply_background(ctx, false);
        } else {
            settings.apply_background(ctx, true);
            if !ready {
                // started hidden but not linked yet: show the window, it needs the QR code
                crate::sys::TRAY_SHOW.store(true, std::sync::atomic::Ordering::SeqCst);
                ctx.request_repaint();
            }
        }
        // the zoom picked with Ctrl + / Ctrl − last time
        if settings.zoom > 0.0 && (settings.zoom - 1.0).abs() > 0.001 {
            ctx.set_zoom_factor(settings.zoom.clamp(ZOOM_MIN, ZOOM_MAX));
        }
        // `UI_TEST_ZOOM=1.5` (screenshots): draws everything larger, like a high-DPI screen
        if let Some(z) = std::env::var("UI_TEST_ZOOM").ok().and_then(|z| z.parse::<f32>().ok()) {
            ctx.set_zoom_factor(z);
        }
        // `--open <name>` (demo/testing): start with that chat open
        let args: Vec<String> = std::env::args().collect();
        let open = args.iter().position(|a| a == "--open").and_then(|i| args.get(i + 1)).and_then(|q| {
            let q = q.to_lowercase();
            store.chats.values().find(|c| store.chat_name(c).to_lowercase().contains(&q)).map(|c| c.id.clone())
        });
        // `--demo --open <chat> --draft <text>` (a literal `\n` = new line): a pre-filled message box, for testing
        let drafts = match (demo, &open, args.iter().position(|a| a == "--draft").and_then(|i| args.get(i + 1))) {
            // `@path` reads the text from a UTF-8 file (command lines can mangle Hebrew)
            (true, Some(c), Some(d)) => {
                let d = match d.strip_prefix('@') {
                    Some(path) => std::fs::read_to_string(path).unwrap_or_default().trim_start_matches('\u{feff}').to_string(),
                    None => d.clone(),
                };
                HashMap::from([(c.clone(), d.replace(r"\n", "\n"))])
            }
            _ => store.drafts.clone(),
        };
        // status updates last a day
        if let Some(c) = store.chats.get_mut(STATUS) {
            let since = now() - 86400;
            c.messages.retain(|m| m.ts > since);
        }
        let draft_mentions = store.draft_mentions.clone();
        let mut app = App {
            conn,
            tx,
            rx,
            wake,
            demo,
            store,
            phase: if ready { Phase::Ready } else { Phase::Starting },
            connected: demo,
            syncing: None,
            offline_since: (!demo).then(Instant::now),
            open,
            search: if demo { std::env::args().skip_while(|a| a != "--search").nth(1).unwrap_or_default() } else { String::new() },
            title: crate::sys::TITLE.to_string(),
            search_cache: None,
            filter: Filter::All,
            archived_view: false,
            hidden_view: false,
            at_bottom: true,
            pan: None,
            select: None,
            select_k: 0.0,
            react_bar: None,
            react_list: None,
            emoji_q: String::new(),
            emoji_sel: 0,
            emoji_shut: None,
            presence: if demo { crate::demo::presence() } else { HashMap::new() },
            keys_open: false,
            zoom_seen: 0.0,
            last_content: (String::new(), 0.0),
            anchor: None,
            scroll_to: None,
            last_view_h: 0.0,
            jump: None,
            unread_mark: None,
            unfocused_since: None,
            online: true,
            drafts,
            reply_to: None,
            reply_from: None,
            link_phone: None,
            story: None,
            call: None,
            photo: None,
            photo_tex: None,
            photo_pick: Arc::new(std::sync::Mutex::new(None)),
            editing: None,
            avatars: HashMap::new(),
            big_avatar: None,
            avatar_fetches: 0,
            thumbs: HashMap::new(),
            anim_frames: HashMap::new(),
            anim_decoded: Default::default(),
            anim_decoding: HashSet::new(),
            anim_still: HashSet::new(),
            anim_playing: HashMap::new(),
            anim_played: HashSet::new(),
            born: Default::default(),
            viewer: None,
            notices: vec![],
            last_save: Instant::now(),
            focused: true,
            stick_bottom: true,
            shown: 120,
            typing_sent: None,
            emoji_open: std::env::args().any(|a| a == "--stickers"),
            composer_rows: 1,
            sticker_tab: std::env::args().any(|a| a == "--stickers"),
            sticker_list: None,
            sticker_fetching: HashSet::new(),
            save_only: HashSet::new(),
            copy_pending: HashSet::new(),
            previews: HashMap::new(),
            preview_fetching: HashSet::new(),
            preview_loads: (0, 0),
            draft_mentions,
            mention_sel: 0,
            mention_asked: HashSet::new(),
            link_fetched: Default::default(),
            link_typing: None,
            link_requested: HashSet::new(),
            link_dismissed: HashSet::new(),
            waiting: HashMap::new(),
            sticker_fresh: HashMap::new(),
            sticker_index: None,
            pal: theme::pal(true),
            groups_fetched: false,
            pending_sends: HashSet::new(),
            once_files: HashMap::new(),
            early_receipts: HashMap::new(),
            highlight: None,
            focus_composer: false,
            msg_sel: None,
            msg_sel_from: (0..0, bidi::Unit::Char),
            // `--demo --sound <file>`: as if that file was chosen in ⋯ → Choose…, for testing
            sound_pick: Arc::new(std::sync::Mutex::new(if demo { std::env::args().skip_while(|a| a != "--sound").nth(1).map(|p| (None, PathBuf::from(p))) } else { None })),
            picked: Arc::new(std::sync::Mutex::new(match std::env::args().skip_while(|a| a != "--attach").nth(1) {
                Some(p) if demo => vec![media::stage_files(vec![p.into()])],
                _ => vec![],
            })),
            attach: None,
            snap: None,
            place_msgs: Arc::default(),
            sticker_made: Arc::default(),
            settings,
            demo_live: (demo && std::env::args().any(|a| a == "--live")).then(|| (Instant::now(), 0)),
            player: None,
            want_play: None,
            audio_loading: HashSet::new(),
            speed: 1.0,
            recorder: None,
            dialog: None,
            find: None,
            menu_open: false,
            seen: Default::default(),
            scrolled: Default::default(),
            recent_emoji: vec![],
            side: Side::Chats,
            contact_q: String::new(),
            info_open: false,
            side_shown: Side::NewChat,
            infos: HashMap::new(),
            tab: Tab::Chats,
            new_call: false,
            starred_chat: None,
            profile_edit: None,
            privacy: None,
            blocked: None,
            info_edit: None,
            info_media: None,
            msg_info: None,
            status_text: None,
            stage_for: Arc::default(),
        };
        app.import_old_calls();
        app
    }

    /// Your contacts on WhatsApp, for posting a status.
    fn status_contacts(&self) -> Vec<String> {
        self.store.contacts.keys().filter(|j| j.ends_with("@s.whatsapp.net") && !self.store.is_me(j)).cloned().collect()
    }

    /// Posts the text status being written.
    fn post_text_status(&mut self) {
        let Some((text, color)) = self.status_text.take() else { return };
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        let argb = STATUS_COLORS[color % STATUS_COLORS.len()];
        match &self.conn {
            Some(conn) => {
                let Some(id) = conn.new_id() else { return };
                conn.set_status_contacts(self.status_contacts());
                conn.post_text_status(id, text, argb);
                self.notice("Posting your status…");
            }
            None => {
                let m = Msg { id: format!("DEMO-STATUS-{}", now()), from_me: true, ts: now(), text, bg: argb, status: Status::Read, ..Default::default() };
                self.store.chat(STATUS).upsert(m);
                self.notice("Demo mode: your status is only here.");
            }
        }
    }

    /// Writing a text status: big white text on a colour, like the phone.
    fn status_text_ui(&mut self, ctx: &egui::Context) {
        let Some((_, color)) = self.status_text.as_ref() else { return };
        let bg = theme::hex(STATUS_COLORS[*color % STATUS_COLORS.len()] & 0xFF_FFFF);
        let screen = ctx.content_rect();
        let mut close = false;
        let mut post = false;
        let mut next_color = false;
        egui::Area::new(Id::new("status-compose")).fixed_pos(screen.min).order(egui::Order::Foreground).show(ctx, |ui| {
            crate::motion::tag(ui, crate::motion::Motion::Modal, 0);
            ui.painter().rect_filled(screen, 0.0, bg);
            ui.interact(screen, Id::new("status-compose-block"), Sense::click());
            // close
            let xb = Rect::from_center_size(screen.min + vec2(36.0, 36.0), vec2(44.0, 44.0));
            let xr = ui.interact(xb, Id::new("status-x"), Sense::click());
            hover_circle(ui, &xr, xb.center(), 22.0, Color32::from_black_alpha(40));
            ui.painter().text(xb.center(), Align2::CENTER_CENTER, icon::CLOSE, font(18.0), Color32::WHITE);
            close |= xr.on_hover_text("Close (Esc)").clicked();
            // colour
            let cb = Rect::from_center_size(pos2(screen.right() - 36.0, screen.top() + 36.0), vec2(44.0, 44.0));
            let cr = ui.interact(cb, Id::new("status-color"), Sense::click());
            hover_circle(ui, &cr, cb.center(), 22.0, Color32::from_black_alpha(40));
            ui.painter().text(cb.center(), Align2::CENTER_CENTER, "\u{E790}", font(20.0), Color32::WHITE);
            next_color |= cr.on_hover_text("Background colour").clicked();
            // the text, centred
            let w = (screen.width() - 160.0).min(760.0);
            let field = Rect::from_center_size(screen.center(), vec2(w, screen.height() * 0.6));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(field).layout(egui::Layout::top_down(egui::Align::Center)));
            let (text, _) = self.status_text.as_mut().unwrap();
            let lines = text.lines().count().max(1) as f32;
            child.add_space((field.height() - lines * 44.0).max(0.0) / 2.0);
            let (r, _) = bidi::text_edit(&mut child, text, font(34.0), true, "status-text", |t| {
                t.frame(egui::Frame::NONE).hint_text(egui::RichText::new("Type a status").font(font(34.0)).color(Color32::from_white_alpha(150))).desired_width(w).horizontal_align(egui::Align::Center).text_color(Color32::WHITE).char_limit(700)
            });
            if just_opened(ui.ctx(), Id::new("status-text-focus")) || !r.has_focus() {
                r.request_focus();
            }
            // post
            let can = !self.status_text.as_ref().unwrap().0.trim().is_empty();
            let sb = Rect::from_center_size(pos2(screen.right() - 60.0, screen.bottom() - 60.0), vec2(56.0, 56.0));
            let sr = ui.interact(sb, Id::new("status-send"), Sense::click());
            ui.painter().circle_filled(sb.center(), 28.0, if can { theme::hex(0x00a884) } else { Color32::from_black_alpha(60) });
            ui.painter().text(sb.center(), Align2::CENTER_CENTER, icon::SEND, font(20.0), Color32::WHITE);
            post |= can && sr.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Post (Ctrl+Enter)").clicked();
            ui.painter().text(pos2(screen.center().x, screen.bottom() - 30.0), Align2::CENTER_CENTER, "Shown to your contacts for 24 hours, as your status privacy on your phone allows", font(13.0), Color32::from_white_alpha(190));
        });
        let (esc, ctrl_enter) = ctx.input_mut(|i| (i.consume_key(egui::Modifiers::NONE, Key::Escape), i.consume_key(egui::Modifiers::CTRL, Key::Enter)));
        if next_color {
            if let Some((_, c)) = self.status_text.as_mut() {
                *c = (*c + 1) % STATUS_COLORS.len();
            }
        }
        if post || ctrl_enter {
            self.post_text_status();
        } else if close || esc {
            self.status_text = None;
        }
    }

    /// Calls logged in chats before the Calls tab existed go into its history (once).
    fn import_old_calls(&mut self) {
        if !self.store.calls.is_empty() {
            return;
        }
        let mut found = vec![];
        for c in self.store.chats.values() {
            for m in c.messages.iter().filter(|m| m.kind == Kind::System) {
                if let Some(rec) = panels::call_from_line(m, &c.id) {
                    found.push(rec);
                }
            }
        }
        for rec in found {
            self.store.add_call(rec);
        }
    }

    /// The custom notification sound, if one is set and its file is still there.
    /// The default notification sound's file; None = the Windows sound.
    fn custom_sound(&self) -> Option<PathBuf> {
        sound_file(&self.settings.sound)
    }

    /// The sound a chat plays: its own, or the default.
    fn chat_sound_key(&self, chat: &str) -> &str {
        self.settings.chat_sounds.get(chat).unwrap_or(&self.settings.sound)
    }

    /// A sound's name as the menus show it.
    fn sound_label(&self, key: &str) -> String {
        match key {
            "" | "windows" => "Windows sound".into(),
            "none" => "No sound".into(),
            _ => match key.strip_prefix("preset:") {
                Some(id) => crate::sounds::PRESETS.iter().find(|p| p.0 == id).map_or(id, |p| p.1).to_string(),
                None => key.split_once('-').map_or(key, |(_, n)| n).to_string(),
            },
        }
    }

    /// Your own sound file (whether or not it's the one in use).
    fn own_sound(&self) -> Option<PathBuf> {
        let p = crate::store::data_dir().join("sounds").join(&self.settings.custom);
        (!self.settings.custom.is_empty() && p.exists()).then_some(p)
    }

    /// Asks for a sound file (off the UI thread); `chat` None = for the default sound.
    fn pick_sound(&self, ctx: &egui::Context, chat: Option<String>) {
        let (owner, slot, ctx) = (crate::sys::own_window(), self.sound_pick.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Some(p) = crate::sys::pick_sound(owner) {
                *slot.lock().unwrap() = Some((chat, p));
                ctx.request_repaint();
            }
        });
    }

    /// Keeps a copy of a chosen sound file (so moving or deleting the original doesn't
    /// break it), makes it the default sound or `chat`'s sound, and plays it once.
    fn set_sound(&mut self, chat: Option<String>, src: &std::path::Path) {
        let dir = crate::store::data_dir().join("sounds");
        let _ = std::fs::create_dir_all(&dir);
        let file = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "sound.wav".into());
        let name = format!("{}-{file}", now());
        match std::fs::copy(src, dir.join(&name)) {
            Ok(_) => {
                let what = match chat {
                    Some(c) => {
                        let n = self.store.chats.get(&c).map(|ch| self.store.chat_name(ch)).unwrap_or_default();
                        self.settings.chat_sounds.insert(c, name.clone());
                        format!("Sound for {n}: {file}")
                    }
                    None => {
                        self.settings.sound = name.clone();
                        self.settings.custom = name.clone();
                        format!("Notification sound: {file}")
                    }
                };
                self.settings.save();
                self.prune_sounds();
                play_sound_key(&name);
                self.notice(what);
            }
            Err(e) => self.notice(format!("Couldn't use that sound: {e}")),
        }
    }

    /// Deletes copied sound files nothing uses any more.
    fn prune_sounds(&self) {
        let s = &self.settings;
        let used = |n: &str| s.sound == n || s.custom == n || s.chat_sounds.values().any(|v| v == n);
        if let Ok(rd) = std::fs::read_dir(crate::store::data_dir().join("sounds")) {
            for e in rd.flatten() {
                if !used(&e.file_name().to_string_lossy()) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }

    /// The "Notification sound" choices for a chat's menus.
    fn chat_sound_menu(&self, ui: &mut Ui, chat: &str, actions: &mut Vec<Action>) {
        let current = self.settings.chat_sounds.get(chat);
        let mut choices: Vec<(Option<String>, String)> = vec![(None, format!("Default ({})", self.sound_label(&self.settings.sound)))];
        choices.push((Some("windows".into()), "Windows sound".into()));
        choices.extend(crate::sounds::PRESETS.iter().map(|(id, n)| (Some(format!("preset:{id}")), n.to_string())));
        if let Some(c) = current.filter(|c| !matches!(c.as_str(), "windows" | "none") && !c.starts_with("preset:")) {
            choices.push((Some(c.clone()), self.sound_label(c)));
        }
        choices.push((Some("none".into()), "No sound".into()));
        for (key, label) in choices {
            if panels::radio(ui, current == key.as_ref(), label).clicked() {
                actions.push(Action::ChatSound(chat.to_string(), key));
            }
        }
        ui.separator();
        if ui.button("Your own…").on_hover_text("Pick a .wav or .mp3 for this chat").clicked() {
            actions.push(Action::PickChatSound(chat.to_string()));
            ui.close();
        }
    }

    /// All notifications are muted for now (tray menu).
    fn quiet(&self) -> bool {
        crate::sys::quiet_label().is_some()
    }

    fn notice(&mut self, s: impl Into<String>) {
        self.notices.push((s.into(), Instant::now()));
    }

    // ------------------------------------------------------------------ network events

    fn handle(&mut self, ctx: &egui::Context, n: Net) {
        match n {
            Net::Qr(code) => {
                if let Some(tex) = qr_texture(ctx, &code) {
                    self.phase = Phase::Pairing { qr: Some((code, tex)) };
                }
            }
            Net::QrExpired => self.phase = Phase::Expired,
            Net::PairCode(r) => {
                if let Some(lp) = &mut self.link_phone {
                    lp.asking = false;
                    match r {
                        Ok(c) => {
                            lp.code = Some(c);
                            lp.error = None;
                        }
                        Err(e) => lp.error = Some(e),
                    }
                }
            }
            Net::Favorites(list) => {
                let mut seen = HashSet::new();
                self.store.favorites = list.iter().map(|j| self.store.canon(j)).filter(|j| seen.insert(j.clone())).collect();
                self.store.dirty = true;
            }
            Net::Connected => {
                self.connected = true;
                // stickers that failed last time get another try on each connection
                self.sticker_fetching.clear();
                self.offline_since = None;
                if !matches!(self.phase, Phase::Ready) {
                    self.phase = Phase::Ready;
                }
                if !self.groups_fetched {
                    self.groups_fetched = true;
                    if let Some(c) = &self.conn {
                        c.fetch_groups();
                        if !self.store.stickers_synced {
                            c.sync_stickers();
                        }
                    }
                }
                // retry what failed while offline; and whether the people you talk to most
                // are online (the green dots in the list)
                if let Some(c) = &self.conn {
                    for j in self.presence_watch() {
                        c.subscribe_presence(j);
                    }
                }
            }
            Net::Disconnected => {
                self.connected = false;
                self.offline_since.get_or_insert_with(Instant::now);
            }
            Net::LoggedOut(why) => {
                self.connected = false;
                if !self.store.me.is_empty() || matches!(self.phase, Phase::Ready) {
                    self.notice(format!("This computer was unlinked ({why}). Scan the code to link it again."));
                }
                self.restart_fresh();
            }
            Net::Me { pn, lid, name } => {
                if !pn.is_empty() {
                    self.store.me = pn;
                }
                if !lid.is_empty() {
                    self.store.me_lid = lid;
                }
                if !name.is_empty() {
                    self.store.my_name = name;
                }
                if !self.store.me.is_empty() && !self.store.me_lid.is_empty() {
                    let (l, p) = (self.store.me_lid.clone(), self.store.me.clone());
                    self.store.learn_lid(&l, &p);
                }
                self.store.dirty = true;
            }
            Net::Items { items, live } => {
                for (chat, item) in items {
                    self.apply(chat, item, if live { Origin::Live } else { Origin::Old });
                }
            }
            Net::Missed(items) => {
                for (chat, item) in items {
                    self.apply(chat, item, Origin::Missed);
                }
            }
            Net::History(h) => {
                // some chunks carry no progress; keep the last value instead of blinking
                self.syncing = match h.progress {
                    Some(p) if p >= 100 => None,
                    Some(p) => Some((p, Instant::now())),
                    None => self.syncing.map(|(p, _)| (p, Instant::now())),
                };
                for (lid, pn) in &h.lids {
                    self.store.learn_lid(lid, pn);
                }
                for (jid, name) in &h.push_names {
                    let j = self.store.canon(jid);
                    self.store.contacts.entry(j).or_default().push_name = name.clone();
                }
                for c in h.chats.iter().filter(|c| c.id != STATUS) {
                    let id = self.store.canon(&c.id);
                    let chat = self.store.chat(&id);
                    // cleared or deleted since: the old state isn't wanted back
                    if chat.cleared > 0 && c.ts <= chat.cleared {
                        continue;
                    }
                    if !c.name.is_empty() {
                        chat.name = c.name.clone();
                    }
                    chat.unread = c.unread;
                    chat.marked_unread = c.marked_unread;
                    chat.pinned = c.pinned;
                    chat.archived = c.archived;
                    chat.muted_until = c.muted_until;
                    chat.last_ts = chat.last_ts.max(c.ts);
                }
                for (chat, item) in h.items {
                    self.apply(chat, item, Origin::Old);
                }
                self.store.dirty = true;
            }
            Net::Receipt { chat, ids, status, who, ts } => {
                let chat = self.store.canon(&chat);
                let who = if who.is_empty() { who } else { self.store.canon(&who) };
                for id in ids {
                    // A receipt can name the other person by their LID before that's known to be
                    // the same chat, so a message not in the named chat is looked for everywhere.
                    let found = self.store.chats.get(&chat).and_then(|c| c.find(&id)).map(|i| (chat.clone(), i)).or_else(|| {
                        self.store.chats.iter().find_map(|(k, c)| c.find(&id).map(|i| (k.clone(), i)))
                    });
                    match found {
                        Some((k, i)) => {
                            let m = &mut self.store.chats.get_mut(&k).unwrap().messages[i];
                            // (and a view-once one of theirs you opened on your phone)
                            if (m.from_me || (m.once && status == Status::Played)) && m.status < status {
                                m.status = status;
                                self.store.dirty = true;
                            }
                            if m.from_me && m.note_seen(&who, status, ts) {
                                self.store.dirty = true;
                            }
                        }
                        // the receipt beat its message here (a message sent from your phone,
                        // say): keep it for when the message comes
                        None => {
                            if self.early_receipts.len() > 2000 {
                                self.early_receipts.clear();
                            }
                            let e = self.early_receipts.entry(id).or_insert((status, vec![]));
                            e.0 = e.0.max(status);
                            if !who.is_empty() && e.1.len() < 64 {
                                e.1.push((who.clone(), status, ts));
                            }
                        }
                    }
                }
            }
            Net::Typing { chat, who, on } => {
                let chat = self.store.canon(&chat);
                let who = self.store.canon(&who);
                if let Some(c) = self.store.chats.get_mut(&chat) {
                    c.typing = if on { Some((who, now() + 25)) } else { None };
                }
            }
            Net::Presence { who, online, last_seen } => {
                let who = self.store.canon(&who);
                // an "offline" without a time keeps the last one we had
                let before = self.presence.get(&who).and_then(|p| p.1);
                self.presence.insert(who, (online, last_seen.filter(|t| *t > 0).or(before)));
            }
            Net::Contact { jid, name } => {
                let j = self.store.canon(&jid);
                self.store.contacts.entry(j).or_default().name = name;
                self.store.dirty = true;
            }
            Net::PushName { jid, name } => {
                let j = self.store.canon(&jid);
                let c = self.store.contacts.entry(j).or_default();
                if c.push_name != name {
                    c.push_name = name;
                    self.store.dirty = true;
                }
            }
            Net::Lid { lid, pn } => {
                self.store.learn_lid(&lid, &pn);
                if let Some(o) = &self.open {
                    if *o == lid {
                        self.open = Some(pn);
                    }
                }
            }
            Net::Info { chat, info } => {
                let chat = self.store.canon(&chat);
                if let Some(e) = info.ephemeral {
                    self.store.chat(&chat).ephemeral = e;
                }
                self.infos.insert(chat, info);
            }
            Net::GroupCreated { jid, subject } => {
                let c = self.store.chat(&jid);
                c.name = subject;
                c.last_ts = now();
                self.store.dirty = true;
                self.side = Side::Chats;
                self.open_chat(jid);
            }
            Net::Groups(gs) => {
                for (id, subject) in gs {
                    let c = self.store.chat(&id);
                    c.name = subject;
                }
                self.store.dirty = true;
            }
            Net::ChatMeta { jid, meta } => {
                let id = self.store.canon(&jid);
                let open = self.open.as_deref() == Some(id.as_str());
                let c = self.store.chat(&id);
                match meta {
                    Meta::Pinned(p) => {
                        c.pinned = p;
                        if c.pin_ts() == 0 {
                            c.pin_order = 0;
                        }
                    }
                    Meta::Archived(a) => c.archived = a,
                    Meta::Muted(m) => c.muted_until = m,
                    Meta::Read(r) => {
                        if r {
                            c.unread = 0;
                            c.marked_unread = false;
                        } else if !open {
                            c.marked_unread = true;
                        }
                    }
                    Meta::Cleared(t) => c.clear(t, true),
                    Meta::Deleted(t) => {
                        c.delete(t);
                        if open && c.messages.is_empty() {
                            self.open = None;
                            self.info_open = false;
                        }
                    }
                }
                self.store.dirty = true;
            }
            Net::Sent { chat, id, error } => {
                self.pending_sends.remove(&id);
                let chat = self.store.canon(&chat);
                if let Some(c) = self.store.chats.get_mut(&chat) {
                    if let Some(i) = c.find(&id) {
                        let m = &mut c.messages[i];
                        if error.is_some() {
                            m.status = Status::Error;
                        } else if m.status < Status::Sent {
                            m.status = Status::Sent;
                        }
                    }
                }
                if let Some(e) = error {
                    self.notice(format!("Message not sent: {}", crate::net::short_error(&e)));
                }
                self.store.dirty = true;
            }
            Net::Downloaded { chat, id, result } => match result {
                Ok(path) => {
                    let chat = self.store.canon(&chat);
                    if let Some(c) = self.store.chats.get_mut(&chat) {
                        if let Some(i) = c.find(&id) {
                            if let Some(md) = c.messages[i].media.as_mut() {
                                md.local = Some(path.clone());
                            }
                        }
                    }
                    self.store.dirty = true;
                    if self.save_only.remove(&id) || media::open_file(&path) {
                        self.notice(format!("Saved to {}", path.display()));
                    } else {
                        self.notice(PROGRAM_NOTICE);
                    }
                }
                Err(e) => self.notice(format!("Download failed: {e}")),
            },
            Net::Image { chat, id, result } => {
                let key = format!("{chat}/{id}");
                let copy = self.copy_pending.remove(&key);
                let viewing = self.viewer.as_ref().is_some_and(|v| v.chat == chat && v.id == id);
                // (name, kind) it's kept under, from the viewer or else its message
                let msg = self.store.chats.get(&chat).and_then(|c| c.find(&id).map(|i| &c.messages[i]));
                let what = match self.viewer.as_ref().filter(|_| viewing) {
                    Some(v) => Some((v.name.clone(), v.kind)),
                    None => msg.and_then(|m| Some((m.media.as_ref()?.file_name.clone(), m.kind))),
                };
                let Some((name, kind)) = what.filter(|_| copy || viewing) else { return };
                match result {
                    Ok(bytes) => {
                        // kept in the media cache: "Save" copies it, and it opens again offline
                        let path = media::cache_file(&key, &name, kind);
                        let _ = std::fs::write(&path, &bytes);
                        if matches!(kind, Kind::Video | Kind::Gif) {
                            // a sharp frame for its bubble, now that the video is here
                            self.preview_fetching.remove(&key);
                        }
                        if copy {
                            self.copy_picture(Picture::File(path.clone()));
                        }
                        if viewing {
                            self.show_file(ctx, path);
                        }
                    }
                    Err(e) => {
                        if let Some(v) = self.viewer.as_mut().filter(|_| viewing) {
                            v.error = Some(format!("Couldn't load this: {e}"));
                        }
                        if copy {
                            self.notice(format!("Couldn't copy the image: {e}"));
                        }
                    }
                }
            }
            Net::ImageCopied(r) => match r {
                Ok(()) => self.notice("Image copied"),
                Err(e) => self.notice(format!("Couldn't copy the image: {e}")),
            },
            Net::VideoAudio { id, pcm } => {
                if let Some(vid) = self.viewer.as_mut().filter(|v| v.id == id).and_then(|v| v.video.as_mut()) {
                    vid.attach_audio(pcm);
                }
            }
            Net::Call(c) => self.on_call(ctx, c),
            Net::Picture { target, result } => match result {
                Ok(jpeg) => {
                    let jid = if target.is_empty() { self.store.me.clone() } else { target };
                    let _ = std::fs::write(avatar_path(&jid), jpeg.as_deref().unwrap_or_default());
                    self.avatars.remove(&jid);
                    self.big_avatar = None;
                    self.photo_tex = None;
                    self.notice(if jpeg.is_some() { "Photo changed" } else { "Photo removed" });
                }
                Err(e) => self.notice(e),
            },
            Net::Avatar { jid, bytes } => {
                self.avatar_fetches = self.avatar_fetches.saturating_sub(1);
                let jid = self.store.canon(&jid);
                let path = avatar_path(&jid);
                match bytes {
                    Ok(b) => {
                        let b = b.unwrap_or_default();
                        let _ = std::fs::write(&path, &b);
                        let _ = std::fs::remove_file(old_avatar_path(&path));
                        let a = match media::decode(&b, small_avatar(ctx)) {
                            Some(img) => Avatar::Tex(ctx.load_texture(format!("av-{jid}"), img, TextureOptions::LINEAR)),
                            None => Avatar::None,
                        };
                        if self.big_avatar.as_ref().is_some_and(|(j, _)| *j == jid) {
                            self.big_avatar = None;
                        }
                        self.avatars.insert(jid, a);
                    }
                    // keep the picture from last time, if there is one
                    Err(()) => {
                        if matches!(self.avatars.get(&jid), Some(Avatar::Loading)) {
                            self.avatars.insert(jid, Avatar::None);
                        }
                    }
                }
            }
            Net::StickerFile { hash, ok } => {
                // a failed one stays in `sticker_fetching`, so it isn't retried every frame
                if ok {
                    self.sticker_fetching.remove(&hash);
                    self.thumbs.remove(&format!("stk/{hash}"));
                }
            }
            Net::StickerReuploaded { hash, proto } => {
                // the phone uploaded it again: try once more, from the fresh copy first
                if let Some(f) = self.store.stickers.iter_mut().find(|f| f.hash == hash) {
                    f.proto = proto.clone();
                    self.store.dirty = true;
                    self.sticker_list = None;
                }
                self.sticker_fresh.insert(hash.clone(), proto);
                self.sticker_fetching.remove(&hash);
                self.thumbs.remove(&format!("stk/{hash}"));
            }
            Net::FavSticker { hash, proto, ts, on } => {
                if self.store.set_favorite(&hash, proto, ts, on) {
                    self.sticker_list = None;
                }
            }
            Net::DeletedForMe { chat, id } => {
                let chat = self.store.canon(&chat);
                if let Some(c) = self.store.chats.get_mut(&chat) {
                    c.delete_for_me(&id);
                    self.store.dirty = true;
                }
            }
            Net::StickersSynced => {
                self.store.stickers_synced = true;
                self.store.dirty = true;
            }
            Net::Audio { chat, id, result } => {
                self.audio_loading.remove(&id);
                match result {
                    Ok(pcm) => {
                        if let Some((c, i, from)) = self.want_play.clone().filter(|w| w.1 == id && self.store.canon(&w.0) == self.store.canon(&chat)) {
                            self.want_play = None;
                            self.player = None;
                            match crate::audio::Player::start(c.clone(), i.clone(), pcm, self.speed) {
                                Ok(p) => {
                                    if from > 0.0 {
                                        p.seek(from);
                                    }
                                    self.player = Some(p);
                                    self.note_played(&c, &i);
                                }
                                Err(e) => self.notice(e),
                            }
                        }
                    }
                    Err(e) => {
                        if self.want_play.as_ref().is_some_and(|w| w.1 == id) {
                            self.want_play = None;
                            self.notice(format!("Couldn't play this message: {e}"));
                        }
                    }
                }
            }
            Net::Error(e) => self.notice(e),
            Net::CallLog { rec, peers } => {
                let peer = peers.iter().map(|p| self.store.canon(p)).find(|p| !self.store.is_me(p));
                if let Some(peer) = peer {
                    self.store.add_call(crate::store::CallRec { peer, ..rec });
                }
            }
            Net::Privacy(v) => self.privacy = Some(v),
            Net::Blocked(v) => self.blocked = Some(v.iter().map(|j| self.store.canon(j)).collect()),
            Net::InviteLink { chat, result } => match result {
                Ok(link) => {
                    ctx.copy_text(link.clone());
                    let _ = chat;
                    self.notice(format!("Invite link copied: {link}"));
                }
                Err(e) => self.notice(format!("Couldn't get the invite link: {e}")),
            },
            Net::ProfileSaved { about, result } => match result {
                Ok(_) => self.notice(if about { "About changed" } else { "Name changed" }),
                Err(e) => {
                    self.notice(format!("Couldn't change your {}: {e}", if about { "about" } else { "name" }));
                    let me = self.store.me.clone();
                    if let Some(conn) = &self.conn {
                        conn.chat_info(me);
                    }
                }
            },
        }
    }

    /// Starts playing a voice / audio message (from `from`, 0-1), loading its audio first.
    fn play(&mut self, chat: String, id: String, from: f32) {
        self.player = None;
        let Some(md) = self.store.chats.get(&chat).and_then(|c| c.find(&id).map(|i| c.messages[i].clone())).and_then(|m| m.media) else { return };
        self.want_play = Some((chat.clone(), id.clone(), from));
        // a sound file sent from this PC plays from the file itself
        let cache = md.local.clone().filter(|p| p.exists()).unwrap_or_else(|| crate::audio::cache_path(&id));
        if cache.exists() || self.demo {
            let (tx, wake) = (self.tx.clone(), self.wake.clone());
            let secs = md.seconds.max(1);
            std::thread::spawn(move || {
                let result = match std::fs::read(&cache) {
                    Ok(b) => crate::audio::decode(&b),
                    // demo: a made-up voice (a few syllables of tone)
                    Err(_) => Ok(crate::demo::voice(secs)),
                };
                let _ = tx.send(Net::Audio { chat, id, result });
                wake();
            });
        } else if md.proto.is_empty() {
            self.want_play = None;
        } else if let Some(conn) = &self.conn {
            self.audio_loading.insert(id.clone());
            conn.fetch_audio(chat, id, md.proto);
        } else {
            self.want_play = None;
            self.notice("Playing needs a connection.");
        }
    }

    /// Someone's voice message started playing: the first time, WhatsApp is told it was
    /// played, as the phone does (the sender sees a blue microphone).
    fn note_played(&mut self, chat: &str, id: &str) {
        let Some(c) = self.store.chats.get_mut(chat) else { return };
        let Some(i) = c.find(id) else { return };
        let m = &mut c.messages[i];
        if m.from_me || m.kind != Kind::Voice || m.status >= Status::Played {
            return;
        }
        m.status = Status::Played;
        let r = read_ref(m);
        self.store.dirty = true;
        if let Some(conn) = &self.conn {
            conn.mark_played(chat.to_string(), vec![r]);
        }
    }

    /// Picks or unpicks a poll option and sends the new vote.
    fn vote(&mut self, chat: String, id: String, i: usize) {
        let me = self.store.me.clone();
        let Some(c) = self.store.chats.get_mut(&chat) else { return };
        let Some(k) = c.find(&id) else { return };
        let Some(p) = c.messages[k].poll.as_mut() else { return };
        let mut mine = p.votes.get("me").cloned().unwrap_or_default();
        if mine.contains(&i) {
            mine.retain(|&x| x != i);
        } else if p.multi {
            mine.push(i);
            mine.sort();
        } else {
            mine = vec![i];
        }
        let names: Vec<String> = mine.iter().filter_map(|&x| p.options.get(x).cloned()).collect();
        p.votes.insert("me".into(), mine);
        let (creator, secret) = (if p.creator.is_empty() { me } else { p.creator.clone() }, p.secret.clone());
        self.store.dirty = true;
        if let Some(conn) = &self.conn {
            if secret.is_empty() {
                self.notice("This poll can't be voted on from here (its key didn't come with it).");
                return;
            }
            conn.vote(chat, id, creator, secret, names);
        }
    }

    /// Stops the recording and sends it (or throws it away).
    fn finish_recording(&mut self, send: bool) {
        let Some((chat, rec)) = self.recorder.take() else { return };
        if !send {
            return;
        }
        let Some(voice) = rec.finish() else {
            self.notice("Hold on a little longer: that recording was too short.");
            return;
        };
        let id = match &self.conn {
            Some(c) => match c.new_id() {
                Some(id) => id,
                None => {
                    self.notice("Not connected yet.");
                    return;
                }
            },
            None => format!("DEMO{}", now()),
        };
        let _ = std::fs::write(crate::audio::cache_path(&id), &voice.ogg);
        let msg = Msg {
            id: id.clone(),
            from_me: true,
            ts: now(),
            kind: Kind::Voice,
            status: if self.demo { Status::Read } else { Status::Pending },
            media: Some(crate::store::Media { seconds: voice.seconds, waveform: voice.waveform.clone(), mime: "audio/ogg; codecs=opus".into(), ..Default::default() }),
            ..Default::default()
        };
        self.pending_sends.insert(id.clone());
        self.store.chat(&chat).upsert(msg);
        self.store.dirty = true;
        self.stick_bottom = true;
        if let Some(conn) = &self.conn {
            conn.send_voice(chat.clone(), id, voice, self.store.chats.get(&chat).map_or(0, |c| c.ephemeral));
        }
    }

    /// Keeps a reaction, edit or deletion until its message arrives (history can deliver
    /// them in either order).
    fn wait_for(&mut self, chat: String, target: String, item: Item) {
        if self.waiting.len() >= 5000 {
            self.waiting.clear();
        }
        self.waiting.entry((chat, target)).or_default().push(item);
    }

    fn apply(&mut self, chat: String, item: Item, origin: Origin) {
        let live = origin == Origin::Live;
        let raw_chat = chat;
        let chat = self.store.canon(&raw_chat);
        let is_open = self.open.as_deref() == Some(chat.as_str());
        match item {
            Item::New(mut m) => {
                // where it really came from: the group member, or the chat itself
                let by_member = chat.ends_with("@g.us") || chat == STATUS;
                let raw = if by_member { m.sender.clone() } else { raw_chat.clone() };
                if !m.sender.is_empty() {
                    m.sender = self.store.canon(&m.sender);
                }
                let shown = if by_member { &m.sender } else { &chat };
                if !m.from_me && raw.ends_with("@lid") && raw != *shown {
                    m.via = raw;
                }
                if !m.reactions.is_empty() {
                    for r in &mut m.reactions {
                        r.0 = self.store.canon_reactor(&r.0);
                    }
                    crate::store::dedupe_reactions(&mut m.reactions);
                }
                if m.from_me && m.status == Status::Pending && !self.pending_sends.contains(&m.id) {
                    m.status = Status::Sent;
                }
                if let Some((st, seen)) = self.early_receipts.remove(&m.id).filter(|_| m.from_me) {
                    m.status = m.status.max(st);
                    for (who, st, ts) in seen {
                        m.note_seen(&who, st, ts);
                    }
                }
                // status updates show in Status, never as unread messages
                let notify = live && !m.from_me && !m.waiting && chat != STATUS;
                // Came while this computer was offline: unread until it's read here (or on the
                // phone, whose read receipt comes after it). Without this, reading it here sent
                // no read receipt, so the phone kept its notification.
                let missed = origin == Origin::Missed && !m.from_me && !m.waiting && chat != STATUS;
                let preview = self.preview(&m);
                let sender = m.sender.clone();
                let read = read_ref(&m);
                let id = m.id.clone();
                let msg_id = id.clone();
                let c = self.store.chat(&chat);
                let new = c.upsert(m);
                c.typing = None;
                if new && notify {
                    if is_open && self.focused {
                        if let Some(conn) = &self.conn {
                            conn.mark_read(chat.clone(), vec![read]);
                        }
                    } else {
                        c.unread += 1;
                        let muted = c.muted(now());
                        let archived = c.archived || c.hidden;
                        if !muted && !archived && !self.focused && self.settings.notifications && !self.quiet() {
                            let cname = self.store.chat_name(&self.store.chats[&chat]);
                            let body = if !self.settings.previews {
                                "New message".to_string()
                            } else if chat.ends_with("@g.us") {
                                format!("{}: {}", self.store.person_name(&sender).trim_start_matches("~ "), preview)
                            } else {
                                preview
                            };
                            let key = self.chat_sound_key(&chat).to_string();
                            let file = sound_file(&key);
                            crate::sys::notify(&cname, &body, &chat, file.is_none() && key != "none");
                            if let Some(p) = file {
                                crate::sys::play_sound(&p);
                            }
                        }
                    }
                } else if new && missed {
                    if is_open && self.focused {
                        if let Some(conn) = &self.conn {
                            conn.mark_read(chat.clone(), vec![read]);
                        }
                    } else {
                        c.unread += 1;
                    }
                }
                // follow new messages only if the chat is already at the bottom (or it's ours);
                // never yank the view while older history is arriving
                if new && is_open && live && (self.at_bottom || !notify) {
                    self.stick_bottom = true;
                } else if new && is_open {
                    // keep the oldest shown message in the list instead of dropping it
                    // from the top while you're reading further up
                    self.shown += 1;
                }
                // a reaction or edit that came before its message
                if let Some(v) = self.waiting.remove(&(chat.clone(), msg_id)) {
                    for item in v {
                        self.apply(chat.clone(), item, Origin::Old);
                    }
                }
            }
            Item::React { target, who, emoji } => {
                let who = self.store.canon_reactor(&who);
                let me = self.store.me.clone();
                let Some(i) = self.store.chats.get(&chat).and_then(|c| c.find(&target)) else {
                    self.wait_for(chat, target.clone(), Item::React { target, who, emoji });
                    return;
                };
                let c = self.store.chats.get_mut(&chat).unwrap();
                let r = &mut c.messages[i].reactions;
                r.retain(|(w, _)| *w != who && !(who == "me" && *w == me));
                if !emoji.is_empty() {
                    r.push((who.clone(), emoji.clone()));
                }
                let mine = c.messages[i].from_me;
                self.note_reaction(&chat, &target, &who, &emoji, live);
                // someone reacted to your message: tell you, like a new message would
                let c = &self.store.chats[&chat];
                if live && mine && who != "me" && !emoji.is_empty() && !self.focused && self.settings.notifications && self.settings.reaction_alerts && !self.quiet() && !c.muted(now()) && !c.archived && !c.hidden {
                    if let Some(body) = self.reaction_line(&chat).map(|b| if self.settings.previews { b } else { "Reacted to your message".to_string() }) {
                        let cname = self.store.chat_name(c);
                        let key = self.chat_sound_key(&chat).to_string();
                        let file = sound_file(&key);
                        crate::sys::notify(&cname, &body, &chat, file.is_none() && key != "none");
                        if let Some(p) = file {
                            crate::sys::play_sound(&p);
                        }
                    }
                }
            }
            Item::Edit { target, text } => {
                let Some(i) = self.store.chats.get(&chat).and_then(|c| c.find(&target)) else {
                    self.wait_for(chat, target.clone(), Item::Edit { target, text });
                    return;
                };
                let c = self.store.chats.get_mut(&chat).unwrap();
                c.messages[i].text = text;
                c.messages[i].edited = true;
            }
            Item::Hd { target, msg } => {
                if !self.store.chat(&chat).set_hd(&target, &msg) {
                    // the first copy never came: this one is the message, then
                    self.apply(chat, Item::New(*msg), origin);
                    return;
                }
                // what was kept of the small copy
                let key = format!("{chat}/{target}");
                if let Some(m) = self.store.chats.get(&chat).and_then(|c| c.find(&target).map(|i| &c.messages[i])) {
                    if let Some(md) = &m.media {
                        let _ = std::fs::remove_file(media::cache_file(&key, &md.file_name, m.kind));
                    }
                }
                let _ = std::fs::remove_file(media::preview_path(&key));
                self.previews.remove(&key);
                self.preview_fetching.remove(&key);
            }
            Item::Pinned(p) => {
                self.store.chat(&chat).pin(p);
            }
            Item::Revoke { target } => {
                if self.store.chats.get(&chat).and_then(|c| c.find(&target)).is_none() {
                    self.wait_for(chat, target.clone(), Item::Revoke { target });
                    return;
                }
                if let Some(c) = self.store.chats.get_mut(&chat) {
                    if let Some(i) = c.find(&target) {
                        let m = &mut c.messages[i];
                        m.revoked = true;
                        m.text.clear();
                        m.media = None;
                        m.cards.clear();
                        m.raw.clear();
                        m.quote = None;
                        m.reactions.clear();
                    }
                }
            }
            Item::PollVote { target, voter, payload, iv } => {
                let me = self.store.me.clone();
                let Some(p) = self.store.chats.get(&chat).and_then(|c| c.find(&target).and_then(|i| c.messages[i].poll.clone())) else { return };
                if p.secret.is_empty() {
                    return;
                }
                let creator = if p.creator.is_empty() { me.clone() } else { p.creator.clone() };
                let voter_jid = if voter == "me" { me } else { voter.clone() };
                if let Some(conn) = &self.conn {
                    conn.decrypt_vote(chat, target, creator, p.secret, voter, voter_jid, payload, iv);
                }
                return;
            }
            Item::PollChoice { target, voter, hashes } => {
                let voter = if voter == "me" || voter == self.store.me { "me".to_string() } else { self.store.canon(&voter) };
                if let Some(c) = self.store.chats.get_mut(&chat) {
                    if let Some(i) = c.find(&target) {
                        if let Some(p) = c.messages[i].poll.as_mut() {
                            let chosen: Vec<usize> = p
                                .options
                                .iter()
                                .enumerate()
                                .filter(|(_, o)| hashes.iter().any(|h| h.as_slice() == crate::net::option_hash(o)))
                                .map(|(i, _)| i)
                                .collect();
                            p.votes.insert(voter, chosen);
                        }
                    }
                }
            }
        }
        self.store.dirty = true;
    }

    fn restart_fresh(&mut self) {
        if self.call.as_ref().is_some_and(|c| c.state == CallState::Incoming) {
            self.decline_call();
        } else {
            self.hang_up();
        }
        if let Some(c) = self.conn.take() {
            c.shutdown();
        }
        crate::store::new_session_db();
        Store::wipe();
        self.store = Store::default();
        self.drafts.clear();
        self.draft_mentions.clear();
        self.open = None;
        self.avatars.clear();
        self.big_avatar = None;
        self.thumbs.clear();
        self.groups_fetched = false;
        self.phase = Phase::Starting;
        self.conn = Some(Conn::start(self.tx.clone(), self.wake.clone()));
    }

    // ------------------------------------------------------------------ actions

    /// Puts unsent drafts into the store, so they're still there after a restart.
    fn keep_drafts(&mut self) {
        // (a message being edited isn't a draft)
        let editing = self.editing.as_ref().map(|(c, _)| c.as_str());
        let keep: HashMap<String, String> =
            self.drafts.iter().filter(|(c, d)| !d.trim().is_empty() && editing != Some(c.as_str())).map(|(c, d)| (c.clone(), d.clone())).collect();
        if keep != self.store.drafts {
            self.store.draft_mentions = self.draft_mentions.iter().filter(|(c, _)| keep.contains_key(*c)).map(|(c, v)| (c.clone(), v.clone())).collect();
            self.store.drafts = keep;
            self.store.dirty = true;
        }
    }

    fn open_chat(&mut self, id: String) {
        self.msg_info = None;
        // leaving a half-made edit drops it, or its text would be sent as a new message later
        if let Some((c, _)) = self.editing.take_if(|(c, _)| *c != id) {
            self.drafts.remove(&c);
        }
        if self.open.as_deref() != Some(id.as_str()) {
            self.find = None;
        }
        self.store.chat(&id);
        if let Some((c, at)) = &self.typing_sent {
            if *c != id {
                if let Some(conn) = &self.conn {
                    conn.typing(c.clone(), false);
                }
                let _ = at;
                self.typing_sent = None;
            }
        }
        if self.recorder.as_ref().is_some_and(|(c, _)| *c != id) {
            self.recorder = None;
        }
        self.open = Some(id.clone());
        self.stick_bottom = true;
        self.shown = 120;
        self.reply_to = None;
        if self.editing.take().is_some() {
            self.drafts.remove(&id);
        }
        self.emoji_open = false;
        self.focus_composer = true;
        self.thumbs.clear();
        if let Some(conn) = &self.conn {
            conn.subscribe_presence(id.clone());
        }
        self.unread_mark = None;
        self.mark_open_read();
        // open at the first unread message when there are more than fit below it
        if let Some((_, first, n)) = self.unread_mark.clone().filter(|(c, ..)| *c == id) {
            if n >= 4 {
                self.shown = self.shown.max(n as usize + 20).min(3000);
                self.jump = Some(first);
                self.stick_bottom = false;
            }
        }
    }

    /// Window-wide keys: Ctrl+Tab / Ctrl+Shift+Tab (also Ctrl+PageDown / PageUp) go to the
    /// next or previous chat in the list, Ctrl+F searches in the open chat (or everywhere
    /// when none is open), Ctrl+Shift+F everywhere.
    fn shortcuts(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if self.dialog.is_some() || self.viewer.is_some() || self.attach.is_some() || self.snap.is_some() || self.keys_open || self.story.is_some() {
            return;
        }
        let (prev, next, all, find) = ctx.input_mut(|i| {
            let shift = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
            let prev = i.consume_key(shift, Key::Tab) || i.consume_key(egui::Modifiers::CTRL, Key::PageUp);
            let next = i.consume_key(egui::Modifiers::CTRL, Key::Tab) || i.consume_key(egui::Modifiers::CTRL, Key::PageDown);
            (prev, next, i.consume_key(shift, Key::F), i.consume_key(egui::Modifiers::CTRL, Key::F))
        });
        if prev || next {
            let list = self.visible_chats();
            if !list.is_empty() {
                let at = self.open.as_ref().and_then(|o| list.iter().position(|c| c == o));
                let i = match at {
                    Some(i) if next => (i + 1) % list.len(),
                    Some(i) => (i + list.len() - 1) % list.len(),
                    None => 0,
                };
                actions.push(Action::Open(list[i].clone()));
            }
        }
        if find && self.open.is_some() {
            self.find.get_or_insert_with(Find::default).focus = true;
        } else if find || all {
            self.side = Side::Chats;
            ctx.memory_mut(|m| m.request_focus(Id::new(("bidi_edit", "search"))));
        }
        // the rest of WhatsApp Desktop's shortcuts (see `KEYS`)
        let ctrl = egui::Modifiers::CTRL;
        let cs = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
        // Ctrl+B / Ctrl+I / Ctrl+Shift+X put the words picked in the message box in *bold*,
        // _italic_ or ~strikethrough~, as in WhatsApp. Ctrl+I with nothing picked still opens
        // the contact info.
        let text_id = Id::new(("bidi_edit", "composer"));
        if let Some(chat) = self.open.clone().filter(|_| ctx.memory(|m| m.has_focus(text_id))) {
            let picked = egui::TextEdit::load_state(ctx, text_id).and_then(|s| s.cursor.char_range()).is_some_and(|r| !r.is_empty());
            let mark = ctx.input_mut(|i| {
                if i.consume_key(cs, Key::X) {
                    Some("~")
                } else if i.consume_key(ctrl, Key::B) {
                    Some("*")
                } else if picked && i.consume_key(ctrl, Key::I) {
                    Some("_")
                } else {
                    None
                }
            });
            if let Some(m) = mark {
                self.wrap_draft(ctx, &chat, m);
            }
        }
        // (egui's key matching ignores an extra Shift, so Ctrl+Shift+N is taken before Ctrl+N)
        let (new_group, new_chat, keys, archive, mute, unread, pin, info) = ctx.input_mut(|i| {
            (
                i.consume_key(cs, Key::N),
                i.consume_key(ctrl, Key::N),
                i.consume_key(ctrl, Key::Slash),
                i.consume_key(ctrl, Key::E),
                i.consume_key(cs, Key::M),
                i.consume_key(cs, Key::U),
                i.consume_key(cs, Key::P),
                i.consume_key(ctrl, Key::I),
            )
        });
        if new_chat {
            self.side = Side::NewChat;
            self.new_call = false;
            self.contact_q.clear();
        }
        if new_group {
            self.new_group();
        }
        if keys {
            self.keys_open = !self.keys_open;
        }
        let Some(id) = self.open.clone() else { return };
        let Some(c) = self.store.chats.get(&id) else { return };
        let name = self.store.chat_name(c);
        let (archived, muted, has_unread, pinned) = (c.archived, c.muted(now()), c.unread > 0 || c.marked_unread, c.pin_ts() > 0);
        if archive {
            actions.push(Action::Archive(id.clone(), !archived));
            self.notice(if archived { format!("{name} is back in your chats") } else { format!("{name} archived") });
        }
        if mute {
            actions.push(Action::Mute(id.clone(), if muted { 0 } else { -1 }));
            self.notice(if muted { format!("{name} unmuted") } else { format!("{name} muted") });
        }
        if unread {
            actions.push(if has_unread { Action::MarkRead(id.clone()) } else { Action::MarkUnread(id.clone()) });
        }
        if pin {
            actions.push(Action::Pin(id.clone(), !pinned));
            self.notice(if pinned { format!("{name} unpinned") } else { format!("{name} pinned") });
        }
        if info {
            actions.push(Action::Info(id));
        }
    }

    /// Marks a chat read without opening it.
    fn mark_chat_read(&mut self, id: String) {
        let Some(c) = self.store.chats.get(&id) else { return };
        let n = c.unread as usize;
        let msgs: Vec<&Msg> = c.messages.iter().rev().filter(|m| !m.from_me).take(n.clamp(1, 200)).collect();
        let v = read_refs(&self.store, &id, &msgs);
        let c = self.store.chats.get_mut(&id).unwrap();
        let (was_marked, last) = (c.marked_unread, last_ref(c));
        c.unread = 0;
        c.marked_unread = false;
        self.store.dirty = true;
        if let Some(conn) = &self.conn {
            if was_marked {
                conn.chat_act(id.clone(), ChatAct::MarkRead { read: true, last });
            }
            conn.mark_read(id, v);
        }
    }

    /// Sends read receipts for the open chat's unread messages.
    fn mark_open_read(&mut self) {
        let Some(id) = self.open.clone() else { return };
        let Some(c) = self.store.chats.get(&id) else { return };
        if c.unread == 0 && !c.marked_unread {
            return;
        }
        let n = c.unread.max(1) as usize;
        let msgs: Vec<&Msg> = c.messages.iter().rev().filter(|m| !m.from_me).take(n.min(200)).collect();
        let ids = read_refs(&self.store, &id, &msgs);
        let first = msgs.last().map(|m| m.id.clone());
        let c = self.store.chats.get_mut(&id).unwrap();
        let was_marked = c.marked_unread;
        let last = last_ref(c);
        if c.unread > 0 {
            if let Some(first) = first {
                self.unread_mark = Some((id.clone(), first.clone(), c.unread));
            }
        }
        c.unread = 0;
        c.marked_unread = false;
        self.store.dirty = true;
        if let Some(conn) = &self.conn {
            // read receipts don't clear "Mark as unread"; that mark is synced separately
            if was_marked {
                conn.chat_act(id.clone(), ChatAct::MarkRead { read: true, last });
            }
            if !ids.is_empty() {
                conn.mark_read(id, ids);
            }
        }
    }

    fn send_current(&mut self) {
        let Some(chat) = self.open.clone() else { return };
        let text = self.drafts.get(&chat).cloned().unwrap_or_default();
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        if let Some((ec, eid)) = self.editing.take() {
            if ec == chat {
                if let Some(conn) = &self.conn {
                    conn.edit(chat.clone(), eid.clone(), text.clone());
                }
                if let Some(c) = self.store.chats.get_mut(&chat) {
                    if let Some(i) = c.find(&eid) {
                        c.messages[i].text = text;
                        c.messages[i].edited = true;
                    }
                }
                self.drafts.remove(&chat);
                return;
            }
        }
        let id = match &self.conn {
            Some(c) => match c.new_id() {
                Some(id) => id,
                None => {
                    self.notice("Not connected yet.");
                    return;
                }
            },
            None => format!("DEMO{}", now()),
        };
        let from = self.reply_from.take();
        let quote = self.reply_to.take().filter(|(c, _)| *c == chat).and_then(|(_, qid)| {
            let src = from.clone().unwrap_or_else(|| chat.clone());
            let c = self.store.chats.get(&src)?;
            let m = &c.messages[c.find(&qid)?];
            let sender = if m.from_me { self.store.me.clone() } else { m.sender.clone() };
            let group = if src != chat { src.clone() } else { String::new() };
            Some((Quote { id: m.id.clone(), sender, text: m.preview(), chat: group }, m.from_me))
        });
        let link = self.draft_link(&text).and_then(|(_, l)| l);
        // "@Name" picked from the list goes out as "@number" plus the person's JID
        let (text, mentions) = self.resolve_mentions(&chat, text);
        let msg = Msg {
            id: id.clone(),
            from_me: true,
            ts: now(),
            text: text.clone(),
            link: link.clone(),
            mentions: mentions.clone(),
            quote: quote.as_ref().map(|q| q.0.clone()),
            status: if self.demo { Status::Read } else { Status::Pending },
            ..Default::default()
        };
        self.pending_sends.insert(id.clone());
        self.store.chat(&chat).upsert(msg);
        self.store.dirty = true;
        self.drafts.remove(&chat);
        self.stick_bottom = true;
        if let Some(conn) = &self.conn {
            conn.send_text(chat.clone(), id, text, quote, mentions, link, self.store.chats.get(&chat).map_or(0, |c| c.ephemeral));
            conn.typing(chat, false);
        }
        self.typing_sent = None;
    }

    /// Sends a plain text message to a chat that may not be open (a reply typed in a
    /// notification). The chat's draft stays as it was.
    fn send_text_to(&mut self, chat: String, text: String) {
        let id = match &self.conn {
            Some(c) => match c.new_id() {
                Some(id) => id,
                None => {
                    self.notice("Not connected yet, so the reply wasn't sent.");
                    return;
                }
            },
            None => format!("DEMO{}", now()),
        };
        let msg = Msg { id: id.clone(), from_me: true, ts: now(), text: text.clone(), status: if self.demo { Status::Read } else { Status::Pending }, ..Default::default() };
        self.pending_sends.insert(id.clone());
        self.store.chat(&chat).upsert(msg);
        self.store.dirty = true;
        if self.open.as_deref() == Some(chat.as_str()) {
            self.stick_bottom = true;
        }
        if let Some(conn) = &self.conn {
            let eph = self.store.chats.get(&chat).map_or(0, |c| c.ephemeral);
            conn.send_text(chat, id, text, None, vec![], None, eph);
        }
    }

    /// The first link in a draft and its preview (None while it loads); nothing when the
    /// preview was closed or the page has none.
    fn draft_link(&self, text: &str) -> Option<(String, Option<LinkPreview>)> {
        let url = links::first(text)?;
        if self.link_dismissed.contains(&url) {
            return None;
        }
        match self.link_fetched.lock().ok()?.get(&url) {
            Some(None) => None,
            Some(Some(l)) => Some((url, Some(l.clone()))),
            None => Some((url, None)),
        }
    }

    /// Fetches the preview of the link being typed, once it has stopped changing.
    fn fetch_draft_link(&mut self, ctx: &egui::Context, chat: &str) {
        if self.editing.is_some() {
            return;
        }
        let Some(url) = self.drafts.get(chat).and_then(|d| links::first(d)) else {
            self.link_typing = None;
            return;
        };
        if self.link_requested.contains(&url) || self.link_dismissed.contains(&url) {
            return;
        }
        match &self.link_typing {
            Some((u, since)) if *u == url => {
                if since.elapsed() >= Duration::from_millis(700) {
                    self.link_requested.insert(url.clone());
                    let cache = self.link_fetched.clone();
                    let ctx = ctx.clone();
                    std::thread::spawn(move || {
                        let r = links::fetch(&url);
                        if let Ok(mut c) = cache.lock() {
                            c.insert(url, r);
                        }
                        ctx.request_repaint();
                    });
                } else {
                    ctx.request_repaint_after(Duration::from_millis(750) - since.elapsed());
                }
            }
            _ => {
                self.link_typing = Some((url, Instant::now()));
                ctx.request_repaint_after(Duration::from_millis(750));
            }
        }
    }

    /// Whose online status to follow: the open chat and the 20 people you talk to most (the
    /// green dots in the list).
    fn presence_watch(&self) -> Vec<String> {
        let recent = self.store.sorted_ids().into_iter().filter(|j| (j.ends_with("@s.whatsapp.net") || j.ends_with("@lid")) && !self.store.is_me(j)).take(20);
        let mut out: Vec<String> = self.open.iter().cloned().chain(recent).collect();
        out.dedup();
        out
    }

    /// Sends files picked, pasted or dropped, the draft as the caption of the first one that
    /// can have one (audio can't: then it goes as a message of its own). `how`: view once (a
    /// single photo or video), or everything as files (Attach → Document).
    fn send_files(&mut self, chat: String, files: Vec<PathBuf>, how: SendAs) {
        let ok_once = files.len() == 1 && files.first().is_some_and(|f| once_kind(f).is_some());
        let how = if how == SendAs::Once && !ok_once { SendAs::Auto } else { how };
        let once = how == SendAs::Once;
        let doc = how == SendAs::Document;
        let cap_at = files.iter().position(|f| doc || !media::sends_as_audio(f));
        if cap_at.is_none() && chat != STATUS {
            let caption = self.drafts.remove(&chat).unwrap_or_default().trim().to_string();
            if !caption.is_empty() {
                self.send_text_to(chat.clone(), caption);
            }
        }
        let cap_at = cap_at.unwrap_or(usize::MAX);
        if self.demo {
            // nothing goes out; the messages show as if sent, to try things with
            let caption = self.drafts.remove(&chat).unwrap_or_default().trim().to_string();
            for (i, f) in files.into_iter().enumerate() {
                let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let kind = if doc {
                    Kind::Document
                } else if media::sends_as_audio(&f) {
                    Kind::Audio
                } else {
                    once_kind(&f).unwrap_or(Kind::Document)
                };
                let msg = Msg {
                    id: format!("DEMOFILE{}{i}", now()),
                    from_me: true,
                    ts: now(),
                    kind,
                    text: if i == cap_at { caption.clone() } else { String::new() },
                    status: Status::Delivered,
                    media: (!once).then(|| crate::store::Media { file_name: name, local: Some(f.clone()), ..Default::default() }),
                    once,
                    ..Default::default()
                };
                self.store.chat(&chat).upsert(msg);
            }
            self.stick_bottom = true;
            return;
        }
        let Some(conn) = &self.conn else {
            self.notice("Sending files needs a connection.");
            return;
        };
        if chat == STATUS {
            conn.set_status_contacts(self.status_contacts());
        }
        let caption = self.drafts.remove(&chat).unwrap_or_default().trim().to_string();
        for (i, f) in files.into_iter().enumerate() {
            let Some(id) = conn.new_id() else { return };
            let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            // placeholder until the upload finishes and the real message replaces it (a view-once
            // one already looks the part: there's nothing of it to show anyway)
            let msg = Msg {
                id: id.clone(),
                from_me: true,
                ts: now(),
                kind: if once { once_kind(&f).unwrap_or(Kind::Image) } else { Kind::Document },
                text: if i == cap_at { caption.clone() } else { String::new() },
                status: Status::Pending,
                media: (!once).then(|| crate::store::Media { file_name: name, ..Default::default() }),
                once,
                ..Default::default()
            };
            self.pending_sends.insert(id.clone());
            if once {
                self.once_files.insert(id.clone(), f.clone());
            }
            self.store.chat(&chat).upsert(msg);
            conn.send_file(chat.clone(), id, f, if i == cap_at { caption.clone() } else { String::new() }, self.store.chats.get(&chat).map_or(0, |c| c.ephemeral), how);
        }
        self.stick_bottom = true;
        self.store.dirty = true;
    }

    fn run(&mut self, ctx: &egui::Context, a: Action) {
        let chat = self.open.clone().unwrap_or_default();
        match a {
            Action::Open(id) => {
                if self.side == Side::NewChat {
                    self.side = Side::Chats;
                }
                self.open_chat(id)
            }
            Action::Reply(c, id) => {
                self.reply_to = Some((c, id));
                self.reply_from = None;
                self.editing = None;
                self.focus_composer = true;
            }
            Action::ReplyPrivately(group, id) => {
                let Some(m) = self.store.chats.get(&group).and_then(|ch| ch.find(&id).map(|i| &ch.messages[i])) else { return };
                let who = self.store.canon(&m.sender);
                if who.is_empty() || self.store.is_me(&who) {
                    return;
                }
                self.run(ctx, Action::Open(who.clone()));
                self.reply_to = Some((who, id));
                self.reply_from = Some(group);
                self.editing = None;
                self.focus_composer = true;
            }
            Action::Favorite(c, on) => {
                let had = self.store.favorites.contains(&c);
                if on != had {
                    if on {
                        self.store.favorites.push(c.clone());
                    } else {
                        self.store.favorites.retain(|f| *f != c);
                    }
                    self.store.dirty = true;
                    if let Some(conn) = &self.conn {
                        conn.set_favorites(self.store.favorites.clone());
                    }
                    self.notice(if on { "Added to favourites" } else { "Removed from favourites" });
                }
            }
            Action::Call(c, video) => self.start_call(c, video),
            Action::ViewPhoto(j) => {
                self.photo = Some((j, Instant::now()));
                self.photo_tex = None;
            }
            Action::ChangePhoto(target) => {
                let (owner, slot, ctx) = (crate::sys::own_window(), self.photo_pick.clone(), ctx.clone());
                std::thread::spawn(move || {
                    // tests name the file instead of picking it
                    let path = std::env::var_os("UI_TEST_PHOTO").map(PathBuf::from).or_else(|| crate::sys::pick_photo(owner));
                    let Some(path) = path else { return };
                    let r = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| media::square_jpeg(&b, 640));
                    *slot.lock().unwrap() = Some((target, r));
                    ctx.request_repaint();
                });
            }
            Action::RemovePhoto(target) => match &self.conn {
                Some(c) => c.set_picture(target, None),
                None => self.handle(ctx, Net::Picture { target, result: Ok(None) }),
            },
            Action::AskClear(c) => {
                self.dialog = Some(Dialog::Clear { chat: c, keep_starred: true });
            }
            Action::React(c, id, emoji) => {
                let Some(ch) = self.store.chats.get_mut(&c) else { return };
                let Some(i) = ch.find(&id) else { return };
                let m = &mut ch.messages[i];
                let had = m.reactions.iter().any(|(w, e)| w == "me" && *e == emoji);
                m.reactions.retain(|(w, _)| w != "me");
                let emoji = if had { String::new() } else { emoji };
                if !emoji.is_empty() {
                    m.reactions.push(("me".into(), emoji.clone()));
                }
                let (from_me, sender) = (m.from_me, m.sender.clone());
                self.store.dirty = true;
                self.note_reaction(&c, &id, "me", &emoji, true);
                if let Some(conn) = &self.conn {
                    conn.react(c, id, sender, from_me, emoji);
                }
            }
            Action::Copy(t) => ctx.copy_text(t),
            Action::Edit(c, id) => {
                if let Some(ch) = self.store.chats.get(&c) {
                    if let Some(i) = ch.find(&id) {
                        self.drafts.insert(c.clone(), ch.messages[i].text.clone());
                        self.editing = Some((c, id));
                        self.reply_to = None;
                        self.focus_composer = true;
                    }
                }
            }
            Action::Delete(c, id) => {
                let Some(ch) = self.store.chats.get_mut(&c) else { return };
                let Some(i) = ch.find(&id) else { return };
                let m = &mut ch.messages[i];
                let (from_me, sender) = (m.from_me, m.sender.clone());
                m.revoked = true;
                m.text.clear();
                m.media = None;
                self.store.dirty = true;
                if let Some(conn) = &self.conn {
                    conn.revoke(c, id, sender, from_me);
                }
            }
            Action::AskDelete(chat, ids, everyone) => {
                if !ids.is_empty() {
                    self.dialog = Some(Dialog::Delete { chat, ids, everyone });
                }
            }
            Action::DeleteForMe(c, id) => {
                let Some(ch) = self.store.chats.get_mut(&c) else { return };
                let Some(i) = ch.find(&id) else { return };
                let m = &ch.messages[i];
                // system lines are made here, so there's nothing to delete on the phone
                let act = (m.kind != Kind::System).then(|| ChatAct::DeleteForMe { id: id.clone(), sender: m.sender.clone(), from_me: m.from_me, ts: m.ts });
                ch.delete_for_me(&id);
                self.store.dirty = true;
                if let (Some(conn), Some(act)) = (&self.conn, act) {
                    conn.chat_act(c, act);
                }
            }
            Action::Download(c, id, to_viewer) => {
                let Some(ch) = self.store.chats.get(&c) else { return };
                let Some(i) = ch.find(&id) else { return };
                let m = &ch.messages[i];
                let Some(md) = &m.media else { return };
                if let (Some(p), false) = (&md.local, to_viewer) {
                    if p.exists() {
                        if !media::open_file(p) {
                            self.notice(PROGRAM_NOTICE);
                        }
                        return;
                    }
                }
                let name = if md.file_name.is_empty() {
                    let ext = match m.kind {
                        Kind::Image => "jpg",
                        Kind::Sticker => "webp",
                        _ => "bin",
                    };
                    format!("WhatsApp {} {}.{ext}", match m.kind { Kind::Sticker => "Sticker", _ => "Image" }, Local::now().format("%Y-%m-%d at %H.%M.%S"))
                } else {
                    md.file_name.clone()
                };
                if md.proto.is_empty() {
                    return;
                }
                match &self.conn {
                    Some(conn) => {
                        conn.download(c, id, md.proto.clone(), name, to_viewer);
                        if !to_viewer {
                            self.notice("Downloading…");
                        }
                    }
                    None => self.notice("Downloading needs a connection."),
                }
            }
            Action::OpenFile(p) => {
                if !media::open_file(&p) {
                    self.notice(PROGRAM_NOTICE);
                }
            }
            Action::View(c, id) => {
                let Some(m) = self.store.chats.get(&c).and_then(|ch| ch.find(&id).map(|i| ch.messages[i].clone())) else { return };
                let Some(md) = m.media else { return };
                // a voice message playing would talk over the video
                self.player = None;
                self.viewer = Some(Viewer::new(c.clone(), id.clone(), m.kind, md.file_name.clone()));
                if m.kind == Kind::Sticker {
                    self.show_sticker(ctx, &md.hash);
                    return;
                }
                let cache = media::cache_file(&format!("{c}/{id}"), &md.file_name, m.kind);
                let here = md.local.clone().filter(|p| p.exists()).or_else(|| cache.exists().then_some(cache));
                if let Some(path) = here {
                    self.show_file(ctx, path);
                } else if let (Some(conn), false) = (&self.conn, md.proto.is_empty()) {
                    conn.download(c, id, md.proto, md.file_name, true);
                } else if let Some(v) = self.viewer.as_mut() {
                    v.error = Some(if self.conn.is_none() { "This loads from WhatsApp's servers; it needs a connection." } else { "This hasn't finished sending yet." }.into());
                }
            }
            Action::Save(c, id) => {
                let Some(m) = self.store.chats.get(&c).and_then(|ch| ch.find(&id).map(|i| ch.messages[i].clone())) else { return };
                let Some(md) = m.media else { return };
                let cache = media::cache_file(&format!("{c}/{id}"), &md.file_name, m.kind);
                let sticker = (m.kind == Kind::Sticker && !md.hash.is_empty()).then(|| media::sticker_path(&md.hash));
                let here = [md.local.clone(), Some(cache), sticker].into_iter().flatten().find(|p| p.exists());
                match here {
                    Some(src) => {
                        let name = if md.file_name.is_empty() {
                            let ext = src.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
                            let what = match m.kind {
                                Kind::Sticker => "Sticker",
                                Kind::Image => "Image",
                                Kind::Video | Kind::Gif => "Video",
                                Kind::Voice | Kind::Audio => "Audio",
                                _ => "File",
                            };
                            format!("WhatsApp {what} {}.{ext}", Local::now().format("%Y-%m-%d at %H.%M.%S"))
                        } else {
                            md.file_name.clone()
                        };
                        let dest = media::unique_download_path(&name);
                        match std::fs::copy(&src, &dest) {
                            Ok(_) => {
                                if !m.from_me {
                                    media::mark_from_internet(&dest);
                                }
                                self.notice(format!("Saved to {}", dest.display()));
                            }
                            Err(e) => self.notice(format!("Couldn't save: {e}")),
                        }
                    }
                    None => {
                        self.save_only.insert(id.clone());
                        self.run(ctx, Action::Download(c, id, false));
                    }
                }
            }
            Action::CopyImage(c, id) => {
                let Some(m) = self.store.chats.get(&c).and_then(|ch| ch.find(&id).map(|i| ch.messages[i].clone())) else { return };
                let Some(md) = m.media else { return };
                if m.kind == Kind::Sticker {
                    let file = media::sticker_path(&md.hash);
                    match crate::demo::sticker_image(&md.hash).filter(|_| self.demo) {
                        Some(img) => self.copy_picture(Picture::Pixels(img)),
                        None if file.exists() => self.copy_picture(Picture::File(file)),
                        None => self.notice("This sticker is still downloading."),
                    }
                    return;
                }
                let key = format!("{c}/{id}");
                let cache = media::cache_file(&key, &md.file_name, m.kind);
                let here = md.local.clone().filter(|p| p.exists()).or_else(|| cache.exists().then_some(cache));
                if let Some(path) = here {
                    self.copy_picture(Picture::File(path));
                } else if let (Some(conn), false) = (&self.conn, md.proto.is_empty()) {
                    // fetched first (unless the viewer is fetching it already), then copied
                    let fetching = self.viewer.as_ref().is_some_and(|v| v.chat == c && v.id == id && v.path.is_none() && v.error.is_none());
                    if !fetching {
                        conn.download(c, id, md.proto, md.file_name, true);
                    }
                    self.copy_pending.insert(key);
                    self.notice("Getting the image…");
                } else {
                    self.notice(if self.conn.is_none() { "This image loads from WhatsApp's servers; copying it needs a connection." } else { "This hasn't finished sending yet." });
                }
            }
            Action::CopyPhoto(jid) => {
                let path = avatar_path(&jid);
                if path.exists() {
                    self.copy_picture(Picture::File(path));
                } else {
                    self.notice("There's no profile photo to copy.");
                }
            }
            Action::JumpTo(id) => {
                if let Some(ch) = self.store.chats.get(&chat) {
                    if let Some(i) = ch.find(&id) {
                        let need = ch.messages.len() - i;
                        self.shown = self.shown.max(need + 10);
                        self.highlight = Some((id.clone(), Instant::now()));
                        self.jump = Some(id);
                        self.stick_bottom = false;
                    }
                }
            }
            Action::Pin(c, on) => {
                if let Some(ch) = self.store.chats.get_mut(&c) {
                    ch.pin_order = 0;
                    if on {
                        ch.local_pin = now();
                    } else {
                        ch.local_pin = 0;
                        if ch.pinned > 0 {
                            ch.pinned = 0;
                            if let Some(conn) = &self.conn {
                                conn.unpin(c.clone());
                            }
                        }
                    }
                    self.store.dirty = true;
                }
            }
            Action::Hide(c, on) => {
                if let Some(ch) = self.store.chats.get_mut(&c) {
                    ch.hidden = on;
                    self.store.dirty = true;
                }
                if on && self.open.as_deref() == Some(c.as_str()) && !self.hidden_view {
                    self.open = None;
                }
                self.notice(if on { "Chat hidden. Find it in ⋯ → Hidden chats." } else { "Chat is back in the list." });
            }
            Action::MarkRead(c) => self.mark_chat_read(c),
            Action::Card(c, id, label, act) => {
                use crate::store::CardAct as A;
                match act {
                    A::Open(url) => links::open(&url),
                    A::Chat(j) => {
                        let j = self.store.canon(&j);
                        self.run(ctx, Action::Open(j));
                    }
                    A::Copy(t) => {
                        ctx.copy_text(t);
                        self.notice("Copied");
                    }
                    A::Reply => {
                        // ready to send, rather than sent by a stray click
                        self.drafts.insert(c.clone(), label);
                        self.run(ctx, Action::Reply(c, id));
                    }
                    A::Join { group, code, expires } => {
                        let Some(m) = self.store.chats.get(&c).and_then(|ch| ch.find(&id).map(|i| &ch.messages[i])) else { return };
                        if m.from_me {
                            self.notice("That's an invitation you sent.");
                        } else if expires > 0 && expires < now() {
                            self.notice("That invitation has expired.");
                        } else if self.store.chats.get(&group).is_some_and(|g| !g.messages.is_empty()) {
                            self.run(ctx, Action::Open(group));
                        } else {
                            let admin = [&m.via, &m.sender].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_else(|| c.clone());
                            let name = m.cards.first().map_or("this group", |k| k.title.as_str());
                            let text = format!("Join \"{name}\"? Its members will see your name and number.");
                            self.run(ctx, Action::Ask(group, text, "Join group".into(), ChatAct::Join { code, expires, admin }));
                        }
                    }
                }
            }
            Action::PinMsg(c, id, on) => {
                let Some(ch) = self.store.chats.get_mut(&c) else { return };
                let Some(i) = ch.find(&id) else { return };
                let act = ChatAct::PinMsg { id: id.clone(), sender: ch.messages[i].sender.clone(), from_me: ch.messages[i].from_me, on };
                ch.pin(crate::store::PinnedMsg { id, ts: now(), until: if on { now() + 7 * 86400 } else { 0 } });
                self.store.dirty = true;
                if let Some(conn) = &self.conn {
                    conn.chat_act(c, act);
                }
            }
            Action::MarkUnread(c) => {
                if let Some(ch) = self.store.chats.get_mut(&c) {
                    ch.marked_unread = true;
                    self.store.dirty = true;
                    if let Some(conn) = &self.conn {
                        conn.chat_act(c.clone(), ChatAct::MarkRead { read: false, last: last_ref(ch) });
                    }
                }
                if self.open.as_deref() == Some(c.as_str()) {
                    self.open = None;
                }
            }
            Action::Retry(c, id) => {
                let Some(conn) = &self.conn else { return };
                let Some(ch) = self.store.chats.get(&c) else { return };
                let Some(i) = ch.find(&id) else { return };
                let m = ch.messages[i].clone();
                let ephemeral = ch.ephemeral;
                let md = m.media.clone().unwrap_or_default();
                // the same message id: nothing of it reached WhatsApp, or it's ignored as a repeat
                match m.kind {
                    Kind::Sticker if media::sticker_path(&md.hash).exists() => conn.send_sticker(c.clone(), id.clone(), md.hash.clone(), ephemeral),
                    Kind::Text => {
                        let quote = m.quote.clone().map(|q| {
                            let mine = self.store.is_me(&self.store.canon(&q.sender));
                            (q, mine)
                        });
                        conn.send_text(c.clone(), id.clone(), m.text.clone(), quote, m.mentions.clone(), m.link.clone(), ephemeral);
                    }
                    _ if m.once && self.once_files.get(&id).is_some_and(|p| p.exists()) => {
                        conn.send_file(c.clone(), id.clone(), self.once_files[&id].clone(), m.text.clone(), ephemeral, SendAs::Once);
                    }
                    _ if md.local.as_ref().is_some_and(|p| p.exists()) && m.kind != Kind::Voice && !m.once => {
                        let how = if m.kind == Kind::Document { SendAs::Document } else { SendAs::Auto };
                        conn.send_file(c.clone(), id.clone(), md.local.clone().unwrap(), m.text.clone(), ephemeral, how);
                    }
                    _ => {
                        self.notice("This message can't be sent again from here. Send it again from the start.");
                        return;
                    }
                }
                self.pending_sends.insert(id.clone());
                if let Some(m) = self.store.chats.get_mut(&c).and_then(|ch| ch.find(&id).map(|i| &mut ch.messages[i])) {
                    m.status = Status::Pending;
                }
                self.store.dirty = true;
            }
            Action::SendSticker(c, hash) => {
                if self.demo {
                    // shown as sent, to try things with
                    let media = Some(crate::store::Media { hash, w: 512, h: 512, ..Default::default() });
                    let msg = Msg { id: format!("DEMOSTK{}", now()), from_me: true, ts: now(), kind: Kind::Sticker, status: Status::Delivered, media, ..Default::default() };
                    self.store.chat(&c).upsert(msg);
                    self.stick_bottom = true;
                    self.sticker_list = None;
                    return;
                }
                let Some(conn) = &self.conn else { return };
                if !media::sticker_path(&hash).exists() {
                    self.notice("This sticker is still downloading.");
                    return;
                }
                let Some(id) = conn.new_id() else {
                    self.notice("Sending stickers needs a connection.");
                    return;
                };
                conn.send_sticker(c.clone(), id.clone(), hash.clone(), self.store.chats.get(&c).map_or(0, |c| c.ephemeral));
                let msg = Msg {
                    id: id.clone(),
                    from_me: true,
                    ts: now(),
                    kind: Kind::Sticker,
                    status: Status::Pending,
                    media: Some(crate::store::Media { hash, w: 512, h: 512, ..Default::default() }),
                    ..Default::default()
                };
                self.pending_sends.insert(id);
                self.store.chat(&c).upsert(msg);
                self.store.dirty = true;
                self.stick_bottom = true;
                self.sticker_list = None;
            }
            Action::Play(c, id) => match &self.player {
                Some(p) if p.is(&c, &id) && !p.finished() => p.toggle(),
                _ => self.play(c, id, 0.0),
            },
            Action::Seek(c, id, f) => match &self.player {
                Some(p) if p.is(&c, &id) && !p.finished() => p.seek(f),
                _ => self.play(c, id, f),
            },
            Action::Vote(c, id, i) => self.vote(c, id, i),
            Action::Archive(c, on) => {
                // archived chats can't stay pinned, as in WhatsApp
                if on && self.store.chats.get(&c).is_some_and(|ch| ch.pin_ts() > 0) {
                    self.run(ctx, Action::Pin(c.clone(), false));
                }
                if let Some(ch) = self.store.chats.get_mut(&c) {
                    ch.archived = on;
                    self.store.dirty = true;
                }
                if let Some(conn) = &self.conn {
                    conn.chat_act(c.clone(), ChatAct::Archive(on));
                }
                if on && self.open.as_deref() == Some(c.as_str()) && !self.archived_view {
                    self.open = None;
                }
                self.notice(if on { "Chat archived" } else { "Chat unarchived" });
            }
            Action::Mute(c, until) => {
                if let Some(ch) = self.store.chats.get_mut(&c) {
                    ch.muted_until = until;
                    self.store.dirty = true;
                }
                if let Some(conn) = &self.conn {
                    conn.chat_act(c, ChatAct::Mute(until));
                }
            }
            Action::ChatSound(c, key) => {
                match &key {
                    Some(k) => {
                        self.settings.chat_sounds.insert(c.clone(), k.clone());
                    }
                    None => {
                        self.settings.chat_sounds.remove(&c);
                    }
                }
                self.settings.save();
                self.prune_sounds();
                play_sound_key(self.chat_sound_key(&c));
            }
            Action::PickChatSound(c) => self.pick_sound(ctx, Some(c)),
            Action::Star(c, id) => {
                let Some(ch) = self.store.chats.get_mut(&c) else { return };
                let Some(i) = ch.find(&id) else { return };
                let m = &mut ch.messages[i];
                m.starred = !m.starred;
                let act = ChatAct::Star { id: id.clone(), sender: m.sender.clone(), from_me: m.from_me, on: m.starred };
                self.store.dirty = true;
                if let Some(conn) = &self.conn {
                    conn.chat_act(c, act);
                }
            }
            Action::Forward(c, id) => self.run(ctx, Action::ForwardMany(vec![(c, id)])),
            Action::ForwardMany(msgs) => {
                if self.forward_payload(&msgs).is_empty() {
                    self.notice(if msgs.len() == 1 { "That message can't be forwarded." } else { "These messages can't be forwarded." });
                    return;
                }
                let (items, recent) = self.chat_choices();
                self.dialog = Some(Dialog::Pick(Picker::new(Pick::Forward(msgs), items, recent)));
            }
            Action::StarMany(c, ids, on) => {
                let Some(ch) = self.store.chats.get_mut(&c) else { return };
                let mut acts = vec![];
                for id in &ids {
                    let Some(i) = ch.find(id) else { continue };
                    let m = &mut ch.messages[i];
                    if m.starred != on && !m.revoked && m.kind != Kind::System && !(on && m.once) {
                        m.starred = on;
                        acts.push(ChatAct::Star { id: id.clone(), sender: m.sender.clone(), from_me: m.from_me, on });
                    }
                }
                self.store.dirty = true;
                if let Some(conn) = &self.conn {
                    for act in acts {
                        conn.chat_act(c.clone(), act);
                    }
                }
            }
            Action::Select(c, id) => {
                self.select = Some(Selection { chat: c, ids: vec![id.clone()], anchor: Some(id) });
                self.reply_to = None;
            }
            Action::MovePin(c, up) => {
                let pinned: Vec<String> = self.visible_chats().into_iter().filter(|id| self.store.chats[id].pin_ts() > 0).collect();
                let Some(i) = pinned.iter().position(|x| *x == c) else { return };
                let j = if up { i.checked_sub(1) } else { Some(i + 1).filter(|&j| j < pinned.len()) };
                let Some(j) = j else { return };
                let (a, b) = (self.store.chats[&pinned[i]].pin_ts(), self.store.chats[&pinned[j]].pin_ts());
                // equal keys can't be swapped apart: nudge
                let (a, b) = if a == b { if up { (a + 1, b) } else { (a, b + 1) } } else { (a, b) };
                self.store.chat(&pinned[i]).pin_order = b;
                self.store.chat(&pinned[j]).pin_order = a;
                self.store.dirty = true;
            }
            Action::MsgInfo(c, id) => {
                if self.open.as_deref() != Some(c.as_str()) {
                    self.open_chat(c);
                }
                self.msg_info = Some(id);
                self.info_media = None;
                self.info_open = true;
            }
            Action::Info(c) => {
                // (from Message info, the header shows the contact or group info instead)
                let was_msg_info = self.msg_info.take().is_some();
                if self.info_open && !was_msg_info && self.open.as_deref() == Some(c.as_str()) {
                    self.info_open = false;
                } else {
                    if self.open.as_deref() != Some(c.as_str()) {
                        self.open_chat(c.clone());
                    }
                    self.info_open = true;
                    self.load_info(&c);
                }
            }
            Action::Ask(c, text, button, act) => {
                self.dialog = Some(Dialog::Confirm { text, button, chat: c, act });
            }
            Action::Act(c, act) => {
                match &act {
                    ChatAct::Ephemeral(s) => {
                        self.store.chat(&c).ephemeral = *s;
                        if let Some(i) = self.infos.get_mut(&c) {
                            i.ephemeral = Some(*s);
                        }
                    }
                    ChatAct::Block(b) => {
                        if let Some(i) = self.infos.get_mut(&c) {
                            i.blocked = *b;
                        }
                    }
                    ChatAct::Leave => {
                        self.notice("You left the group");
                    }
                    ChatAct::Subject(t) => {
                        self.store.chat(&c).name = t.trim().to_string();
                    }
                    ChatAct::Description(t) => {
                        if let Some(i) = self.infos.get_mut(&c) {
                            i.description = t.trim().to_string();
                        }
                    }
                    ChatAct::Admin(w, on) => {
                        if let Some(i) = self.infos.get_mut(&c) {
                            for m in i.members.iter_mut().filter(|(m, _)| m == w) {
                                m.1 = *on;
                            }
                        }
                    }
                    ChatAct::Remove(w) => {
                        if let Some(i) = self.infos.get_mut(&c) {
                            i.members.retain(|(m, _)| m != w);
                        }
                    }
                    ChatAct::Add(v) => {
                        if let Some(i) = self.infos.get_mut(&c) {
                            i.members.extend(v.iter().map(|m| (m.clone(), false)));
                        }
                    }
                    ChatAct::Clear { keep_starred, last } => {
                        let upto = last.as_ref().map_or_else(now, |l| l.3);
                        self.store.chat(&c).clear(upto, *keep_starred);
                        self.notice("Chat cleared");
                    }
                    ChatAct::Delete { last } => {
                        let upto = last.as_ref().map_or_else(now, |l| l.3);
                        self.store.chat(&c).delete(upto);
                        self.drafts.remove(&c);
                        self.store.favorites.retain(|f| *f != c);
                        if self.open.as_deref() == Some(c.as_str()) {
                            self.open = None;
                            self.info_open = false;
                        }
                        self.notice("Chat deleted");
                    }
                    _ => {}
                }
                self.store.dirty = true;
                match &self.conn {
                    Some(conn) => conn.chat_act(c, act),
                    None => self.notice("Demo mode: only changed here."),
                }
            }
            Action::Speed => {
                self.speed = match self.speed {
                    s if s < 1.25 => 1.5,
                    s if s < 1.75 => 2.0,
                    _ => 1.0,
                };
                if let Some(p) = &self.player {
                    p.set_speed(self.speed);
                }
            }
            Action::FavSticker(hash, proto, on) => {
                if self.store.set_favorite(&hash, proto, now(), on) {
                    self.sticker_list = None;
                    self.notice(if on { "Added to favorite stickers." } else { "Removed from favorite stickers." });
                }
            }
        }
    }

    /// A sticker from the local cache; downloads it first when needed.
    /// The real photo for an image bubble, once it's downloaded; None shows the embedded
    /// thumbnail meanwhile. Photos we sent are made from the file on this PC.
    fn preview_tex(&mut self, ctx: &egui::Context, chat: &str, m: &Msg) -> Option<TextureHandle> {
        let md = m.media.as_ref()?;
        let key = format!("{chat}/{}", m.id);
        let pass = ctx.cumulative_pass_nr();
        if let Some((t, seen)) = self.previews.get_mut(&key) {
            *seen = pass;
            return t.clone();
        }
        let path = media::preview_path(&key);
        if path.exists() {
            if self.preview_loads.0 != pass {
                self.preview_loads = (pass, 0);
            }
            if self.preview_loads.1 >= 2 {
                ctx.request_repaint();
                return None;
            }
            self.preview_loads.1 += 1;
            // decoded at the size it shows (bubbles are at most 360 points), so it scales down well
            let max = (360.0 * ctx.pixels_per_point()).ceil() as u32;
            let t = std::fs::read(&path).ok().and_then(|b| media::decode(&b, max)).map(|img| self.ctx_load(&format!("pv-{key}"), img));
            self.previews.insert(key, (t.clone(), pass));
            return t;
        }
        if self.demo || !self.preview_fetching.insert(key.clone()) {
            return None;
        }
        let video = matches!(m.kind, Kind::Video | Kind::Gif);
        let cached = video.then(|| media::cache_file(&key, &md.file_name, m.kind));
        if let Some(local) = md.local.clone().or(cached.clone()).filter(|p| p.exists()) {
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let ok = if video { media::save_video_preview(&key, &local) } else { std::fs::read(&local).is_ok_and(|b| media::save_preview(&key, &b)) };
                if ok {
                    ctx.request_repaint();
                }
            });
        } else if video && md.size > AUTO_VIDEO {
            // a big one waits for a click
        } else if let (Some(conn), true) = (&self.conn, self.connected && !md.proto.is_empty()) {
            conn.fetch_preview(key, md.proto.clone(), cached);
        } else {
            // not connected yet: try again later
            self.preview_fetching.remove(&key);
        }
        None
    }

    /// Puts a picture on the clipboard on a worker thread (a big photo takes a moment to
    /// decode and encode); a notice says when it's there.
    fn copy_picture(&self, pic: Picture) {
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let r = match pic {
                Picture::File(p) => media::copy_image_file(&p),
                Picture::Pixels(img) => media::copy_color_image(&img),
            };
            let _ = tx.send(Net::ImageCopied(r));
            wake();
        });
    }

    /// Shows a file that's now on this PC in the viewer: a photo, a video or GIF, a PDF or
    /// text file. Anything else opens in its own app (straight from the media cache).
    fn show_file(&mut self, ctx: &egui::Context, path: PathBuf) {
        let Some(v) = self.viewer.as_mut() else { return };
        v.path = Some(path.clone());
        let video = matches!(v.kind, Kind::Video | Kind::Gif) || (v.kind == Kind::Document && media::is_video_name(&v.name));
        if v.kind == Kind::Image {
            match std::fs::read(&path).ok().and_then(|b| media::decode(&b, 2400)) {
                Some(img) => v.tex = Some(ctx.load_texture(format!("view-{}", v.id), img, TextureOptions::LINEAR)),
                None => v.error = Some("Couldn't load this photo.".into()),
            }
        } else if video {
            let gif = v.kind == Kind::Gif;
            match crate::video::Video::open(&path, gif) {
                Ok(vid) => {
                    v.video = Some(vid);
                    if !gif {
                        // the sound, decoded alongside; the picture starts without waiting for it
                        let (tx, wake, id) = (self.tx.clone(), self.wake.clone(), v.id.clone());
                        std::thread::spawn(move || {
                            let Ok(pcm) = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| crate::audio::decode(&b)) else { return };
                            let _ = tx.send(Net::VideoAudio { id, pcm: crate::audio::mono(pcm) });
                            wake();
                        });
                    }
                }
                Err(e) => v.error = Some(e),
            }
        } else if v.kind == Kind::Document && crate::docview::can_show(&v.name) {
            match crate::docview::open(&path, &v.name) {
                Ok(d) => v.doc = Some(d),
                Err(e) => v.error = Some(e),
            }
        } else {
            self.viewer = None;
            if !media::open_file(&path) {
                self.notice(PROGRAM_NOTICE);
            }
        }
    }

    /// A sticker, big; an animated one plays on a loop.
    fn show_sticker(&mut self, ctx: &egui::Context, hash: &str) {
        let Some(v) = self.viewer.as_mut() else { return };
        if self.demo {
            v.tex = crate::demo::sticker_image(hash).map(|img| ctx.load_texture(format!("view-stk-{hash}"), img, TextureOptions::LINEAR));
        } else if let Ok(b) = std::fs::read(media::sticker_path(hash)) {
            v.path = Some(media::sticker_path(hash));
            let frames = media::webp_animated(&b).then(|| media::decode_frames(&b, 512, 400)).flatten();
            match frames {
                Some(f) => {
                    let texs = f.into_iter().enumerate().map(|(i, (img, ms))| (ctx.load_texture(format!("view-stk-{hash}-{i}"), img, TextureOptions::LINEAR), ms)).collect();
                    v.anim = Some((texs, Instant::now()));
                }
                None => v.tex = media::decode(&b, 512).map(|img| ctx.load_texture(format!("view-stk-{hash}"), img, TextureOptions::LINEAR)),
            }
        }
        if v.tex.is_none() && v.anim.is_none() {
            v.error = Some("This sticker is still downloading.".into());
        }
    }

    fn sticker_tex(&mut self, hash: &str, proto: &[u8]) -> Option<TextureHandle> {
        let key = format!("stk/{hash}");
        if let Some(t) = self.thumbs.get(&key) {
            return t.clone();
        }
        // (the demo's own stickers are drawn; one made here is a file like any other)
        if let Some(img) = crate::demo::sticker_image(hash).filter(|_| self.demo) {
            let t = Some(self.ctx_load(&key, img));
            self.thumbs.insert(key, t.clone());
            return t;
        }
        if let Ok(b) = std::fs::read(media::sticker_path(hash)) {
            let t = media::decode(&b, 160).map(|img| self.ctx_load(&key, img));
            self.thumbs.insert(key, t.clone());
            return t;
        }
        if self.connected && self.conn.is_some() && self.sticker_fetching.insert(hash.to_string()) {
            let sources = self.sticker_sources(hash, proto);
            if let Some(c) = &self.conn {
                c.fetch_sticker(hash.to_string(), sources);
            }
        }
        None
    }

    /// Every known copy of a sticker: the given one, then the messages it was sent in
    /// (newest first; their message lets the phone re-upload an expired sticker). Favorites
    /// synced from the phone often have no download link at all, so these matter.
    fn sticker_sources(&mut self, hash: &str, proto: &[u8]) -> Vec<crate::net::StickerSource> {
        let stale = self.sticker_index.as_ref().is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(30));
        if stale {
            let mut idx: HashMap<String, Vec<(i64, String, usize)>> = HashMap::new();
            for (cid, c) in &self.store.chats {
                for (i, m) in c.messages.iter().enumerate().filter(|(_, m)| m.kind == Kind::Sticker) {
                    if let Some(md) = m.media.as_ref().filter(|md| !md.hash.is_empty()) {
                        idx.entry(md.hash.clone()).or_default().push((m.ts, cid.clone(), i));
                    }
                }
            }
            self.sticker_index = Some((Instant::now(), idx));
        }
        let mut out = vec![];
        if let Some(p) = self.sticker_fresh.get(hash).filter(|p| p.as_slice() != proto) {
            out.push(crate::net::StickerSource { proto: p.clone(), origin: None });
        }
        if !proto.is_empty() {
            out.push(crate::net::StickerSource { proto: proto.to_vec(), origin: None });
        }
        if let Some(mut hits) = self.sticker_index.as_ref().and_then(|(_, i)| i.get(hash)).cloned() {
            hits.sort_by(|a, b| b.0.cmp(&a.0));
            for (_, cid, i) in hits.into_iter().take(4) {
                let Some(m) = self.store.chats.get(&cid).and_then(|c| c.messages.get(i)) else { continue };
                let Some(md) = m.media.as_ref().filter(|md| md.hash == hash && !md.proto.is_empty()) else { continue };
                out.push(crate::net::StickerSource { proto: md.proto.clone(), origin: Some((cid.clone(), m.id.clone(), m.sender.clone(), m.from_me)) });
            }
        }
        out
    }

    fn build_sticker_list(&self) -> Vec<(&'static str, Vec<StickerRef>)> {
        let favs: Vec<StickerRef> = self.store.stickers.iter().map(|f| StickerRef { hash: f.hash.clone(), proto: f.proto.clone(), fav: true }).collect();
        let is_fav = |h: &str| favs.iter().any(|f| f.hash == h);
        let (mut sent, mut got) = (vec![], vec![]);
        for c in self.store.chats.values().filter(|c| !c.hidden) {
            for m in c.messages.iter().filter(|m| m.kind == Kind::Sticker) {
                if let Some(md) = m.media.as_ref().filter(|md| !md.hash.is_empty()) {
                    (if m.from_me { &mut sent } else { &mut got }).push((m.ts, &md.hash, &md.proto));
                }
            }
        }
        let pick = |mut v: Vec<(i64, &String, &Vec<u8>)>, seen: &mut HashSet<String>, n: usize| {
            v.sort_by(|a, b| b.0.cmp(&a.0));
            v.into_iter()
                .filter(|(_, h, _)| seen.insert(h.to_string()))
                .take(n)
                .map(|(_, h, p)| StickerRef { hash: h.clone(), proto: p.clone(), fav: is_fav(h) })
                .collect::<Vec<_>>()
        };
        // the ones you sent lately first, favorites among them too (as on the phone), then
        // all your favorites, then the rest from your chats (sent longer ago, or to you)
        let recent = pick(sent.clone(), &mut HashSet::new(), 20);
        let mut seen: HashSet<String> = favs.iter().chain(&recent).map(|f| f.hash.clone()).collect();
        sent.extend(got);
        let others = pick(sent, &mut seen, 48);
        vec![("Recent", recent), ("Favorites", favs), ("From your chats", others)]
    }

    fn sticker_grid(&mut self, ui: &mut Ui, chat: &str, actions: &mut Vec<Action>) {
        if self.sticker_list.is_none() {
            self.sticker_list = Some(self.build_sticker_list());
        }
        let sections = self.sticker_list.clone().unwrap_or_default();
        let pal = self.pal;
        if sections.iter().all(|(_, v)| v.is_empty()) {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("No stickers yet").font(bold(14.0)).color(pal.text));
                ui.label(egui::RichText::new("Your favorite stickers from the phone, and stickers\nyou send or get, show up here.").font(font(12.5)).color(pal.dim));
            });
            return;
        }
        for (title, list) in sections {
            if list.is_empty() {
                continue;
            }
            ui.label(egui::RichText::new(title).font(bold(12.5)).color(pal.dim));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for s in &list {
                    let (r, resp) = ui.allocate_exact_size(vec2(74.0, 74.0), Sense::click());
                    if !ui.is_rect_visible(r) {
                        continue; // not downloaded until scrolled into view
                    }
                    hover_rect(ui, &resp, r, 8.0, pal.selected);
                    let place = format!("picker/{}", s.hash);
                    let frame = if resp.hovered() { self.sticker_anim(ui.ctx(), &place, &s.hash, true) } else { None };
                    match frame.or_else(|| self.sticker_tex(&s.hash, &s.proto)) {
                        Some(t) => {
                            let sz = t.size_vec2();
                            let k = 66.0 / sz.x.max(sz.y).max(1.0);
                            ui.painter().image(t.id(), Rect::from_center_size(r.center(), sz * k), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        }
                        None => {
                            ui.painter().text(r.center(), Align2::CENTER_CENTER, icon::STICKER, font(24.0), pal.dim);
                        }
                    }
                    if resp.clicked() {
                        actions.push(Action::SendSticker(chat.to_string(), s.hash.clone()));
                    }
                    resp.context_menu(|ui| {
                        let label = if s.fav { "Remove from favourites" } else { "Add to favourites" };
                        if mi(ui, if s.fav { icon::STAR_FILL } else { icon::STAR }, label).clicked() {
                            actions.push(Action::FavSticker(s.hash.clone(), s.proto.clone(), !s.fav));
                            ui.close();
                        }
                    });
                }
            });
            ui.add_space(6.0);
        }
    }

    // ------------------------------------------------------------------ avatars & thumbnails

    fn avatar(&mut self, jid: &str) -> Option<TextureHandle> {
        match self.avatars.get(jid) {
            Some(Avatar::Tex(t)) => return Some(t.clone()),
            Some(_) => return None,
            None => {}
        }
        // disk cache (two days old at most); an empty file means "has no picture"
        let p = avatar_path(jid);
        let fresh = std::fs::metadata(&p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age < Duration::from_secs(86400 * 2));
        let fetch = !fresh && self.connected && self.conn.is_some() && self.avatar_fetches < 4 && !jid.ends_with("@lid");
        if !fresh && !fetch && self.conn.is_some() {
            return None; // its turn comes
        }
        // an old picture is shown until the new one is here
        let max = CTX.with(|c| c.borrow().as_ref().map_or(96, small_avatar));
        let img = std::fs::read(&p).or_else(|_| std::fs::read(old_avatar_path(&p))).ok().and_then(|b| media::decode(&b, max));
        let tex = img.map(|img| self.ctx_load(&format!("av-{jid}"), img));
        let a = match &tex {
            Some(t) => Avatar::Tex(t.clone()),
            None if fetch => Avatar::Loading,
            None => Avatar::None,
        };
        self.avatars.insert(jid.to_string(), a);
        if let Some(c) = self.conn.as_ref().filter(|_| fetch) {
            self.avatar_fetches += 1;
            c.fetch_avatar(jid.to_string());
        }
        tex
    }

    /// The picture for showing large, as sharp as it gets.
    fn big_avatar(&mut self, jid: &str) -> Option<TextureHandle> {
        let small = self.avatar(jid)?;
        if let Some((_, t)) = self.big_avatar.as_ref().filter(|(j, _)| j == jid) {
            return Some(t.clone());
        }
        // (twice its size on screen, so it scales down cleanly)
        let max = CTX.with(|c| c.borrow().as_ref().map_or(1.0, |c| c.pixels_per_point()) * 280.0) as u32;
        let Some(img) = std::fs::read(avatar_path(jid)).ok().and_then(|b| media::decode(&b, max)) else { return Some(small) };
        let t = self.ctx_load(&format!("big-av-{jid}"), img);
        self.big_avatar = Some((jid.to_string(), t.clone()));
        Some(t)
    }

    /// The current frame of an animated sticker shown at `place` (a message, or the picker).
    /// Each place plays for a few seconds (at least once through) and then rests on its
    /// first frame; `replay` (hovering it) plays it again. None: show the still picture.
    fn sticker_anim(&mut self, ctx: &egui::Context, place: &str, hash: &str, replay: bool) -> Option<TextureHandle> {
        if hash.is_empty() || self.anim_still.contains(hash) {
            return None;
        }
        if self.anim_played.contains(place) {
            if !replay {
                return None;
            }
            self.anim_played.remove(place);
        }
        if !self.anim_frames.contains_key(hash) {
            let done = self.anim_decoded.lock().ok().and_then(|mut d| d.remove(hash));
            match done {
                Some(Some(frames)) => {
                    let tex = frames.into_iter().enumerate().map(|(i, (img, ms))| (self.ctx_load(&format!("anim-{hash}-{i}"), img), ms)).collect();
                    self.anim_decoding.remove(hash);
                    self.anim_frames.insert(hash.to_string(), Rc::new(tex));
                }
                Some(None) => {
                    self.anim_decoding.remove(hash);
                    self.anim_still.insert(hash.to_string());
                    return None;
                }
                None => {
                    if self.anim_decoding.insert(hash.to_string()) {
                        let bytes = if self.demo { None } else { std::fs::read(media::sticker_path(hash)).ok() };
                        if !self.demo && bytes.as_ref().is_none_or(|b| !media::webp_animated(b)) {
                            // not downloaded yet: try again later
                            self.anim_decoding.remove(hash);
                            if bytes.is_some() {
                                self.anim_still.insert(hash.to_string());
                            }
                            return None;
                        }
                        let (out, ctx, h) = (self.anim_decoded.clone(), ctx.clone(), hash.to_string());
                        std::thread::spawn(move || {
                            let frames = match bytes {
                                Some(b) => media::decode_frames(&b, 192, 240),
                                None => crate::demo::sticker_frames(&h),
                            };
                            if let Ok(mut o) = out.lock() {
                                o.insert(h, frames);
                            }
                            ctx.request_repaint();
                        });
                    }
                    return None;
                }
            }
        }
        let frames = self.anim_frames.get(hash)?.clone();
        let total: u32 = frames.iter().map(|f| f.1).sum::<u32>().max(1);
        let pass = ctx.cumulative_pass_nr();
        let e = self.anim_playing.entry(place.to_string()).or_insert_with(|| (hash.to_string(), Instant::now(), pass));
        e.2 = pass;
        let t = e.1.elapsed().as_millis() as u64;
        // a few seconds, and never less than once through
        let turns = 3000u64.div_ceil(total as u64).max(1);
        if t >= turns * total as u64 {
            self.anim_playing.remove(place);
            self.anim_played.insert(place.to_string());
            self.free_anims();
            return None;
        }
        let mut at = (t % total as u64) as u32;
        for (tex, ms) in frames.iter() {
            if at < *ms {
                ctx.request_repaint_after(Duration::from_millis((ms - at) as u64));
                return Some(tex.clone());
            }
            at -= ms;
        }
        frames.last().map(|f| f.0.clone())
    }

    /// Stops a sticker that left the screen, and drops frames nothing is playing.
    fn free_anims(&mut self) {
        let playing: HashSet<&String> = self.anim_playing.values().map(|(h, ..)| h).collect();
        self.anim_frames.retain(|h, _| playing.contains(h));
    }

    fn ctx_load(&self, name: &str, img: egui::ColorImage) -> TextureHandle {
        CTX.with(|c| c.borrow().as_ref().unwrap().load_texture(name, img, TextureOptions::LINEAR))
    }

    fn thumb(&mut self, key: &str, bytes: &[u8]) -> Option<TextureHandle> {
        if let Some(t) = self.thumbs.get(key) {
            return t.clone();
        }
        let t = media::decode(bytes, 400).map(|img| self.ctx_load(&format!("th-{key}"), img));
        self.thumbs.insert(key.to_string(), t.clone());
        t
    }

    fn draw_avatar(&mut self, ui: &mut Ui, rect: Rect, jid: &str, name: &str) {
        let p = ui.painter();
        let c = rect.center();
        let r = rect.width() / 2.0;
        if let Some(tex) = if r > 40.0 { self.big_avatar(jid) } else { self.avatar(jid) } {
            let p = ui.painter();
            // a disc of the picture, fading out over its last pixel for a smooth edge
            let px = 1.0 / ui.ctx().pixels_per_point();
            let mut mesh = egui::Mesh::with_texture(tex.id());
            let n = if r > 40.0 { 96 } else { 40 };
            mesh.vertices.push(egui::epaint::Vertex { pos: c, uv: pos2(0.5, 0.5), color: Color32::WHITE });
            for i in 0..=n {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                let (s, co) = a.sin_cos();
                for (edge, color) in [(r - px, Color32::WHITE), (r, Color32::TRANSPARENT)] {
                    let k = 0.5 * edge / r;
                    mesh.vertices.push(egui::epaint::Vertex { pos: c + vec2(co, s) * edge, uv: pos2(0.5 + co * k, 0.5 + s * k), color });
                }
                if i > 0 {
                    let o = 2 * i as u32 - 1; // the last two points: inner, outer; then the new two
                    mesh.indices.extend_from_slice(&[0, o, o + 2, o, o + 1, o + 2, o + 1, o + 3, o + 2]);
                }
            }
            p.add(egui::Shape::mesh(mesh));
            return;
        }
        let dark = self.pal.dark;
        let bg = if dark { theme::hex(0x6a7175) } else { theme::hex(0xdfe5e7) };
        p.circle_filled(c, r, bg);
        let fg = if dark { theme::hex(0xcfd4d6) } else { Color32::WHITE };
        let ini = initials(name);
        if jid.ends_with("@g.us") {
            p.text(c, Align2::CENTER_CENTER, icon::PEOPLE, font(r * 0.9), fg);
        } else if ini.is_empty() {
            p.text(c, Align2::CENTER_CENTER, icon::CONTACT, font(r * 0.9), fg);
        } else {
            let col = theme::avatar_color(jid);
            p.circle_filled(c, r, col);
            p.text(c, Align2::CENTER_CENTER, ini, bold(r * 0.8), Color32::WHITE);
        }
    }

    // ------------------------------------------------------------------ pairing

    fn pairing_ui(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let mut reload = false;
        let mut toggle = false;
        let mut renew = false;
        let mut ask: Option<String> = None;
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, if pal.dark { theme::hex(0x0c1317) } else { theme::hex(0xfcf5eb) });
        let card = Rect::from_center_size(full.center(), vec2(820.0f32.min(full.width() - 40.0), 460.0f32.min(full.height() - 40.0)));
        ui.painter().rect_filled(card, 12.0, pal.panel);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(card.shrink(44.0)));
        let ui = &mut child;
        let by_phone = self.link_phone.is_some();
        // with a code out, running out of QR codes doesn't end the session
        let ready = matches!(self.phase, Phase::Pairing { .. }) || self.link_phone.as_ref().is_some_and(|l| l.code.is_some());
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width((card.width() - 88.0 - 300.0).max(240.0));
                ui.label(egui::RichText::new(if by_phone { "Log in with phone number" } else { "Steps to log in" }).font(font(28.0)).color(pal.text));
                ui.add_space(18.0);
                let last = if by_phone {
                    "Tap Link with phone number instead, then type the code shown here"
                } else {
                    "Point WhatsApp's scanner at this code (not the camera app)"
                };
                let steps = ["Open WhatsApp on your phone", "On Android tap Menu ⋮ , on iPhone tap Settings ⚙", "Tap Linked devices, then Link a device", last];
                for (i, s) in steps.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                        ui.painter().circle_stroke(r.center(), 12.0, Stroke::new(1.0, pal.dim));
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, format!("{}", i + 1), font(13.0), pal.text);
                        ui.add(egui::Label::new(egui::RichText::new(*s).font(font(16.0)).color(pal.text)).wrap());
                    });
                    ui.add_space(10.0);
                }
                ui.add_space(6.0);
                let t = if by_phone { "Log in with a QR code instead" } else { "Log in with phone number instead" };
                let link = ui.add(egui::Label::new(egui::RichText::new(t).font(font(15.0)).color(pal.accent)).sense(Sense::click()));
                if link.hovered() {
                    ui.painter().hline(link.rect.x_range(), link.rect.bottom(), Stroke::new(1.0, pal.accent));
                }
                if link.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    toggle = true;
                }
                ui.add_space(16.0);
                ui.label(
                    egui::RichText::new("🔒 Your personal messages are end-to-end encrypted. They are stored only on this computer.")
                        .font(font(13.0))
                        .color(pal.dim),
                );
            });
            ui.add_space(20.0);
            if let Some(lp) = &mut self.link_phone {
                ui.vertical(|ui| {
                    ui.set_width(280.0);
                    if let Some(code) = &lp.code {
                        ui.add_space(20.0);
                        ui.label(egui::RichText::new("Type this code on your phone").font(font(15.0)).color(pal.dim));
                        ui.add_space(12.0);
                        let (r, resp) = ui.allocate_exact_size(vec2(280.0, 72.0), Sense::click());
                        ui.painter().rect_filled(r, 10.0, pal.field);
                        let shown = if code.len() == 8 { format!("{}-{}", &code[..4], &code[4..]) } else { code.clone() };
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, &shown, egui::FontId::monospace(34.0), pal.text);
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Copy").clicked() {
                            ui.ctx().copy_text(code.clone());
                        }
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new(format!("Linking +{}", lp.number.chars().filter(|c| c.is_ascii_digit()).collect::<String>())).font(font(13.0)).color(pal.dim));
                        ui.add_space(18.0);
                        ui.horizontal(|ui| {
                            // one code per session: a new code or number needs a new session
                            if ui.add(egui::Label::new(egui::RichText::new("Get a new code").font(font(14.0)).color(pal.accent)).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                lp.pending = true;
                                renew = true;
                            }
                            ui.add_space(16.0);
                            if ui.add(egui::Label::new(egui::RichText::new("Change number").font(font(14.0)).color(pal.accent)).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                renew = true;
                            }
                        });
                    } else {
                        ui.add_space(20.0);
                        ui.label(egui::RichText::new("Phone number").font(font(15.0)).color(pal.text));
                        ui.add_space(8.0);
                        let te = ui.add(
                            egui::TextEdit::singleline(&mut lp.number)
                                .hint_text("+1 555 123 4567")
                                .font(font(18.0))
                                .desired_width(280.0)
                                .margin(vec2(10.0, 8.0)),
                        );
                        if just_opened(ui.ctx(), Id::new("link-phone-field")) {
                            te.request_focus();
                        }
                        lp.number.retain(|c| c.is_ascii_digit() || " +-()".contains(c));
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("With the country code, like +1 for the US or +44 for the UK.").font(font(12.5)).color(pal.dim));
                        let digits = lp.number.chars().filter(|c| c.is_ascii_digit()).count();
                        let ok = digits >= 7 && !lp.asking && ready;
                        ui.add_space(16.0);
                        let label = if lp.asking || lp.pending { "Getting a code…" } else if !ready { "Connecting…" } else { "Next" };
                        let next = ui.add_enabled(ok, egui::Button::new(egui::RichText::new(label).font(bold(14.0)).color(Color32::WHITE)).fill(pal.accent).min_size(vec2(120.0, 36.0)).corner_radius(18.0));
                        let enter = te.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if ok && (next.clicked() || enter) || (lp.pending && ready && digits >= 7) {
                            lp.pending = false;
                            ask = Some(lp.number.clone());
                        }
                        if let Some(e) = &lp.error {
                            ui.add_space(12.0);
                            ui.add(egui::Label::new(egui::RichText::new(e).font(font(13.0)).color(pal.danger)).wrap());
                        }
                    }
                    if !ready && lp.code.is_none() {
                        ui.ctx().request_repaint_after(Duration::from_millis(500));
                    }
                });
            } else {
                let (r, _) = ui.allocate_exact_size(vec2(280.0, 280.0), Sense::hover());
                match &self.phase {
                    Phase::Pairing { qr: Some((_, tex)) } => {
                        ui.painter().rect_filled(r, 8.0, Color32::WHITE);
                        ui.painter().image(tex.id(), r.shrink(6.0), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    Phase::Expired => {
                        ui.painter().rect_filled(r, 8.0, pal.field);
                        let resp = ui.interact(r, Id::new("qr-reload"), Sense::click());
                        ui.painter().circle_filled(r.center() - vec2(0.0, 14.0), 36.0, pal.accent);
                        ui.painter().text(r.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, "\u{E72C}", font(26.0), Color32::WHITE);
                        ui.painter().text(r.center() + vec2(0.0, 44.0), Align2::CENTER_CENTER, "Click to reload the QR code", font(14.0), pal.text);
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            reload = true;
                        }
                    }
                    _ => {
                        ui.painter().rect_filled(r, 8.0, pal.field);
                        let t = if self.connected { "Loading your chats…" } else { "Generating a code…" };
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, t, font(14.0), pal.dim);
                        ui.ctx().request_repaint_after(Duration::from_millis(500));
                    }
                }
            }
        });
        if toggle {
            self.link_phone = if by_phone { None } else { Some(LinkPhone::default()) };
        }
        if renew {
            if let Some(lp) = &mut self.link_phone {
                lp.code = None;
                lp.error = None;
            }
            reload = true;
        }
        // the session ended when the QR codes ran out: a new one for the phone number way
        if self.link_phone.as_ref().is_some_and(|l| l.code.is_none() && !l.asking) && matches!(self.phase, Phase::Expired) {
            reload = true;
        }
        if let Some(number) = ask {
            if let (Some(lp), Some(conn)) = (&mut self.link_phone, &self.conn) {
                lp.asking = true;
                lp.error = None;
                lp.code = None;
                conn.pair_phone(number);
            }
        }
        if reload {
            self.restart_fresh();
        }
    }

    // ------------------------------------------------------------------ chat list

    fn visible_chats(&self) -> Vec<String> {
        let q = self.search.trim().to_lowercase();
        let now = now();
        let _ = now;
        self.store
            .sorted_ids()
            .into_iter()
            .filter(|id| {
                let c = &self.store.chats[id];
                if id.ends_with("@newsletter") || id == "status@broadcast" {
                    return false;
                }
                if self.hidden_view != c.hidden {
                    return false;
                }
                if !q.is_empty() {
                    let name = self.store.chat_name(c).to_lowercase();
                    return name.contains(&q) || id.contains(&q);
                }
                if !self.hidden_view && self.archived_view != c.archived {
                    return false;
                }
                match self.filter {
                    Filter::All => true,
                    Filter::Unread => c.unread > 0 || c.marked_unread || self.open.as_deref() == Some(id.as_str()),
                    Filter::Favorites => self.store.favorites.contains(id),
                    Filter::Groups => c.is_group(),
                }
            })
            .collect()
    }

    fn sidebar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, pal.panel);
        // New chat and Starred slide in over the chat list from the left
        let open = self.side != Side::Chats;
        if open {
            self.side_shown = self.side;
        }
        let t = ease(ui.ctx().animate_bool_with_time(Id::new("side-anim"), open, anim_secs(0.2)));
        if t < 1.0 {
            self.tab_ui(ui, actions);
        }
        if t > 0.0 {
            let r = rect.translate(vec2(-rect.width() * (1.0 - t), 0.0));
            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r).id_salt("side-panel"));
            c.set_clip_rect(rect);
            c.painter().rect_filled(r, 0.0, pal.panel);
            if t < 1.0 {
                c.painter().vline(r.right(), rect.y_range(), Stroke::new(1.0, pal.line));
            }
            let closing = !open;
            if closing {
                self.side = self.side_shown;
            }
            self.side_panel(&mut c, actions);
            if closing {
                self.side = Side::Chats;
            }
        }
    }

    fn chat_list(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let rect = ui.max_rect();
        // header
        let head = Rect::from_min_size(rect.min, vec2(rect.width(), 64.0));
        // new chat
        let nb = Rect::from_center_size(pos2(head.right() - 74.0, head.center().y), vec2(38.0, 38.0));
        let nr = ui.interact(nb, Id::new("new-chat"), Sense::click());
        hover_circle(ui, &nr, nb.center(), 19.0, pal.hover);
        ui.painter().text(nb.center(), Align2::CENTER_CENTER, icon::EDIT, font(16.0), pal.text);
        if nr.on_hover_text("New chat (Ctrl+N)").clicked() {
            self.side = Side::NewChat;
            self.new_call = false;
            self.contact_q.clear();
        }
        let title = if self.hidden_view { "Hidden chats" } else if self.archived_view { "Archived" } else { "Chats" };
        if self.archived_view || self.hidden_view {
            let b = Rect::from_center_size(pos2(head.left() + 30.0, head.center().y), vec2(36.0, 36.0));
            let r = ui.interact(b, Id::new("arch-back"), Sense::click());
            hover_circle(ui, &r, b.center(), 18.0, pal.hover);
            ui.painter().text(b.center(), Align2::CENTER_CENTER, icon::BACK, font(16.0), pal.text);
            if r.clicked() {
                self.archived_view = false;
                self.hidden_view = false;
            }
            ui.painter().text(pos2(head.left() + 60.0, head.center().y), Align2::LEFT_CENTER, title, bold(19.0), pal.text);
        } else {
            ui.painter().text(pos2(head.left() + 20.0, head.center().y), Align2::LEFT_CENTER, title, bold(22.0), pal.text);
        }
        // menu ⋮
        let mb = Rect::from_center_size(pos2(head.right() - 30.0, head.center().y), vec2(38.0, 38.0));
        let mr = ui.interact(mb, Id::new("main-menu"), Sense::click());
        hover_circle(ui, &mr, mb.center(), 19.0, pal.hover);
        dots(ui.painter(), mb.center(), pal.text);
        if self.demo && ui.ctx().cumulative_frame_nr() == 2 && std::env::args().any(|a| a == "--menu") {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&mr));
        }
        let mr = mr.on_hover_text("Menu");
        let mut logout = false;
        egui::Popup::menu(&mr).show(|ui| {
            ui.set_min_width(220.0);
            if mi(ui, icon::PEOPLE, "New group").clicked() {
                self.new_group();
            }
            if mi(ui, icon::STAR, "Starred messages").clicked() {
                self.side = Side::Starred;
                self.starred_chat = None;
            }
            if mi(ui, "\u{E8C3}", "Mark all as read").clicked() {
                let ids: Vec<String> = self.store.chats.iter().filter(|(_, c)| (c.unread > 0 || c.marked_unread) && !c.hidden).map(|(k, _)| k.clone()).collect();
                for id in ids {
                    self.mark_chat_read(id);
                }
            }
            if mi(ui, icon::ARCHIVE, "Archived chats").clicked() {
                self.archived_view = true;
                self.hidden_view = false;
            }
            let hidden = self.store.chats.values().filter(|c| c.hidden).count();
            if mi(ui, "\u{ED1A}", &format!("Hidden chats ({hidden})")).clicked() {
                self.hidden_view = true;
                self.archived_view = false;
            }
            ui.separator();
            if mi(ui, "\u{E713}", "Settings").clicked() {
                self.go_tab(Tab::Settings);
            }
            if mi(ui, "\u{E765}", "Keyboard shortcuts").clicked() {
                self.keys_open = true;
            }
            ui.separator();
            if mi_col(ui, icon::EXIT, "Log out", Some(pal.danger)).clicked() {
                logout = true;
            }
        });
        if logout {
            self.dialog = Some(Dialog::Logout);
        }

        // search box
        let sb = Rect::from_min_size(pos2(rect.left() + 14.0, head.bottom() + 2.0), vec2(rect.width() - 28.0, 38.0));
        ui.painter().rect_filled(sb, 19.0, pal.field);
        ui.painter().text(pos2(sb.left() + 20.0, sb.center().y), Align2::CENTER_CENTER, icon::SEARCH, font(14.0), pal.dim);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(sb.left() + 40.0, sb.top() + 7.0), pos2(sb.right() - 30.0, sb.bottom() - 2.0))));
        let (r, _) = bidi::text_edit(&mut child, &mut self.search, font(15.0), false, "search", |t| {
            t.frame(egui::Frame::NONE).hint_text("Search or start a new chat").desired_width(f32::INFINITY).margin(vec2(0.0, 5.0))
        });
        if r.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            self.search.clear();
        }
        if !self.search.is_empty() {
            let xb = Rect::from_center_size(pos2(sb.right() - 16.0, sb.center().y), vec2(24.0, 24.0));
            let xr = ui.interact(xb, Id::new("search-x"), Sense::click());
            ui.painter().text(xb.center(), Align2::CENTER_CENTER, icon::CLOSE, font(11.0), pal.dim);
            if xr.clicked() {
                self.search.clear();
            }
        }

        // filter chips
        let mut y = sb.bottom() + 10.0;
        if !self.archived_view && !self.hidden_view && self.search.is_empty() {
            let mut x = rect.left() + 14.0;
            for (f, label) in [(Filter::All, "All"), (Filter::Unread, "Unread"), (Filter::Favorites, "Favourites"), (Filter::Groups, "Groups")] {
                let g = ui.painter().layout_no_wrap(label.into(), font(14.0), pal.text);
                let cr = Rect::from_min_size(pos2(x, y), vec2(g.size().x + 26.0, 32.0));
                let resp = ui.interact(cr, Id::new(("chip", label)), Sense::click());
                let on = self.filter == f;
                let ton = ease(ui.ctx().animate_bool_with_time(Id::new(("chip-on", label)), on, anim_secs(0.16)));
                let (on_bg, on_fg) = (if pal.dark { theme::hex(0x0a332c) } else { theme::hex(0xd9fdd3) }, if pal.dark { theme::hex(0x25d366) } else { theme::hex(0x008069) });
                let off_bg = pal.field.lerp_to_gamma(pal.selected, hov(ui, &resp));
                let (bg, fg) = (off_bg.lerp_to_gamma(on_bg, ton), pal.dim.lerp_to_gamma(on_fg, ton));
                ui.painter().rect_filled(cr, 16.0, bg);
                ui.painter().text(cr.center(), Align2::CENTER_CENTER, label, font(14.0), fg);
                if resp.clicked() {
                    self.filter = f;
                }
                x = cr.right() + 8.0;
            }
            y += 42.0;
        }
        if self.syncing.is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(30)) {
            self.syncing = None;
        }
        let offline = self.offline_since.is_some_and(|t| t.elapsed() > Duration::from_secs(4));
        if self.offline_since.is_some() && !offline {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        if let Some((p, _)) = self.syncing {
            let r = Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), 26.0));
            ui.painter().text(r.center(), Align2::CENTER_CENTER, format!("Syncing older messages… {p}%"), font(12.5), pal.dim);
            y += 26.0;
        } else if offline && !self.demo {
            let r = Rect::from_min_size(pos2(rect.left() + 10.0, y), vec2(rect.width() - 20.0, 30.0));
            ui.painter().rect_filled(r, 6.0, if pal.dark { theme::hex(0x3b2f12) } else { theme::hex(0xfff3c4) });
            ui.painter().text(r.center(), Align2::CENTER_CENTER, "Connecting…", font(13.0), pal.text);
            y += 36.0;
        }

        // archived row
        let archived_count = self.store.chats.values().filter(|c| c.archived && !c.hidden && (!c.messages.is_empty() || c.last_ts > 0)).count();
        if !self.archived_view && !self.hidden_view && self.search.is_empty() && archived_count > 0 {
            let r = Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), 48.0));
            let resp = ui.interact(r, Id::new("archived-row"), Sense::click());
            hover_rect(ui, &resp, r.shrink2(vec2(8.0, 0.0)), 8.0, pal.hover);
            ui.painter().text(pos2(r.left() + 40.0, r.center().y), Align2::CENTER_CENTER, icon::ARCHIVE, font(17.0), pal.accent);
            ui.painter().text(pos2(r.left() + 82.0, r.center().y), Align2::LEFT_CENTER, "Archived", font(16.0), pal.text);
            let unread = self.store.chats.values().filter(|c| c.archived && !c.hidden && (c.unread > 0 || c.marked_unread) && !c.muted(now())).count();
            if unread > 0 {
                ui.painter().text(pos2(r.right() - 24.0, r.center().y), Align2::RIGHT_CENTER, unread.to_string(), font(12.5), pal.accent);
            }
            if resp.clicked() {
                self.archived_view = true;
            }
            y += 48.0;
        }

        let list = Rect::from_min_max(pos2(rect.left(), y), rect.max);
        let ids = self.visible_chats();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
        if !self.search.trim().is_empty() {
            self.search_list(&mut child, ids, actions);
            return;
        }
        if ids.is_empty() {
            let t = if !self.search.is_empty() {
                "No chats found"
            } else if self.store.chats.is_empty() {
                "Your chats will appear here"
            } else {
                "No chats"
            };
            child.painter().text(pos2(list.center().x, list.top() + 60.0), Align2::CENTER_CENTER, t, font(14.0), pal.dim);
            return;
        }
        let row_h = 72.0;
        egui::ScrollArea::vertical().id_salt("chatlist").auto_shrink([false, false]).show_rows(&mut child, row_h, ids.len(), |ui, range| {
            let first = range.start;
            let layer = ui.layer_id();
            let mut rising = vec![];
            for (i, id) in ids[range].iter().enumerate() {
                // When the order changes (a new message lifts a chat to the top), rows that
                // moved a little slide to their new place; ones that jumped far fade in there.
                let (dy, alpha) = row_motion(ui.ctx(), Id::new(("row-pos", id)), first + i, row_h);
                let from = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx());
                if dy != 0.0 {
                    // solid while it moves, so rows passing each other don't mix their text
                    ui.painter().rect_filled(Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), row_h)), 0.0, pal.panel);
                }
                ui.scope(|ui| {
                    ui.multiply_opacity(alpha);
                    self.chat_row(ui, id, row_h, actions);
                });
                if dy != 0.0 {
                    let to = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx());
                    shift_shapes(ui.ctx(), layer, from, to, vec2(0.0, dy));
                    if dy > 0.0 {
                        rising.push((from, to));
                    }
                }
            }
            // a chat moving up passes over the ones making way for it
            for (from, to) in rising.into_iter().rev() {
                raise_shapes(ui.ctx(), layer, from, to);
            }
        });
    }

    /// Search results: matching chats, contacts to start a chat with, and messages.
    fn search_list(&mut self, ui: &mut Ui, chats: Vec<String>, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let q = self.search.trim().to_lowercase();
        let stale = self.search_cache.as_ref().is_none_or(|c| c.0 != q || c.1.elapsed() > Duration::from_secs(3));
        if stale {
            self.search_cache = Some((q.clone(), Instant::now(), self.find_contacts(&q), self.find_messages(&q)));
        }
        let Some((_, _, contacts, msgs)) = self.search_cache.clone() else { return };
        let number = number_jid(&q, &self.store.me).filter(|j| !self.store.chats.get(j).is_some_and(|c| !c.messages.is_empty()));
        egui::ScrollArea::vertical().id_salt("search").auto_shrink([false, false]).show(ui, |ui| {
            let header = |ui: &mut Ui, t: &str| {
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    ui.label(egui::RichText::new(t).font(font(14.5)).color(pal.accent));
                });
                ui.add_space(4.0);
            };
            if let Some(jid) = &number {
                self.person_row(ui, jid, &format!("Message {}", crate::store::pretty_number(jid)), "Not in your contacts", actions);
            }
            if !chats.is_empty() {
                header(ui, "Chats");
                for id in &chats {
                    self.chat_row(ui, id, 72.0, actions);
                }
            }
            if !contacts.is_empty() {
                header(ui, "Contacts");
                for (jid, name) in &contacts {
                    self.person_row(ui, jid, name, &crate::store::pretty_number(jid), actions);
                }
            }
            if !msgs.is_empty() {
                header(ui, "Messages");
                for (chat, mid) in &msgs {
                    self.message_row(ui, chat, mid, &q, actions);
                }
            }
            if number.is_none() && chats.is_empty() && contacts.is_empty() && msgs.is_empty() {
                ui.add_space(50.0);
                ui.vertical_centered(|ui| ui.label(egui::RichText::new("No chats, contacts or messages found").font(font(14.0)).color(pal.dim)));
            }
        });
    }

    /// Contacts you have no chat with yet, by name or number.
    fn find_contacts(&self, q: &str) -> Vec<(String, String)> {
        let digits: String = q.chars().filter(|c| c.is_ascii_digit()).collect();
        let mut v: Vec<(String, String)> = self
            .store
            .contacts
            .iter()
            .filter(|(jid, _)| jid.ends_with("@s.whatsapp.net") && !self.store.is_me(jid))
            .filter(|(jid, _)| !self.store.chats.get(*jid).is_some_and(|c| !c.messages.is_empty() || c.last_ts > 0))
            .filter(|(jid, c)| {
                c.name.to_lowercase().contains(q) || c.push_name.to_lowercase().contains(q) || (digits.len() >= 3 && jid.contains(&digits))
            })
            .map(|(jid, _)| (jid.clone(), self.store.person_name(jid).trim_start_matches("~ ").to_string()))
            .collect();
        v.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
        v.truncate(40);
        v
    }

    /// Newest messages containing the query, in chats that are listed.
    fn find_messages(&self, q: &str) -> Vec<(String, String)> {
        if q.chars().count() < 2 {
            return vec![];
        }
        let mut hits: Vec<(i64, &str, &str)> = vec![];
        for c in self.store.chats.values().filter(|c| c.hidden == self.hidden_view && !c.id.ends_with("@newsletter") && c.id != "status@broadcast") {
            for m in c.messages.iter().filter(|m| !m.revoked && m.kind != Kind::System) {
                // the text, or a sent file's name
                let file = m.media.as_ref().map_or("", |md| md.file_name.as_str());
                if m.text.to_lowercase().contains(q) || file.to_lowercase().contains(q) {
                    hits.push((m.ts, &c.id, &m.id));
                }
            }
        }
        hits.sort_by(|a, b| b.0.cmp(&a.0));
        hits.into_iter().take(100).map(|(_, c, m)| (c.to_string(), m.to_string())).collect()
    }

    /// A contact (or a typed number) in the search results; a click starts a chat.
    fn person_row(&mut self, ui: &mut Ui, jid: &str, name: &str, sub: &str, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::click());
        if !ui.is_rect_visible(r) {
            return;
        }
        let inner = r.shrink2(vec2(8.0, 0.0));
        hover_rect(ui, &resp, inner, 8.0, pal.hover);
        let av = Rect::from_center_size(pos2(inner.left() + 33.0, r.center().y), vec2(49.0, 49.0));
        let av_name = if self.store.contacts.contains_key(jid) { name.to_string() } else { crate::store::pretty_number(jid) };
        self.draw_avatar(ui, av, jid, &av_name);
        let p = ui.painter();
        let x0 = av.right() + 14.0;
        let w = (inner.right() - 12.0 - x0).max(10.0);
        put(p, bidi::galley(p, name, font(16.5), pal.text, w, 1), x0, r.top() + 13.0, pal.text);
        put(p, bidi::galley(p, sub, font(14.0), pal.dim, w, 1), x0, r.top() + 38.0, pal.dim);
        if resp.clicked() {
            actions.push(Action::Open(jid.to_string()));
        }
    }

    /// A message in the search results: chat, date and the text around the match.
    fn message_row(&mut self, ui: &mut Ui, chat: &str, mid: &str, q: &str, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::click());
        if !ui.is_rect_visible(r) {
            return;
        }
        let Some(c) = self.store.chats.get(chat) else { return };
        let Some(m) = c.find(mid).map(|i| c.messages[i].clone()) else { return };
        let name = self.store.chat_name(c);
        let who = if m.from_me { "You: ".to_string() } else if c.is_group() { format!("{}: ", self.store.person_name(&m.sender).trim_start_matches("~ ")) } else { String::new() };
        let inner = r.shrink2(vec2(8.0, 0.0));
        hover_rect(ui, &resp, inner, 8.0, pal.hover);
        let av = Rect::from_center_size(pos2(inner.left() + 33.0, r.center().y), vec2(49.0, 49.0));
        self.draw_avatar(ui, av, chat, &name);
        let p = ui.painter();
        let x0 = av.right() + 14.0;
        let right = inner.right() - 12.0;
        let tg = p.layout_no_wrap(fmt_list_time(m.ts), font(12.0), pal.dim);
        let tw = tg.size().x;
        p.galley(pos2(right - tw, r.top() + 17.0), tg, pal.dim);
        put(p, bidi::galley(p, &name, font(16.5), pal.text, (right - tw - 8.0 - x0).max(10.0), 1), x0, r.top() + 13.0, pal.text);
        // a file found by its name shows the name
        let file = m.media.as_ref().map_or("", |md| md.file_name.as_str());
        let found = if !m.text.to_lowercase().contains(q) && file.to_lowercase().contains(q) { format!("{} {}", icon::DOC, snippet(file, q)) } else { snippet(&m.text, q) };
        let line = format!("{who}{found}");
        put(p, bidi::galley(p, &line, font(14.0), pal.dim, (right - x0).max(10.0), 1), x0, r.top() + 38.0, pal.dim);
        if resp.clicked() {
            actions.push(Action::Open(chat.to_string()));
            actions.push(Action::JumpTo(mid.to_string()));
        }
    }

    fn chat_row(&mut self, ui: &mut Ui, id: &str, row_h: f32, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let w = ui.available_width();
        let (r, resp) = ui.allocate_exact_size(vec2(w, row_h), Sense::click());
        let selected = self.open.as_deref() == Some(id);
        let inner = r.shrink2(vec2(8.0, 0.0));
        // hover and selection fade rather than snap (switching chats crossfades the two rows)
        let sel_t = ease(ui.ctx().animate_bool_with_time(Id::new(("chat-sel", id)), selected, anim_secs(0.18)));
        if sel_t < 1.0 {
            hover_rect(ui, &resp, inner, 8.0, pal.hover);
        }
        if sel_t > 0.0 {
            ui.painter().rect_filled(inner, 8.0, pal.selected.gamma_multiply(sel_t));
        }
        let Some(chat) = self.store.chats.get(id) else { return };
        let name = self.store.chat_name(chat);
        let now = now();
        let unread = chat.unread > 0 || chat.marked_unread;
        let muted = chat.muted(now);
        let pinned = chat.pin_ts() > 0;
        let hidden = chat.hidden;
        let archived = chat.archived;
        let last = chat.messages.iter().rev().find(|m| m.kind != Kind::System || m.text != "Call").cloned();
        let typing = chat.typing.clone().filter(|(_, until)| *until > now);
        let is_group = chat.is_group();
        let unread_n = chat.unread;
        let ts = chat.sort_ts();
        let favorite = self.store.favorites.iter().any(|f| f == id);
        // someone @mentioned you in what's unread
        let mentioned = is_group && unread_n > 0 && chat.messages.iter().rev().take(unread_n as usize).any(|m| !m.from_me && m.mentions.iter().any(|j| self.store.is_me(j)));

        let av = Rect::from_center_size(pos2(inner.left() + 8.0 + 25.0, r.center().y), vec2(49.0, 49.0));
        self.draw_avatar(ui, av, id, &name);
        if self.settings.online_dots && !is_group && self.presence.get(id).is_some_and(|p| p.0) {
            let dot = av.right_bottom() - vec2(6.0, 6.0);
            ui.painter().circle_filled(dot, 7.0, if sel_t > 0.5 { pal.selected } else { pal.panel });
            ui.painter().circle_filled(dot, 5.0, theme::hex(0x25d366));
        }
        if ui.interact(av, Id::new(("row-photo", id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            actions.push(Action::ViewPhoto(id.to_string()));
        }
        let p = ui.painter();
        let x0 = av.right() + 14.0;
        let right = inner.right() - 12.0;
        // time
        let time = if ts > 0 { fmt_list_time(ts) } else { String::new() };
        let tcol = if unread && !muted { theme::hex(0x25d366) } else { pal.dim };
        let tg = p.layout_no_wrap(time, font(12.0), tcol);
        let tw = tg.size().x;
        p.galley(pos2(right - tw, r.top() + 17.0), tg, tcol);
        // name
        let ng = bidi::galley(p, &name, font(16.5), pal.text, (right - tw - 8.0 - x0).max(10.0), 1);
        put(p, ng, x0, r.top() + 13.0, pal.text);
        // second line: icons on the right; hovering slides in a ⌄ that opens the chat's menu
        let menu_open = resp.context_menu_opened();
        let hk = ease(ui.ctx().animate_bool_with_time(Id::new(("row-menu", id)), ui.rect_contains_pointer(r) || menu_open, anim_secs(0.12)));
        let y2 = r.top() + 47.0;
        let mut rx = right - 24.0 * hk;
        let mut chev_clicked = false;
        if hk > 0.0 {
            let cr = Rect::from_center_size(pos2(right - 8.0, y2), vec2(22.0, 22.0));
            let cresp = ui.interact(cr, Id::new(("row-menu-btn", id)), Sense::click());
            let col = pal.dim.lerp_to_gamma(pal.text, hov(ui, &cresp));
            ui.painter().text(cr.center() + vec2(4.0 * (1.0 - hk), 1.0), Align2::CENTER_CENTER, icon::DOWN, font(12.0), col.gamma_multiply(hk));
            chev_clicked = cresp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Menu").clicked();
        }
        let p = ui.painter();
        // the unread badge pops when it appears or its count changes
        let badge_k = pop_on_change(ui.ctx(), Id::new(("badge", id)), if unread { unread_n as u64 + 1 } else { 0 });
        if unread {
            let label = if unread_n > 0 { unread_n.min(999).to_string() } else { String::new() };
            let g = p.layout_no_wrap(label, bold(12.0), pal.on_accent);
            let bw = (g.size().x + 10.0).max(20.0);
            let br = Rect::from_center_size(pos2(rx - bw / 2.0, y2), vec2(bw, 20.0));
            let col = if muted { pal.dim } else { theme::hex(0x25d366) };
            let k = badge_k;
            if k < 1.0 {
                let label = if unread_n > 0 { unread_n.min(999).to_string() } else { String::new() };
                let gk = p.layout_no_wrap(label, bold(12.0 * k), pal.on_accent);
                let bk = Rect::from_center_size(br.center(), br.size() * k);
                p.rect_filled(bk, 10.0 * k, col);
                p.galley(bk.center() - gk.size() / 2.0, gk, pal.on_accent);
            } else {
                p.rect_filled(br, 10.0, col);
                p.galley(br.center() - g.size() / 2.0, g, pal.on_accent);
            }
            rx = br.left() - 6.0;
            if mentioned {
                let c = pos2(rx - 10.0, y2);
                p.circle_filled(c, 10.0 * k, col);
                p.text(c, Align2::CENTER_CENTER, "@", bold(12.5 * k), pal.on_accent);
                rx -= 26.0;
            }
        }
        if pinned {
            p.text(pos2(rx, y2), Align2::RIGHT_CENTER, icon::PIN, font(14.0), pal.dim);
            rx -= 22.0;
        }
        if muted {
            p.text(pos2(rx, y2), Align2::RIGHT_CENTER, icon::MUTE, font(14.0), pal.dim);
            rx -= 22.0;
        }
        let mut x = x0;
        let avail = (rx - 6.0 - x).max(10.0);
        if let Some((who, _)) = typing {
            let t = if is_group { format!("{} is typing…", self.store.person_name(&who).trim_start_matches("~ ")) } else { "typing…".to_string() };
            p.text(pos2(x, y2), Align2::LEFT_CENTER, t, font(14.0), theme::hex(0x25d366));
        } else if let Some(d) = self.drafts.get(id).filter(|d| !selected && !d.trim().is_empty()) {
            let col = theme::hex(if pal.dark { 0x25d366 } else { 0x008069 });
            let g = p.layout_no_wrap("Draft:".into(), font(14.0), col);
            let gw = g.size().x + 5.0;
            p.galley(pos2(x, y2 - g.size().y / 2.0), g, col);
            let text = d.split_whitespace().collect::<Vec<_>>().join(" ");
            let g = bidi::galley(p, &text, font(14.0), pal.dim, (avail - gw).max(10.0), 1);
            let gy = y2 - g.size().y / 2.0;
            put(p, g, x + gw, gy, pal.dim);
        } else if let Some(line) = self.reaction_line(id) {
            let g = bidi::galley(p, &line, font(14.0), pal.dim, avail, 1);
            let gy = y2 - g.size().y / 2.0;
            put(p, g, x, gy, pal.dim);
        } else if let Some(m) = last {
            if m.from_me && !m.revoked && m.kind != Kind::System {
                let (t, c) = tick(m.status, pal);
                let g = p.layout_no_wrap(t.into(), font(13.0), c);
                let gw = g.size().x;
                p.galley(pos2(x, y2 - g.size().y / 2.0), g, c);
                x += gw + 4.0;
            }
            let mut prev = self.preview(&m);
            if is_group && !m.from_me && !m.sender.is_empty() && m.kind != Kind::System {
                prev = format!("{}: {}", self.store.person_name(&m.sender).trim_start_matches("~ "), prev);
            }
            let prev = prev.replace('\n', " ");
            let g = bidi::galley(p, &prev, font(14.0), pal.dim, (avail - (x - x0)).max(10.0), 1);
            let gy = y2 - g.size().y / 2.0;
            put(p, g, x, gy, pal.dim);
        }
        // separator
        if !selected {
            p.hline(x0..=inner.right(), r.bottom() - 0.5, Stroke::new(1.0, pal.line));
        }
        if resp.clicked() {
            actions.push(Action::Open(id.to_string()));
        }
        let id_s = id.to_string();
        // where it is among the pinned chats (only worked out while its menu is open)
        let (can_up, can_down) = if pinned && (resp.secondary_clicked() || menu_open || chev_clicked) {
            let pins: Vec<String> = self.visible_chats().into_iter().filter(|c| self.store.chats[c].pin_ts() > 0).collect();
            let i = pins.iter().position(|c| c.as_str() == id);
            (i.is_some_and(|i| i > 0), i.is_some_and(|i| i + 1 < pins.len()))
        } else {
            (false, false)
        };
        let me = &*self;
        // right-click, or the hover ⌄
        let cmd = if chev_clicked || resp.secondary_clicked() {
            Some(egui::SetOpenCommand::Bool(true))
        } else if resp.clicked() {
            Some(egui::SetOpenCommand::Bool(false))
        } else {
            None
        };
        egui::Popup::menu(&resp).open_memory(cmd).at_pointer_fixed().show(|ui| {
            ui.set_min_width(180.0);
            if mi(ui, icon::PIN, if pinned { "Unpin chat" } else { "Pin chat" }).clicked() {
                actions.push(Action::Pin(id_s.clone(), !pinned));
            }
            if can_up && mi(ui, icon::UP, "Move up").clicked() {
                actions.push(Action::MovePin(id_s.clone(), true));
            }
            if can_down && mi(ui, icon::DOWN, "Move down").clicked() {
                actions.push(Action::MovePin(id_s.clone(), false));
            }
            if unread {
                if mi(ui, "\u{E8C3}", "Mark as read").clicked() {
                    actions.push(Action::MarkRead(id_s.clone()));
                }
            } else if mi(ui, "\u{E715}", "Mark as unread").clicked() {
                actions.push(Action::MarkUnread(id_s.clone()));
            }
            mute_menu(ui, &id_s, muted, actions);
            let job = panels::mi_job(ui, icon::BELL, "Notification sound");
            sound_submenu(ui, job, |ui| me.chat_sound_menu(ui, &id_s, actions));
            if mi(ui, icon::ARCHIVE, if archived { "Unarchive chat" } else { "Archive chat" }).clicked() {
                actions.push(Action::Archive(id_s.clone(), !archived));
            }
            if mi(ui, if favorite { icon::HEART_FILL } else { icon::HEART }, if favorite { "Remove from favourites" } else { "Add to favourites" }).clicked() {
                actions.push(Action::Favorite(id_s.clone(), !favorite));
            }
            if mi(ui, "\u{E946}", if id_s.ends_with("@g.us") { "Group info" } else { "Contact info" }).clicked() {
                actions.push(Action::Info(id_s.clone()));
            }
            ui.separator();
            if mi(ui, if hidden { "\u{E890}" } else { "\u{ED1A}" }, if hidden { "Unhide chat" } else { "Hide chat" }).on_hover_text("Hidden chats leave the list and never notify you. Find them in ⋮ → Hidden chats.").clicked() {
                actions.push(Action::Hide(id_s.clone(), !hidden));
            }
            if mi_col(ui, icon::CLEAR, "Clear chat", Some(me.pal.danger)).clicked() {
                actions.push(Action::AskClear(id_s.clone()));
            }
            // a group has to be left first (as on the phone)
            if !is_group && mi_col(ui, icon::DELETE, "Delete chat", Some(me.pal.danger)).clicked() {
                actions.push(Action::Ask(id_s.clone(), format!("Delete this chat with {}? Its messages will be deleted from this computer and your phone.", name), "Delete chat".into(), ChatAct::Delete { last: me.store.chats.get(&id_s).and_then(last_ref) }));
            }
        });
    }

    // ------------------------------------------------------------------ conversation

    fn chat_view(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let rect = ui.max_rect();
        let Some(id) = self.open.clone() else {
            if !self.tab_landing(ui) {
                self.landing(ui);
            }
            return;
        };
        if !self.store.chats.contains_key(&id) {
            self.store.chat(&id);
        }
        // the info panel slides in from the right
        let t = ease(ui.ctx().animate_bool_with_time(Id::new(("info-anim", &id)), self.info_open, anim_secs(0.2)));
        let rect = if t > 0.0 && rect.width() > 560.0 {
            let w = (rect.width() * 0.42).clamp(300.0, 400.0);
            let side = Rect::from_min_size(pos2(rect.right() - w * t, rect.top()), vec2(w, rect.height()));
            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(side).id_salt("info-panel"));
            c.set_clip_rect(ui.clip_rect().intersect(Rect::from_min_max(side.min, rect.max)));
            self.info_panel(&mut c, side, &id, actions);
            Rect::from_min_max(rect.min, pos2(side.left(), rect.bottom()))
        } else {
            if self.info_open {
                // too narrow for both: the panel takes the whole column
                self.info_panel(ui, rect, &id, actions);
                return;
            }
            rect
        };
        // header
        let head = Rect::from_min_size(rect.min, vec2(rect.width(), 60.0));
        ui.painter().rect_filled(head, 0.0, pal.header);
        let (name, is_group, typing) = {
            let c = &self.store.chats[&id];
            (self.store.chat_name(c), c.is_group(), c.typing.clone().filter(|(_, u)| *u > now()))
        };
        let av = Rect::from_center_size(pos2(head.left() + 16.0 + 20.0, head.center().y), vec2(40.0, 40.0));
        self.draw_avatar(ui, av, &id, &name);
        let p = ui.painter();
        let sub = match &typing {
            Some((who, _)) if is_group => format!("{} is typing…", self.store.person_name(who).trim_start_matches("~ ")),
            Some(_) => "typing…".to_string(),
            None if is_group => {
                // a few member names, like WhatsApp
                let mut seen: Vec<String> = vec![];
                for m in self.store.chats[&id].messages.iter().rev() {
                    if !m.sender.is_empty() && !seen.contains(&m.sender) {
                        seen.push(m.sender.clone());
                    }
                    if seen.len() >= 6 {
                        break;
                    }
                }
                let mut names: Vec<String> = seen.iter().map(|s| self.store.person_name(s).trim_start_matches("~ ").to_string()).collect();
                names.push("You".into());
                names.join(", ")
            }
            None => match self.presence.get(&id) {
                Some((true, _)) => "online".to_string(),
                Some((false, Some(t))) => fmt_last_seen(*t, Local::now().date_naive()),
                _ if id.ends_with("@s.whatsapp.net") && !name.starts_with('+') => crate::store::pretty_number(&id),
                _ => String::new(),
            },
        };
        let tx = av.right() + 14.0;
        let callable = !is_group && id != STATUS && !id.ends_with("@broadcast") && !self.store.is_me(&id);
        let right_w = if callable { 222.0 } else { 126.0 };
        let ng = bidi::galley(p, &name, font(16.5), pal.text, (head.right() - right_w - tx).max(10.0), 1);
        if sub.is_empty() {
            let y = head.center().y - ng.size().y / 2.0;
            put(p, ng, tx, y, pal.text);
        } else {
            put(p, ng, tx, head.top() + 9.0, pal.text);
            let col = if typing.is_some() { theme::hex(0x25d366) } else { pal.dim };
            let sg = bidi::galley(p, &sub, font(13.0), col, (head.right() - right_w - tx).max(10.0), 1);
            put(p, sg, tx, head.top() + 33.0, col);
        }
        p.hline(head.x_range(), head.bottom(), Stroke::new(1.0, pal.line));
        let hr = ui.interact(Rect::from_min_max(head.min, pos2(head.right() - 10.0, head.bottom())), Id::new("chat-head"), Sense::click());
        if hr.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if is_group { "Group info" } else { "Contact info" }).clicked() {
            actions.push(Action::Info(id.clone()));
        }
        // the chat's menu ⋮
        let mb = Rect::from_center_size(pos2(head.right() - 36.0, head.center().y), vec2(40.0, 40.0));
        let mr = ui.interact(mb, Id::new("chat-menu"), Sense::click());
        hover_circle(ui, &mr, mb.center(), 20.0, pal.hover);
        dots(ui.painter(), mb.center(), pal.dim);
        if self.demo && ui.ctx().cumulative_frame_nr() == 2 && std::env::args().any(|a| a == "--chat-menu") {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&mr));
        }
        let mr = mr.on_hover_text("Menu");
        {
            let c = &self.store.chats[&id];
            let (muted, eph) = (c.muted(now()), c.ephemeral);
            let favorite = self.store.favorites.contains(&id);
            let blocked = self.infos.get(&id).is_some_and(|i| i.blocked);
            let last = last_ref(c);
            let me_chat = self.store.is_me(&id);
            let (mut select, mut close) = (false, false);
            egui::Popup::menu(&mr).show(|ui| {
                ui.set_min_width(240.0);
                if mi(ui, "\u{E946}", if is_group { "Group info" } else { "Contact info" }).clicked() {
                    actions.push(Action::Info(id.clone()));
                }
                if mi(ui, "\u{E762}", "Select messages").clicked() {
                    select = true;
                }
                mute_menu(ui, &id, muted, actions);
                let job = panels::mi_job(ui, icon::TIMER, "Disappearing messages");
                ui.menu_button(egui::WidgetText::from(job), |ui| {
                    for (s, label) in [(0u32, "Off"), (86400, "24 hours"), (604800, "7 days"), (7776000, "90 days")] {
                        if panels::radio(ui, eph == s, label).clicked() {
                            actions.push(Action::Act(id.clone(), ChatAct::Ephemeral(s)));
                            ui.close();
                        }
                    }
                });
                if mi(ui, if favorite { icon::HEART_FILL } else { icon::HEART }, if favorite { "Remove from favourites" } else { "Add to favourites" }).clicked() {
                    actions.push(Action::Favorite(id.clone(), !favorite));
                }
                if mi(ui, icon::CLOSE, "Close chat").clicked() {
                    close = true;
                }
                ui.separator();
                if !is_group && !me_chat {
                    if blocked {
                        if mi_col(ui, icon::BLOCK, "Unblock", Some(pal.danger)).clicked() {
                            actions.push(Action::Act(id.clone(), ChatAct::Block(false)));
                        }
                    } else if mi_col(ui, icon::BLOCK, "Block", Some(pal.danger)).clicked() {
                        actions.push(Action::Ask(id.clone(), format!("Block {name}? Blocked contacts can't call you or send you messages."), "Block".into(), ChatAct::Block(true)));
                    }
                }
                if mi_col(ui, icon::CLEAR, "Clear chat", Some(pal.danger)).clicked() {
                    actions.push(Action::AskClear(id.clone()));
                }
                if is_group {
                    if mi_col(ui, icon::EXIT, "Exit group", Some(pal.danger)).clicked() {
                        actions.push(Action::Ask(id.clone(), format!("Exit \"{name}\"?"), "Exit group".into(), ChatAct::Leave));
                    }
                } else if mi_col(ui, icon::DELETE, "Delete chat", Some(pal.danger)).clicked() {
                    actions.push(Action::Ask(id.clone(), format!("Delete this chat with {name}? Its messages will be deleted from this computer and your phone."), "Delete chat".into(), ChatAct::Delete { last }));
                }
            });
            if select {
                self.select = Some(Selection { chat: id.clone(), ids: vec![], anchor: None });
            }
            if close {
                self.open = None;
                self.info_open = false;
                return;
            }
        }
        let fb = Rect::from_center_size(pos2(head.right() - 82.0, head.center().y), vec2(40.0, 40.0));
        let fr = ui.interact(fb, Id::new("find-btn"), Sense::click());
        let t = ease(ui.ctx().animate_bool_with_time(Id::new("find-btn-hl"), fr.hovered() || self.find.is_some(), anim_secs(0.12)));
        hover_circle_t(ui, &fr, fb.center(), 20.0, pal.selected, t);
        ui.painter().text(fb.center(), Align2::CENTER_CENTER, icon::SEARCH, font(16.0), pal.dim);
        if fr.on_hover_text("Search in this chat (Ctrl+F)").clicked() {
            self.find = if self.find.is_some() { None } else { Some(Find { focus: true, ..Default::default() }) };
        }
        if callable {
            for (i, (glyph, tip, video)) in [(icon::PHONE, "Voice call", false), (icon::VIDEO, "Video call", true)].into_iter().enumerate() {
                let b = Rect::from_center_size(pos2(head.right() - 132.0 - i as f32 * 46.0, head.center().y), vec2(40.0, 40.0));
                let r = ui.interact(b, Id::new(("call-btn-head", i)), Sense::click());
                hover_circle(ui, &r, b.center(), 20.0, pal.hover);
                ui.painter().text(b.center(), Align2::CENTER_CENTER, glyph, font(17.0), pal.dim);
                if r.on_hover_text(tip).clicked() {
                    actions.push(Action::Call(id.clone(), video));
                }
            }
        }
        // the search bar slides out from under the header
        let ft = ease(ui.ctx().animate_bool_with_time(Id::new(("find-bar", &id)), self.find.is_some(), anim_secs(0.16)));
        let find_h = (52.0 * ft).round();
        if find_h > 0.0 {
            let bar = Rect::from_min_size(pos2(head.left(), head.bottom() + 1.0), vec2(head.width(), find_h));
            self.find_bar(ui, bar, &id, actions);
        }

        // messages pinned for everyone: a click goes to the last one, then the one before
        let pins = self.store.chats[&id].pinned_now(now());
        let pin_h = if pins.is_empty() { 0.0 } else { 46.0 };
        if !pins.is_empty() {
            // a new pin starts over, so it is the one shown
            let pin_at = Id::new(("pin-at", &id, pins.last()));
            let at = ui.ctx().data(|d| d.get_temp::<usize>(pin_at)).unwrap_or(0) % pins.len();
            let pid = pins[pins.len() - 1 - at].clone();
            let r = Rect::from_min_size(pos2(head.left(), head.bottom() + 1.0 + find_h), vec2(head.width(), pin_h));
            let resp = ui.interact(r, Id::new("pin-bar"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            ui.painter().rect_filled(r, 0.0, pal.header);
            hover_rect(ui, &resp, r, 0.0, pal.selected);
            // one mark per pinned message, the shown one lit
            let step = (pin_h - 16.0) / pins.len() as f32;
            for i in 0..pins.len() {
                let m = Rect::from_min_size(pos2(r.left() + 14.0, r.top() + 8.0 + step * i as f32), vec2(3.0, step - 2.0));
                ui.painter().rect_filled(m, 1.5, if i == pins.len() - 1 - at { pal.accent } else { pal.dim.gamma_multiply(0.4) });
            }
            let p = ui.painter();
            p.text(pos2(r.left() + 36.0, r.center().y), Align2::CENTER_CENTER, icon::PIN, font(14.0), pal.dim);
            let c = &self.store.chats[&id];
            if let Some(m) = c.find(&pid).map(|i| &c.messages[i]) {
                let who = if m.from_me { "You".to_string() } else { self.store.person_name(if m.sender.is_empty() { &id } else { &m.sender }).trim_start_matches("~ ").to_string() };
                let g = bidi::galley(p, &format!("{who}: {}", self.preview(m)), font(14.0), pal.text, r.width() - 76.0, 1);
                let gy = r.center().y - g.size().y / 2.0;
                put(p, g, r.left() + 56.0, gy, pal.text);
            }
            p.hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, pal.line));
            if resp.clicked() {
                actions.push(Action::JumpTo(pid));
                ui.ctx().data_mut(|d| d.insert_temp(pin_at, at + 1));
            }
        }

        // composer (bottom up)
        self.fetch_draft_link(ui.ctx(), &id);
        let link_bar = self.editing.is_none() && self.drafts.get(&id).and_then(|d| self.draft_link(d)).is_some();
        let selecting = self.select.as_ref().is_some_and(|s| s.chat == id);
        let extra = if selecting {
            0.0
        } else {
            (if self.reply_to.is_some() || self.editing.is_some() { 64.0 } else { 0.0 }) + if link_bar { 64.0 } else { 0.0 }
        };
        // the composer's laid-out rows (wrapped lines too) from the last frame
        let draft_lines = if !selecting && self.drafts.get(&id).is_some_and(|d| !d.is_empty()) { self.composer_rows.clamp(1, 6) } else { 1 };
        let comp_h = 62.0 + (draft_lines as f32 - 1.0) * 20.0;
        let comp = Rect::from_min_max(pos2(rect.left(), rect.bottom() - comp_h - extra), rect.max);
        let msgs = Rect::from_min_max(pos2(rect.left(), head.bottom() + 1.0 + find_h + pin_h), pos2(rect.right(), comp.top()));
        ui.painter().rect_filled(msgs, 0.0, pal.chat_bg);
        self.draw_wallpaper(ui, msgs);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(msgs));
        // a chat fades in when opened, its messages rising a little into place
        let t = appear(ui.ctx(), Id::new(("chat-in", &id)), 0.22);
        child.multiply_opacity(t);
        let layer = child.layer_id();
        let from = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx());
        self.messages(&mut child, &id, is_group, actions);
        if t < 1.0 {
            let to = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx());
            shift_shapes(ui.ctx(), layer, from, to, vec2(0.0, 18.0 * (1.0 - t)));
        }
        if selecting && self.select.is_some() {
            self.select_bar(ui, comp, &id, actions);
        } else {
            self.composer(ui, comp, &id, actions);
        }
    }

    /// The search bar under the chat's header: Enter goes to the next older match,
    /// Shift+Enter to the newer one, Escape closes it.
    fn find_bar(&mut self, ui: &mut Ui, r: Rect, chat: &str, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(r).id_salt("find-bar"));
        ui.set_clip_rect(ui.clip_rect().intersect(r));
        ui.painter().rect_filled(r, 0.0, pal.header);
        let Some(mut f) = self.find.take() else { return };
        let top_layer = self.dialog.is_none() && self.viewer.is_none() && self.attach.is_none() && !self.menu_open;
        let id = Id::new(("bidi_edit", "find"));
        let (mut older, mut newer) = (false, false);
        if top_layer {
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                self.focus_composer = true;
                return;
            }
            if ui.memory(|m| m.has_focus(id)) {
                ui.input_mut(|i| {
                    newer = i.consume_key(egui::Modifiers::SHIFT, Key::Enter) || i.consume_key(egui::Modifiers::NONE, Key::ArrowDown);
                    older = i.consume_key(egui::Modifiers::NONE, Key::Enter) || i.consume_key(egui::Modifiers::NONE, Key::ArrowUp);
                });
            }
        }
        // (from the bottom, so it comes out from under the header)
        let cy = r.bottom() - 26.0;
        let button = |ui: &mut Ui, x: f32, ic: &str, salt: &str, tip: &str, on: bool| {
            let b = Rect::from_center_size(pos2(x, cy), vec2(34.0, 34.0));
            let resp = ui.interact(b, Id::new(("find", salt)), if on { Sense::click() } else { Sense::hover() });
            if on {
                hover_circle(ui, &resp, b.center(), 17.0, pal.selected);
            }
            ui.painter().text(b.center(), Align2::CENTER_CENTER, ic, font(13.0), if on { pal.dim } else { pal.dim.gamma_multiply(0.4) });
            resp.on_hover_text(tip).clicked()
        };
        let many = f.hits.len() > 1;
        let close = button(&mut ui, r.right() - 36.0, icon::CLOSE, "x", "Close (Esc)", true);
        newer |= button(&mut ui, r.right() - 72.0, icon::DOWN, "down", "Newer (Shift+Enter)", many);
        older |= button(&mut ui, r.right() - 108.0, icon::UP, "up", "Older (Enter)", many);
        let field = Rect::from_min_max(pos2(r.left() + 16.0, cy - 18.0), pos2(r.right() - 132.0, cy + 18.0));
        ui.painter().rect_filled(field, 18.0, if pal.dark { theme::hex(0x2a3942) } else { Color32::WHITE });
        ui.painter().text(pos2(field.left() + 20.0, cy), Align2::CENTER_CENTER, icon::SEARCH, font(13.5), pal.dim);
        // "2 of 14" at the end of the box
        let count = if f.q.trim().is_empty() {
            String::new()
        } else if f.hits.is_empty() {
            "No messages".to_string()
        } else {
            format!("{} of {}", f.at + 1, f.hits.len())
        };
        let cg = ui.painter().layout_no_wrap(count, font(12.5), pal.dim);
        let cw = cg.size().x;
        ui.painter().galley(pos2(field.right() - 14.0 - cw, cy - cg.size().y / 2.0), cg, pal.dim);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(field.left() + 40.0, field.top() + 6.0), pos2(field.right() - 24.0 - cw, field.bottom() - 2.0))));
        let (te, _) = bidi::text_edit(&mut child, &mut f.q, font(15.0), false, "find", |t| {
            t.frame(egui::Frame::NONE).hint_text("Search in this chat").desired_width(f32::INFINITY).margin(vec2(0.0, 5.0))
        });
        if std::mem::take(&mut f.focus) {
            te.request_focus();
        }
        let q = f.q.trim().to_lowercase();
        let total = self.store.chats.get(chat).map_or(0, |c| c.messages.len());
        if f.done != (q.clone(), total) {
            let typed = f.done.0 != q;
            let cur = f.hits.get(f.at).cloned();
            f.hits = match self.store.chats.get(chat) {
                Some(c) if !q.is_empty() => c
                    .messages
                    .iter()
                    .rev()
                    .filter(|m| !m.revoked && m.kind != Kind::System)
                    .filter(|m| m.text.to_lowercase().contains(&q) || m.media.as_ref().is_some_and(|md| md.file_name.to_lowercase().contains(&q)))
                    .map(|m| m.id.clone())
                    .collect(),
                _ => vec![],
            };
            // a message that just came in doesn't move you off the match you're at
            f.at = if typed { 0 } else { cur.and_then(|c| f.hits.iter().position(|h| *h == c)).unwrap_or(0) };
            f.done = (q, total);
            if let Some(h) = f.hits.first().filter(|_| typed) {
                actions.push(Action::JumpTo(h.clone()));
            }
            ui.ctx().request_repaint();
        } else if (older || newer) && !f.hits.is_empty() {
            let n = f.hits.len();
            f.at = if older { (f.at + 1) % n } else { (f.at + n - 1) % n };
            actions.push(Action::JumpTo(f.hits[f.at].clone()));
            te.request_focus();
        }
        if close {
            self.focus_composer = true;
        } else {
            self.find = Some(f);
        }
    }

    /// Fetches the info panel's data (or makes some up in the demo).
    fn load_info(&mut self, chat: &str) {
        match &self.conn {
            Some(c) => c.chat_info(chat.to_string()),
            None => {
                let mut info = ChatInfo::default();
                if let Some(c) = self.store.chats.get(chat) {
                    if c.is_group() {
                        info.description = "Family stuff: dinners, birthdays and photos of the dog.".into();
                        let mut seen: Vec<String> = vec![];
                        for m in &c.messages {
                            if !m.sender.is_empty() && !seen.contains(&m.sender) {
                                seen.push(m.sender.clone());
                            }
                        }
                        info.members = seen.into_iter().enumerate().map(|(i, s)| (s, i == 0)).collect();
                        info.members.push((self.store.me.clone(), true));
                    } else {
                        info.about = "Hey there! I am using WhatsApp.".into();
                    }
                }
                self.infos.insert(chat.to_string(), info);
            }
        }
    }

    /// Chats and contacts to pick from (forwarding): recent chats first, and how many those are.
    fn chat_choices(&self) -> (Vec<(String, String)>, usize) {
        let mut v: Vec<(String, String)> = self
            .store
            .sorted_ids()
            .into_iter()
            .filter(|id| !id.ends_with("@newsletter") && id != "status@broadcast" && !self.store.chats[id].hidden)
            .map(|id| {
                let n = self.store.chat_name(&self.store.chats[&id]);
                (id, n)
            })
            .collect();
        let recent = v.len();
        let have: HashSet<String> = v.iter().map(|(j, _)| j.clone()).collect();
        v.extend(self.contact_list("").into_iter().filter(|(j, _)| !have.contains(j)));
        (v, recent)
    }

    /// Your contacts (by name), filtered by a search.
    fn contact_list(&self, q: &str) -> Vec<(String, String)> {
        let q = q.trim().to_lowercase();
        let digits: String = q.chars().filter(|c| c.is_ascii_digit()).collect();
        let mut v: Vec<(String, String)> = self
            .store
            .contacts
            .iter()
            .filter(|(jid, c)| jid.ends_with("@s.whatsapp.net") && !self.store.is_me(jid) && (!c.name.is_empty() || !c.push_name.is_empty()))
            .map(|(jid, _)| (jid.clone(), self.store.person_name(jid).trim_start_matches("~ ").to_string()))
            .filter(|(jid, n)| q.is_empty() || n.to_lowercase().contains(&q) || (digits.len() >= 3 && jid.contains(&digits)))
            .collect();
        v.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
        v
    }

    fn new_group(&mut self) {
        let items = self.contact_list("");
        self.dialog = Some(Dialog::Pick(Picker::new(Pick::NewGroup, items, 0)));
    }

    /// The new chat and starred messages panels (in place of the chat list).
    fn side_panel(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let rect = ui.max_rect();
        let head = Rect::from_min_size(rect.min, vec2(rect.width(), 64.0));
        let title = match self.side {
            Side::NewChat if self.new_call => "New call",
            Side::NewChat => "New chat",
            Side::Page(p) => p.title(),
            _ => "Starred messages",
        };
        let back = self.panel_head(ui, rect, title, true);
        if back || (self.dialog.is_none() && !self.menu_open && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))) {
            // Blocked contacts goes back to Privacy, the rest to what the rail shows
            self.side = if self.side == Side::Page(Page::Blocked) { Side::Page(Page::Privacy) } else { Side::Chats };
            return;
        }
        if let Side::Page(p) = self.side {
            self.settings_page(ui, Rect::from_min_max(pos2(rect.left(), head.bottom()), rect.max), p, actions);
            return;
        }
        if self.side == Side::Starred {
            let mut v: Vec<(i64, String, String)> = vec![];
            for c in self.store.chats.values().filter(|c| self.starred_chat.as_ref().is_none_or(|s| *s == c.id)) {
                for m in c.messages.iter().filter(|m| m.starred && !m.revoked) {
                    v.push((m.ts, c.id.clone(), m.id.clone()));
                }
            }
            v.sort_by(|a, b| b.0.cmp(&a.0));
            let list = Rect::from_min_max(pos2(rect.left(), head.bottom()), rect.max);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
            if v.is_empty() {
                child.painter().text(pos2(list.center().x, list.top() + 60.0), Align2::CENTER_CENTER, "Right-click a message → Star to keep it here", font(14.0), pal.dim);
                return;
            }
            egui::ScrollArea::vertical().id_salt("starred").auto_shrink([false, false]).show(&mut child, |ui| {
                for (_, c, m) in &v {
                    self.message_row(ui, c, m, "", actions);
                }
            });
            return;
        }
        // new chat: search, New group, contacts
        let sb = Rect::from_min_size(pos2(rect.left() + 14.0, head.bottom() + 2.0), vec2(rect.width() - 28.0, 38.0));
        ui.painter().rect_filled(sb, 19.0, pal.field);
        ui.painter().text(pos2(sb.left() + 20.0, sb.center().y), Align2::CENTER_CENTER, icon::SEARCH, font(14.0), pal.dim);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(sb.left() + 40.0, sb.top() + 7.0), pos2(sb.right() - 14.0, sb.bottom() - 2.0))));
        let (sr, _) = bidi::text_edit(&mut child, &mut self.contact_q, font(15.0), false, "contact-search", |t| {
            t.frame(egui::Frame::NONE).hint_text("Search name or number").desired_width(f32::INFINITY).margin(vec2(0.0, 5.0))
        });
        if ui.ctx().cumulative_frame_nr() % 2 == 0 && !sr.has_focus() && self.contact_q.is_empty() && self.dialog.is_none() {
            sr.request_focus();
        }
        let list = Rect::from_min_max(pos2(rect.left(), sb.bottom() + 8.0), rect.max);
        let q = self.contact_q.clone();
        let contacts = self.contact_list(&q);
        let number = number_jid(&q, &self.store.me).filter(|j| !contacts.iter().any(|(c, _)| c == j));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
        let mut group = false;
        egui::ScrollArea::vertical().id_salt("contacts").auto_shrink([false, false]).show(&mut child, |ui| {
            if q.is_empty() && !self.new_call {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::click());
                let inner = r.shrink2(vec2(8.0, 0.0));
                hover_rect(ui, &resp, inner, 8.0, pal.hover);
                let c = pos2(inner.left() + 33.0, r.center().y);
                ui.painter().circle_filled(c, 24.0, pal.accent);
                ui.painter().text(c, Align2::CENTER_CENTER, icon::PEOPLE, font(19.0), if pal.dark { theme::hex(0x111b21) } else { Color32::WHITE });
                ui.painter().text(pos2(c.x + 39.0, r.center().y), Align2::LEFT_CENTER, "New group", font(16.5), pal.text);
                group = resp.clicked();
            }
            if let Some(jid) = &number {
                self.person_row(ui, jid, &format!("Message {}", crate::store::pretty_number(jid)), "Not in your contacts", actions);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label(egui::RichText::new(if contacts.is_empty() { "No contacts found" } else { "Contacts on WhatsApp" }).font(font(14.5)).color(pal.accent));
            });
            ui.add_space(4.0);
            let row_h = 72.0;
            // only the rows in view are drawn: a phone book can have thousands
            let top = ui.cursor().top();
            let clip = ui.clip_rect();
            let first = (((clip.top() - top) / row_h).floor().max(0.0)) as usize;
            let last = ((((clip.bottom() - top) / row_h).ceil()) as usize + 1).min(contacts.len());
            ui.add_space(first.min(contacts.len()) as f32 * row_h);
            for (jid, name) in contacts.iter().take(last).skip(first) {
                let sub = self.infos.get(jid).map(|i| i.about.clone()).filter(|a| !a.is_empty()).unwrap_or_else(|| crate::store::pretty_number(jid));
                if self.new_call {
                    self.call_person_row(ui, jid, name, &sub, actions);
                } else {
                    self.person_row(ui, jid, name, &sub, actions);
                }
            }
            ui.add_space(contacts.len().saturating_sub(last.max(first)) as f32 * row_h);
        });
        if group {
            self.new_group();
        }
    }

    /// Status updates of the last 24 hours by person: yours first, then newest first.
    fn status_people(&self) -> Vec<StatusPerson> {
        let Some(c) = self.store.chats.get(STATUS) else { return vec![] };
        let since = now() - 86400;
        let mut out: Vec<StatusPerson> = vec![];
        for m in c.messages.iter().filter(|m| m.ts > since && !m.revoked && !m.waiting) {
            let shows = match m.kind {
                Kind::Text => !m.text.trim().is_empty(),
                Kind::Image | Kind::Video | Kind::Gif => m.media.is_some(),
                _ => false,
            };
            let who = if m.from_me { String::new() } else { self.store.canon(&m.sender) };
            if !shows || (!m.from_me && who.is_empty()) {
                continue;
            }
            let seen = m.from_me || m.status >= Status::Read;
            match out.iter_mut().find(|p| p.who == who) {
                Some(p) => {
                    p.ids.push(m.id.clone());
                    p.seen.push(seen);
                    p.last = p.last.max(m.ts);
                }
                None => out.push(StatusPerson { who, ids: vec![m.id.clone()], seen: vec![seen], last: m.ts }),
            }
        }
        out.sort_by_key(|p| (!p.who.is_empty(), std::cmp::Reverse(p.last)));
        out
    }

    /// The Status list: yours, then recent updates, then ones you've seen.
    fn status_list(&mut self, ui: &mut Ui, list: Rect) {
        let pal = self.pal;
        let people = self.status_people();
        let mine = people.iter().find(|p| p.who.is_empty());
        let others: Vec<&StatusPerson> = people.iter().filter(|p| !p.who.is_empty()).collect();
        let recent: Vec<&StatusPerson> = others.iter().copied().filter(|p| p.seen.iter().any(|s| !s)).collect();
        let viewed: Vec<&StatusPerson> = others.iter().copied().filter(|p| p.seen.iter().all(|s| *s)).collect();
        let mut start: Option<Vec<String>> = None;
        let mut add = false;
        let today = Local::now().date_naive();
        // add a status: text, or photos and videos
        let ab = Rect::from_center_size(pos2(list.right() - 30.0, list.top() - 32.0), vec2(38.0, 38.0));
        let ar = ui.interact(ab, Id::new("add-status"), Sense::click());
        hover_circle(ui, &ar, ab.center(), 19.0, pal.hover);
        ui.painter().text(ab.center(), Align2::CENTER_CENTER, icon::ADD, font(16.0), pal.text);
        let ar = ar.on_hover_text("Add status");
        let (mut add_text, mut add_media) = (false, false);
        egui::Popup::menu(&ar).show(|ui| {
            ui.set_min_width(200.0);
            if panels::mi_tint(ui, icon::EDIT, theme::hex(0x00a884), "Text").clicked() {
                add_text = true;
            }
            if panels::mi_tint(ui, icon::PHOTO, theme::hex(0x007bfc), "Photos & videos").clicked() {
                add_media = true;
            }
        });
        // a row: the avatar in a ring with a piece per update, the name, when
        let row = |ui: &mut Ui, me: &mut Self, jid: &str, name: &str, sub: &str, seen: &[bool]| -> bool {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::click());
            if !ui.is_rect_visible(r) {
                return false;
            }
            let inner = r.shrink2(vec2(8.0, 0.0));
            if !seen.is_empty() {
                hover_rect(ui, &resp, inner, 8.0, pal.hover);
            }
            let c = pos2(inner.left() + 33.0, r.center().y);
            let av_name = if jid == me.store.me { me.store.my_name.clone() } else { name.to_string() };
            me.draw_avatar(ui, Rect::from_center_size(c, vec2(42.0, 42.0)), jid, &av_name);
            if !seen.is_empty() {
                status_ring(ui.painter(), c, 25.5, seen, theme::hex(0x25d366), pal.dim.gamma_multiply(0.6));
            }
            let p = ui.painter();
            let x0 = c.x + 39.0;
            let w = (inner.right() - 12.0 - x0).max(10.0);
            put(p, bidi::galley(p, name, font(16.5), pal.text, w, 1), x0, r.top() + 13.0, pal.text);
            put(p, bidi::galley(p, sub, font(14.0), pal.dim, w, 1), x0, r.top() + 38.0, pal.dim);
            !seen.is_empty() && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
        };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
        egui::ScrollArea::vertical().id_salt("status-list").auto_shrink([false, false]).show(&mut child, |ui| {
            let me_jid = self.store.me.clone();
            let sub = match mine {
                Some(p) => format!("{} · {}", if p.ids.len() == 1 { "1 update".to_string() } else { format!("{} updates", p.ids.len()) }, fmt_when(p.last, today)),
                None => "Post a status from your phone".to_string(),
            };
            let seen_mine = mine.map(|p| p.seen.clone()).unwrap_or_default();
            if row(ui, self, &me_jid, "My status", &sub, &seen_mine) {
                start = Some(vec![String::new()]);
            }
            if mine.is_none() {
                // nothing posted: the row adds one
                let r = ui.min_rect();
                let hit = Rect::from_min_max(pos2(r.left(), r.top()), pos2(r.right(), r.top() + 72.0));
                if ui.interact(hit, Id::new("my-status-add"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    add = true;
                }
                let c = pos2(r.left() + 8.0 + 33.0 + 15.0, r.top() + 36.0 + 15.0);
                ui.painter().circle_filled(c, 9.0, pal.panel);
                ui.painter().circle_filled(c, 7.5, pal.accent);
                ui.painter().text(c, Align2::CENTER_CENTER, icon::ADD, font(8.0), pal.on_accent);
            }
            for (title, list) in [("Recent updates", &recent), ("Viewed updates", &viewed)] {
                if list.is_empty() {
                    continue;
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    ui.label(egui::RichText::new(title).font(font(14.5)).color(pal.accent));
                });
                ui.add_space(4.0);
                for (i, p) in list.iter().enumerate() {
                    let name = self.store.person_name(&p.who).trim_start_matches("~ ").to_string();
                    if row(ui, self, &p.who, &name, &fmt_when(p.last, today), &p.seen) {
                        // their updates, then the next people's in this list
                        start = Some(list[i..].iter().map(|p| p.who.clone()).collect());
                    }
                }
            }
            if others.is_empty() {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new("No status updates from your contacts in the last 24 hours").font(font(14.0)).color(pal.dim));
                });
            }
        });
        if let Some(people) = start {
            self.start_story(people);
        }
        if add || add_text {
            self.status_text = Some((String::new(), (now() as usize) % STATUS_COLORS.len()));
        }
        if add_media {
            *self.stage_for.lock().unwrap() = Some(STATUS.to_string());
            let owner = crate::sys::own_window();
            let stage_for = self.stage_for.clone();
            self.stage_async(move || {
                let files = crate::sys::pick_media(owner);
                if files.is_empty() {
                    *stage_for.lock().unwrap() = None;
                }
                (!files.is_empty()).then(|| media::stage_files(files))
            });
        }
    }

    fn start_story(&mut self, people: Vec<String>) {
        let mut st = Story { people, who: 0, ids: vec![], at: 0, t: 0.0, tick: None, paused: false, opened: None, marked: None, reply: String::new(), esc: false, viewers: false };
        if self.story_load(&mut st, false) {
            self.story = Some(st);
        }
    }

    /// Loads the updates of `st.people[st.who]`, at their first unseen one (or the last one
    /// when going back). False if they have none any more.
    fn story_load(&self, st: &mut Story, from_end: bool) -> bool {
        let Some(who) = st.people.get(st.who) else { return false };
        let Some(p) = self.status_people().into_iter().find(|p| p.who == *who) else { return false };
        st.at = if from_end { p.ids.len() - 1 } else { p.seen.iter().position(|s| !s).unwrap_or(0) };
        st.ids = p.ids;
        st.t = 0.0;
        st.opened = None;
        true
    }

    /// The next update; past the last one, the next person's; past everyone, closes.
    fn story_step(&mut self, forward: bool) {
        let Some(mut st) = self.story.take() else { return };
        st.t = 0.0;
        st.opened = None;
        st.reply.clear();
        st.viewers = false;
        if forward {
            if st.at + 1 < st.ids.len() {
                st.at += 1;
            } else {
                loop {
                    st.who += 1;
                    if st.who >= st.people.len() {
                        self.viewer = None;
                        return;
                    }
                    if self.story_load(&mut st, false) {
                        break;
                    }
                }
            }
        } else if st.at > 0 {
            st.at -= 1;
        } else if st.who > 0 {
            let back = st.who;
            st.who -= 1;
            if !self.story_load(&mut st, true) {
                st.who = back;
            }
        }
        self.story = Some(st);
    }

    /// The status update showing: full screen, with a bar per update, who and when, the
    /// caption and a reply box. Photos and videos load and play in the viewer underneath.
    // ------------------------------------------------------------------ calls

    /// Calls `chat` (a person), with your camera on for `video`.
    fn start_call(&mut self, chat: String, video: bool) {
        if self.call.is_some() {
            self.notice("You're already on a call");
            return;
        }
        if chat.ends_with("@g.us") || chat == STATUS || chat.ends_with("@broadcast") {
            self.notice("Group calls aren't supported yet");
            return;
        }
        if self.store.is_me(&chat) {
            return;
        }
        if !self.demo && (!self.connected || self.conn.is_none()) {
            self.notice("Not connected to WhatsApp right now");
            return;
        }
        let (audio, ends) = match crate::call::CallAudio::open(true, crate::call::Tone::None) {
            Ok((a, Some(e))) => (a, e),
            Ok(_) => return,
            Err(e) => {
                self.notice(e);
                return;
            }
        };
        let mut call = Call::new(String::new(), chat.clone(), None, false, video, CallState::Calling, self.demo);
        call.audio = Some(audio);
        let video_ends = if video { self.open_video(&mut call) } else { None };
        if let Some(c) = self.conn.as_ref().filter(|_| !self.demo) {
            c.place_call(chat, ends, video_ends);
        }
        self.call = Some(call);
    }

    /// Turns the camera on for `call`: the ends for the call, or None (no video) when the
    /// picture can't be shown. Without a camera they get no picture from you, but you see theirs.
    fn open_video(&mut self, call: &mut Call) -> Option<crate::net::VideoEnds> {
        let wake = self.wake.clone();
        if call.demo {
            // the test camera through the real encoder and decoder stands in for them
            match crate::camera::loopback(wake) {
                Ok((cam, peer)) => {
                    call.camera = Some(cam);
                    call.peer = Some(peer);
                    // "their" picture comes once they answer
                    call.peer_on = call.state == CallState::Active;
                }
                Err(e) => self.notice(e),
            }
            return None;
        }
        let source = match crate::camera::Camera::open(wake.clone()) {
            Ok((cam, rx)) => {
                call.camera = Some(cam);
                rx
            }
            Err(e) => {
                self.notice(e);
                let (tx, rx) = whatsapp_rust::async_channel::bounded(1);
                call.no_camera = Some(tx);
                rx
            }
        };
        match crate::camera::PeerVideo::start(wake) {
            Ok((peer, sink)) => {
                call.peer = Some(peer);
                Some(crate::net::VideoEnds { source, sink })
            }
            Err(e) => {
                self.notice(e);
                call.camera = None;
                None
            }
        }
    }

    /// Answers the call ringing, with your camera on for `video`.
    fn answer_call(&mut self, video: bool) {
        let Some(mut call) = self.call.take() else { return };
        if call.state != CallState::Incoming {
            self.call = Some(call);
            return;
        }
        crate::sys::hide_call_notification();
        // the ringtone stops
        call.audio = None;
        let (audio, ends) = match crate::call::CallAudio::open(true, crate::call::Tone::None) {
            Ok((a, Some(e))) => (a, e),
            Ok(_) => return,
            Err(e) => {
                self.notice(e);
                if let Some(c) = self.conn.as_ref().filter(|_| !call.demo) {
                    c.decline_call(call.id.clone());
                }
                return;
            }
        };
        call.audio = Some(audio);
        call.state = CallState::Connecting;
        call.since = Instant::now();
        call.video = video;
        call.small = false;
        let video_ends = if video { self.open_video(&mut call) } else { None };
        if let Some(c) = self.conn.as_ref().filter(|_| !call.demo) {
            c.answer_call(call.id.clone(), ends, video_ends);
        }
        self.call = Some(call);
    }

    fn decline_call(&mut self) {
        let Some(call) = self.call.as_ref().filter(|c| c.state == CallState::Incoming) else { return };
        if let Some(c) = self.conn.as_ref().filter(|_| !call.demo) {
            c.decline_call(call.id.clone());
        }
        crate::sys::hide_call_notification();
        let (chat, video, id) = (call.chat.clone(), call.video, call.id.clone());
        self.call_log(&chat, false, video, "Declined", &id);
        self.end_call_ui("Declined");
    }

    fn hang_up(&mut self) {
        let Some(call) = self.call.as_ref().filter(|c| c.state != CallState::Ended) else { return };
        if call.state == CallState::Incoming {
            self.decline_call();
            return;
        }
        if let Some(c) = self.conn.as_ref().filter(|_| !call.demo) {
            c.hang_up();
        }
        let (chat, video, id, out) = (call.chat.clone(), call.video, call.id.clone(), !call.incoming);
        let what = match call.talking {
            Some(t) => crate::kinds::length(t.elapsed().as_secs() as i64),
            None if out => "Cancelled".into(),
            None => "Couldn't connect".into(),
        };
        self.call_log(&chat, out, video, &what, &id);
        self.end_call_ui("Call ended");
    }

    fn mute_call(&mut self) {
        let Some(call) = self.call.as_mut() else { return };
        call.muted = !call.muted;
        if let Some(a) = &call.audio {
            a.set_muted(call.muted);
        }
        if let Some(c) = self.conn.as_ref().filter(|_| !call.demo) {
            c.mute_call(call.muted);
        }
    }

    /// Your camera on or off during a call.
    fn toggle_camera(&mut self) {
        let Some(mut call) = self.call.take() else { return };
        if call.camera.is_some() || call.no_camera.is_some() {
            call.camera = None;
            call.no_camera = None;
            call.own_tex = None;
            if call.demo {
                call.peer = None;
                call.peer_on = false;
                call.peer_tex = None;
            } else if let Some(c) = &self.conn {
                c.call_video(None);
            }
        } else {
            call.peer_asks = false;
            let ends = self.open_video(&mut call);
            if let (Some(e), Some(c)) = (ends, self.conn.as_ref().filter(|_| !call.demo)) {
                c.call_video(Some(e));
            }
        }
        self.call = Some(call);
    }

    /// The call's screen shows how it ended, a moment, then closes.
    fn end_call_ui(&mut self, why: &str) {
        let Some(call) = self.call.as_mut() else { return };
        let rang = call.state != CallState::Incoming;
        call.state = CallState::Ended;
        call.ended = Some((Instant::now(), why.to_string()));
        call.camera = None;
        call.no_camera = None;
        call.peer = None;
        call.peer_asks = false;
        match (&call.audio, rang) {
            (Some(a), true) => a.set_tone(crate::call::Tone::Ended),
            _ => call.audio = None,
        }
    }

    /// The call's line in its chat ("📞 Voice call · 2:31", "📞 Missed voice call").
    fn call_log(&mut self, chat: &str, from_me: bool, video: bool, what: &str, id: &str) {
        let secs = self.call.as_ref().filter(|c| c.chat == chat).and_then(|c| c.talking).map_or(0, |t| t.elapsed().as_secs() as i64);
        let result = match what {
            "Missed" => crate::store::CallResult::Missed,
            "Declined" => crate::store::CallResult::Declined,
            "No answer" => crate::store::CallResult::NoAnswer,
            "Couldn't connect" => crate::store::CallResult::Failed,
            "Answered on another device" => crate::store::CallResult::Elsewhere,
            _ => crate::store::CallResult::Connected,
        };
        let rec = crate::store::CallRec { id: id.to_string(), peer: chat.to_string(), from_me, video, result, secs: if result == crate::store::CallResult::Connected { secs } else { 0 }, ts: now() };
        self.store.add_call(rec);
        let (icon, kind) = if video { ("🎥", "video call") } else { ("📞", "voice call") };
        let text = if what == "Missed" { format!("{icon} Missed {kind}") } else { format!("{icon} {}{} · {what}", kind[..1].to_uppercase(), &kind[1..]) };
        let id = format!("CALL-{}", if id.is_empty() { format!("{}", now()) } else { id.to_string() });
        let m = Msg { id, from_me, ts: now(), kind: Kind::System, text, status: Status::Read, ..Default::default() };
        self.store.chat(chat).upsert(m);
        self.store.dirty = true;
        // it shows at the bottom of the open chat, like a new message
        if self.open.as_deref() == Some(chat) && self.at_bottom {
            self.stick_bottom = true;
        }
    }

    fn on_call(&mut self, ctx: &egui::Context, c: crate::net::CallNet) {
        use crate::net::{CallNet, End, Phase as P};
        match c {
            CallNet::Incoming { id, from, group, video } => {
                let from = self.store.canon(&from);
                if self.call.is_some() {
                    // one call at a time, like the phone
                    if let Some(conn) = &self.conn {
                        conn.decline_call(id.clone());
                    }
                    self.call_log(&from, false, video, "Missed", &id);
                    return;
                }
                let quiet = !self.settings.notifications || crate::sys::quiet_label().is_some();
                let tone = if quiet { crate::call::Tone::None } else { crate::call::Tone::Ringtone };
                let mut call = Call::new(id.clone(), from.clone(), group, true, video, CallState::Incoming, false);
                call.audio = crate::call::CallAudio::open(false, tone).ok().map(|(a, _)| a);
                self.call = Some(call);
                if !ctx.input(|i| i.focused) {
                    let name = self.store.person_name(&from).trim_start_matches("~ ").to_string();
                    crate::sys::notify_call(&name, if video { "Incoming video call" } else { "Incoming voice call" }, &id);
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
                }
            }
            CallNet::Placed { id } => {
                if let Some(c) = self.call.as_mut().filter(|c| c.id.is_empty() && !c.incoming) {
                    c.id = id;
                }
            }
            CallNet::Phase { id, phase } => {
                let Some(c) = self.call.as_mut().filter(|c| c.id == id && c.state != CallState::Ended) else { return };
                let (state, tone) = match phase {
                    P::Calling => (CallState::Calling, crate::call::Tone::None),
                    P::Ringing => (CallState::Ringing, crate::call::Tone::Ringback),
                    P::Connecting => (CallState::Connecting, crate::call::Tone::None),
                    P::Active => (CallState::Active, crate::call::Tone::None),
                };
                if state == CallState::Active && c.talking.is_none() {
                    c.talking = Some(Instant::now());
                }
                c.state = state;
                if let Some(a) = &c.audio {
                    a.set_tone(tone);
                }
            }
            CallNet::PeerVideo { on, asks } => {
                if let Some(c) = self.call.as_mut().filter(|c| c.state != CallState::Ended) {
                    c.peer_on = on;
                    c.peer_asks = asks && c.camera.is_none() && c.no_camera.is_none();
                    if !on {
                        c.peer_tex = None;
                    }
                }
            }
            CallNet::Ended { id, end } => {
                let Some(c) = self.call.as_ref().filter(|c| c.id == id && c.state != CallState::Ended) else { return };
                let (chat, out, video) = (c.chat.clone(), !c.incoming, c.video);
                let talked = c.talking.map(|t| crate::kinds::length(t.elapsed().as_secs() as i64));
                if let End::Failed(why) = &end
                    && !why.is_empty()
                {
                    self.notice(format!("The call didn't connect: {why}"));
                }
                let (log, shown) = match (end, talked) {
                    (End::Done, Some(t)) => (t, "Call ended"),
                    (End::Declined, _) => ("Declined".to_string(), "Declined"),
                    (End::Failed(_), _) => ("Couldn't connect".to_string(), "Couldn't connect"),
                    (_, _) if out => ("No answer".to_string(), "No answer"),
                    _ => ("Couldn't connect".to_string(), "Call ended"),
                };
                self.call_log(&chat, out, video, &log, &id);
                self.end_call_ui(shown);
            }
            CallNet::Missed { id, from, video } => {
                let from = self.store.canon(&from);
                let here = self.call.as_ref().is_some_and(|c| c.id == id && c.state == CallState::Incoming);
                self.call_log(&from, false, video, "Missed", &id);
                if here {
                    crate::sys::hide_call_notification();
                    self.end_call_ui("Missed call");
                }
                if self.settings.notifications && crate::sys::quiet_label().is_none() && !self.store.chats.get(&from).is_some_and(|c| c.muted(now())) {
                    let name = self.store.person_name(&from).trim_start_matches("~ ").to_string();
                    crate::sys::notify(&name, if video { "Missed video call" } else { "Missed voice call" }, &from, false);
                }
            }
            CallNet::Elsewhere { id, answered } => {
                let Some(c) = self.call.as_ref().filter(|c| c.id == id && c.state == CallState::Incoming) else { return };
                let (chat, video) = (c.chat.clone(), c.video);
                crate::sys::hide_call_notification();
                self.call_log(&chat, false, video, if answered { "Answered on another device" } else { "Declined" }, &id);
                self.end_call_ui(if answered { "Answered on another device" } else { "Declined" });
            }
            CallNet::Failed { error } => {
                self.notice(error);
                let stuck = self.call.as_ref().is_some_and(|c| !c.incoming && c.id.is_empty() && c.state == CallState::Calling);
                if stuck {
                    let (chat, video) = self.call.as_ref().map(|c| (c.chat.clone(), c.video)).unwrap_or_default();
                    self.call_log(&chat, true, video, "Couldn't connect", "");
                    self.end_call_ui("Couldn't connect");
                }
            }
        }
    }

    /// A pretend call for the demo (and the VM tests): `--ring` rings in a few seconds,
    /// `--ring-video` as a video call.
    fn demo_call_tick(&mut self) {
        let args: Vec<String> = std::env::args().collect();
        static DEMO_T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        static RUNG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let ring = args.iter().any(|a| a == "--ring" || a == "--ring-video");
        if self.demo && ring && self.call.is_none() && DEMO_T0.get_or_init(Instant::now).elapsed() > Duration::from_secs(2) && !RUNG.swap(true, std::sync::atomic::Ordering::Relaxed) {
            let dana = crate::demo::dana();
            let video = args.iter().any(|a| a == "--ring-video");
            let mut call = Call::new("DEMOCALL".into(), dana, None, true, video, CallState::Incoming, true);
            call.audio = crate::call::CallAudio::open(false, crate::call::Tone::Ringtone).ok().map(|(a, _)| a);
            self.call = Some(call);
        }
        let Some(c) = self.call.as_mut().filter(|c| c.demo && c.state != CallState::Ended) else { return };
        let t = c.since.elapsed().as_secs_f32();
        let next = match c.state {
            CallState::Calling if t > 1.0 => Some((CallState::Ringing, crate::call::Tone::Ringback)),
            CallState::Ringing if t > 3.5 => Some((CallState::Active, crate::call::Tone::None)),
            CallState::Connecting if t > 0.8 => Some((CallState::Active, crate::call::Tone::None)),
            _ => None,
        };
        if let Some((s, tone)) = next {
            c.state = s;
            if s == CallState::Active {
                c.talking = Some(Instant::now());
                c.peer_on = c.peer.is_some();
            }
            if let Some(a) = &c.audio {
                a.set_tone(tone);
            }
        }
    }

    /// Fresh pictures from the camera and the other person into their textures.
    fn call_textures(&mut self, ctx: &egui::Context) {
        let Some(c) = self.call.as_mut() else { return };
        let pairs = [(c.peer.as_ref().map(|p| p.picture.clone()), &mut c.peer_tex, "call-peer"), (c.camera.as_ref().map(|p| p.preview.clone()), &mut c.own_tex, "call-own")];
        for (pic, slot, name) in pairs {
            let Some(pic) = pic else {
                *slot = None;
                continue;
            };
            let Ok(mut p) = pic.lock() else { continue };
            if slot.as_ref().is_some_and(|(s, _)| *s == p.seq) {
                continue;
            }
            let seq = p.seq;
            let Some(img) = p.img.take() else { continue };
            match slot {
                Some((s, t)) => {
                    t.set(img, TextureOptions::LINEAR);
                    *s = seq;
                }
                None => *slot = Some((seq, ctx.load_texture(name, img, TextureOptions::LINEAR))),
            }
        }
    }

    fn call_ui(&mut self, ctx: &egui::Context) {
        self.demo_call_tick();
        // answered or declined in its notification
        let picked = std::mem::take(&mut *crate::sys::TOAST_CALLS.lock().unwrap());
        for (id, answer) in picked {
            if self.call.as_ref().is_some_and(|c| c.id == id && c.state == CallState::Incoming) {
                if answer {
                    crate::sys::TRAY_SHOW.store(true, std::sync::atomic::Ordering::SeqCst);
                    let video = self.call.as_ref().is_some_and(|c| c.video);
                    self.answer_call(video);
                } else {
                    self.decline_call();
                }
            }
        }
        let Some(call) = self.call.as_ref() else { return };
        if call.ended.as_ref().is_some_and(|(t, _)| t.elapsed() > Duration::from_millis(1700)) {
            self.call = None;
            return;
        }
        self.call_textures(ctx);
        ctx.request_repaint_after(Duration::from_millis(200));
        let Some(call) = self.call.as_ref() else { return };
        let (state, small) = (call.state, call.small);
        let mut act = CallAct::None;
        if state == CallState::Incoming {
            self.incoming_call_ui(ctx, &mut act);
        } else if small {
            self.call_pill_ui(ctx, &mut act);
        } else {
            self.call_screen_ui(ctx, &mut act);
        }
        match act {
            CallAct::None => {}
            CallAct::Answer(video) => self.answer_call(video),
            CallAct::Decline => self.decline_call(),
            CallAct::HangUp => self.hang_up(),
            CallAct::Mute => self.mute_call(),
            CallAct::Camera => self.toggle_camera(),
            CallAct::Small(s) => {
                if let Some(c) = self.call.as_mut() {
                    c.small = s;
                }
            }
            CallAct::NotNow => {
                if let Some(c) = self.call.as_mut() {
                    c.peer_asks = false;
                }
            }
        }
    }

    fn call_names(&self, c: &Call) -> (String, String) {
        let name = self.store.person_name(&c.chat).trim_start_matches("~ ").to_string();
        let status = match (&c.ended, c.state) {
            (Some((_, why)), _) => why.clone(),
            (_, CallState::Incoming) => match &c.group {
                Some(g) => format!("Group {} · {}", if c.video { "video call" } else { "voice call" }, self.store.chats.get(g).map(|ch| self.store.chat_name(ch)).unwrap_or_default()),
                None => if c.video { "WhatsApp video call" } else { "WhatsApp voice call" }.into(),
            },
            (_, CallState::Calling) => "Calling…".into(),
            (_, CallState::Ringing) => "Ringing…".into(),
            (_, CallState::Connecting) => "Connecting…".into(),
            (_, CallState::Active) => c.talking.map(|t| crate::kinds::length(t.elapsed().as_secs() as i64)).unwrap_or_default(),
            (_, CallState::Ended) => "Call ended".into(),
        };
        (name, status)
    }

    /// A call coming in: a card at the top, over whatever is open.
    fn incoming_call_ui(&mut self, ctx: &egui::Context, act: &mut CallAct) {
        let Some(c) = self.call.as_ref() else { return };
        let (name, status) = self.call_names(c);
        let (chat, video, since) = (c.chat.clone(), c.video, c.since);
        let screen = ctx.content_rect();
        let t = ease((since.elapsed().as_secs_f32() / anim_secs(0.25).max(0.001)).min(1.0));
        let card = Rect::from_center_size(pos2(screen.center().x, screen.top() + 24.0 + 84.0 - 30.0 * (1.0 - t)), vec2(400.0, 168.0));
        let dark = theme::hex(0x1f2c34);
        egui::Area::new(Id::new("call-in")).fixed_pos(screen.min).order(egui::Order::Tooltip).show(ctx, |ui| {
            ui.set_min_size(screen.size());
            ui.multiply_opacity(t);
            let p = ui.painter();
            for i in 1..=10 {
                p.rect_filled(card.expand(i as f32), 16.0 + i as f32, Color32::from_black_alpha(10));
            }
            p.rect_filled(card, 16.0, dark);
            // the picture, with rings going out from it while it rings
            let ac = pos2(card.left() + 52.0, card.top() + 56.0);
            let k = (since.elapsed().as_secs_f32() / 1.4).fract();
            p.circle_stroke(ac, 32.0 + 14.0 * k, Stroke::new(2.0, theme::hex(0x25d366).gamma_multiply(1.0 - k)));
            self.draw_avatar(ui, Rect::from_center_size(ac, vec2(64.0, 64.0)), &chat, &name);
            let p = ui.painter();
            let g = bidi::galley(p, &name, bold(18.0), Color32::WHITE, card.width() - 120.0, 1);
            put(p, g, ac.x + 46.0, card.top() + 30.0, Color32::WHITE);
            p.text(pos2(ac.x + 46.0, card.top() + 66.0), Align2::LEFT_CENTER, &status, font(13.5), theme::hex(0x8696a0));
            // Decline · (Voice) · Accept / Video
            let row = card.bottom() - 34.0;
            let mut buttons: Vec<(&str, &str, Color32, CallAct)> = vec![(icon::HANGUP, "Decline", theme::hex(0xea0038), CallAct::Decline)];
            if video {
                buttons.push((icon::PHONE, "Voice", theme::hex(0x008069), CallAct::Answer(false)));
                buttons.push((icon::VIDEO, "Video", theme::hex(0x00a884), CallAct::Answer(true)));
            } else {
                buttons.push((icon::PHONE, "Accept", theme::hex(0x00a884), CallAct::Answer(false)));
            }
            let bw = (card.width() - 32.0 - 10.0 * (buttons.len() as f32 - 1.0)) / buttons.len() as f32;
            for (i, (glyph, label, col, a)) in buttons.into_iter().enumerate() {
                let r = Rect::from_min_size(pos2(card.left() + 16.0 + i as f32 * (bw + 10.0), row - 20.0), vec2(bw, 40.0));
                let resp = ui.interact(r, Id::new(("call-in-btn", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                let col = if resp.hovered() { col.gamma_multiply(1.15) } else { col };
                ui.painter().rect_filled(r, 20.0, col);
                let tg = ui.painter().layout_no_wrap(label.into(), font(14.5), Color32::WHITE);
                let w = 22.0 + tg.size().x;
                let x = r.center().x - w / 2.0;
                ui.painter().text(pos2(x + 8.0, r.center().y), Align2::CENTER_CENTER, glyph, font(15.0), Color32::WHITE);
                ui.painter().galley(pos2(x + 22.0, r.center().y - tg.size().y / 2.0), tg, Color32::WHITE);
                if resp.clicked() {
                    *act = a;
                }
            }
        });
    }

    /// A call that's on, shrunk to a pill at the top so the chats can be used.
    fn call_pill_ui(&mut self, ctx: &egui::Context, act: &mut CallAct) {
        let Some(c) = self.call.as_ref() else { return };
        let (name, status) = self.call_names(c);
        let muted = c.muted;
        let screen = ctx.content_rect();
        let pill = Rect::from_center_size(pos2(screen.center().x, screen.top() + 30.0), vec2(380.0, 44.0));
        egui::Area::new(Id::new("call-pill")).fixed_pos(pill.min).order(egui::Order::Tooltip).show(ctx, |ui| {
            ui.set_min_size(pill.size());
            let body = ui.interact(pill, Id::new("call-pill-body"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Back to the call");
            let p = ui.painter();
            for i in 1..=6 {
                p.rect_filled(pill.expand(i as f32), 22.0 + i as f32, Color32::from_black_alpha(12));
            }
            p.rect_filled(pill, 22.0, if body.hovered() { theme::hex(0x06cf9c) } else { theme::hex(0x00a884) });
            p.text(pos2(pill.left() + 24.0, pill.center().y), Align2::CENTER_CENTER, icon::PHONE, font(15.0), Color32::WHITE);
            let g = bidi::galley(p, &format!("{name}  ·  {status}"), font(14.5), Color32::WHITE, pill.width() - 140.0, 1);
            let gy = pill.center().y - g.size().y / 2.0;
            put(p, g, pill.left() + 44.0, gy, Color32::WHITE);
            if body.clicked() {
                *act = CallAct::Small(false);
            }
            for (i, (glyph, a, tip)) in [(icon::MIC, CallAct::Mute, if muted { "Unmute" } else { "Mute" }), (icon::HANGUP, CallAct::HangUp, "End call")].into_iter().enumerate() {
                let b = Rect::from_center_size(pos2(pill.right() - 62.0 + i as f32 * 36.0, pill.center().y), vec2(32.0, 32.0));
                let r = ui.interact(b, Id::new(("call-pill-btn", i)), Sense::click()).on_hover_text(tip);
                let bg = match i {
                    1 => theme::hex(0xea0038),
                    _ if muted => Color32::WHITE,
                    _ => Color32::from_white_alpha(if r.hovered() { 60 } else { 36 }),
                };
                ui.painter().circle_filled(b.center(), 16.0, bg);
                let fg = if i == 0 && muted { theme::hex(0x00a884) } else { Color32::WHITE };
                ui.painter().text(b.center(), Align2::CENTER_CENTER, glyph, font(14.0), fg);
                if i == 0 && muted {
                    slash(ui.painter(), b.center(), 8.0, fg);
                }
                if r.clicked() {
                    *act = a;
                }
            }
        });
    }

    /// A call that's on, over the whole window: their picture (or video), the time, the buttons.
    fn call_screen_ui(&mut self, ctx: &egui::Context, act: &mut CallAct) {
        let Some(c) = self.call.as_ref() else { return };
        let (name, status) = self.call_names(c);
        let chat = c.chat.clone();
        let (state, muted, since, asks) = (c.state, c.muted, c.since, c.peer_asks);
        let camera_on = c.camera.is_some() || c.no_camera.is_some();
        let peer = c.peer_tex.as_ref().filter(|_| c.peer_on).map(|(_, t)| t.clone());
        let own = c.own_tex.as_ref().map(|(_, t)| t.clone());
        let far = c.audio.as_ref().map_or(0.0, |a| a.far_level());
        let mic = if c.muted { 0.0 } else { c.audio.as_ref().map_or(0.0, |a| a.mic_level()) };
        let ended = c.ended.is_some();
        let screen = ctx.content_rect();
        let t = ease((since.elapsed().as_secs_f32() / anim_secs(0.22).max(0.001)).min(1.0));
        let white = Color32::WHITE;
        let dim = theme::hex(0x8696a0);
        egui::Area::new(Id::new("call-screen")).fixed_pos(screen.min).order(egui::Order::Tooltip).show(ctx, |ui| {
            ui.set_min_size(screen.size());
            ui.multiply_opacity(t);
            // nothing behind it reacts
            let _ = ui.interact(screen, Id::new("call-screen-bg"), Sense::click());
            let p = ui.painter();
            p.rect_filled(screen, 0.0, theme::hex(0x0b141a));
            if let Some(tex) = &peer {
                // their video, as big as fits
                let s = tex.size_vec2();
                let k = (screen.width() / s.x).min(screen.height() / s.y);
                let r = Rect::from_center_size(screen.center(), s * k);
                p.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), white);
                // name and time over a shade at the top
                let shade = Rect::from_min_size(screen.min, vec2(screen.width(), 90.0));
                p.rect_filled(shade, 0.0, Color32::from_black_alpha(90));
                let g = bidi::galley(p, &name, bold(18.0), white, screen.width() - 200.0, 1);
                put(p, g, screen.left() + 70.0, screen.top() + 18.0, white);
                p.text(pos2(screen.left() + 70.0, screen.top() + 58.0), Align2::LEFT_CENTER, &status, font(13.5), white);
            } else {
                if let Some(tex) = &own {
                    // their camera is off: yours fills the screen, dimmed, behind their picture
                    let s = tex.size_vec2();
                    let k = (screen.width() / s.x).max(screen.height() / s.y);
                    let r = Rect::from_center_size(screen.center(), s * k);
                    p.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), white);
                    p.rect_filled(screen, 0.0, Color32::from_black_alpha(150));
                }
                let ac = pos2(screen.center().x, screen.top() + screen.height() * 0.34);
                match state {
                    CallState::Calling | CallState::Ringing | CallState::Connecting => {
                        for k in [0.0, 0.5] {
                            let f = (since.elapsed().as_secs_f32() / 1.8 + k).fract();
                            p.circle_stroke(ac, 64.0 + 40.0 * f, Stroke::new(2.0, theme::hex(0x25d366).gamma_multiply(0.7 * (1.0 - f))));
                        }
                    }
                    CallState::Active if !ended => {
                        // a ring that moves with their voice
                        p.circle_filled(ac, 64.0 + 18.0 * far.min(1.0), theme::hex(0x25d366).gamma_multiply(0.18));
                    }
                    _ => {}
                }
                self.draw_avatar(ui, Rect::from_center_size(ac, vec2(128.0, 128.0)), &chat, &name);
                let p = ui.painter();
                let g = bidi::galley(p, &name, bold(26.0), white, screen.width() - 80.0, 1);
                let gx = screen.center().x - g.size().x / 2.0;
                put(p, g, gx, ac.y + 84.0, white);
                p.text(pos2(screen.center().x, ac.y + 136.0), Align2::CENTER_CENTER, &status, font(16.0), dim);
                p.text(pos2(screen.center().x, screen.top() + 28.0), Align2::CENTER_CENTER, format!("{}  End-to-end encrypted", icon::LOCK), font(12.5), dim);
            }
            // keep chatting: the call goes small
            let mb = Rect::from_center_size(pos2(screen.left() + 34.0, screen.top() + 34.0), vec2(40.0, 40.0));
            let mr = ui.interact(mb, Id::new("call-small"), Sense::click()).on_hover_text("Back to your chats, the call stays on (Esc)");
            ui.painter().circle_filled(mb.center(), 20.0, Color32::from_white_alpha(if mr.hovered() { 40 } else { 18 }));
            ui.painter().text(mb.center(), Align2::CENTER_CENTER, icon::DOWN, font(15.0), white);
            if mr.clicked() && !ended {
                *act = CallAct::Small(true);
            }
            // you, small, in a corner (or big behind, above)
            if let Some(tex) = own.as_ref().filter(|_| peer.is_some()) {
                let s = tex.size_vec2();
                let w = (screen.width() * 0.2).clamp(140.0, 260.0);
                let r = Rect::from_min_size(pos2(screen.right() - 20.0 - w, screen.bottom() - 120.0 - w * s.y / s.x), vec2(w, w * s.y / s.x));
                ui.painter().rect_filled(r.expand(2.0), 12.0, Color32::from_black_alpha(120));
                egui::Image::new((tex.id(), r.size())).corner_radius(10.0).paint_at(ui, r);
            }
            // they ask for video
            if asks {
                let card = Rect::from_center_size(pos2(screen.center().x, screen.bottom() - 170.0), vec2(360.0, 96.0));
                ui.painter().rect_filled(card, 14.0, theme::hex(0x1f2c34));
                let g = bidi::galley(ui.painter(), &format!("{name} wants to switch to a video call"), font(14.5), white, card.width() - 32.0, 2);
                put(ui.painter(), g, card.left() + 16.0, card.top() + 14.0, white);
                for (i, (label, a, col)) in [("Not now", CallAct::NotNow, Color32::from_white_alpha(30)), ("Switch", CallAct::Camera, theme::hex(0x00a884))].into_iter().enumerate() {
                    let r = Rect::from_min_size(pos2(card.right() - 196.0 + i as f32 * 94.0, card.bottom() - 44.0), vec2(86.0, 32.0));
                    let resp = ui.interact(r, Id::new(("call-ask", i)), Sense::click());
                    ui.painter().rect_filled(r, 16.0, if resp.hovered() { col.gamma_multiply(1.2) } else { col });
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, label, font(14.0), white);
                    if resp.clicked() {
                        *act = a;
                    }
                }
            }
            // the buttons
            let bar = Rect::from_center_size(pos2(screen.center().x, screen.bottom() - 60.0), vec2(244.0, 72.0));
            ui.painter().rect_filled(bar, 36.0, Color32::from_black_alpha(110));
            let buttons = [
                (icon::VIDEO, CallAct::Camera, if camera_on { "Turn camera off" } else { "Turn camera on" }, camera_on, !camera_on),
                (icon::MIC, CallAct::Mute, if muted { "Unmute" } else { "Mute" }, muted, muted),
                (icon::HANGUP, CallAct::HangUp, "End call", false, false),
            ];
            for (i, (glyph, a, tip, lit, crossed)) in buttons.into_iter().enumerate() {
                let b = Rect::from_center_size(pos2(bar.left() + 46.0 + i as f32 * 76.0, bar.center().y), vec2(52.0, 52.0));
                let r = ui.interact(b, Id::new(("call-btn", i)), Sense::click()).on_hover_text(tip);
                let bg = if i == 2 {
                    theme::hex(if r.hovered() { 0xff1a4f } else { 0xea0038 })
                } else if lit {
                    white
                } else {
                    Color32::from_white_alpha(if r.hovered() { 50 } else { 28 })
                };
                ui.painter().circle_filled(b.center(), 26.0, bg);
                if i == 1 && mic > 0.05 {
                    // you can see the microphone hears you
                    ui.painter().circle_stroke(b.center(), 28.0, Stroke::new(2.0, theme::hex(0x25d366).gamma_multiply(mic.min(1.0))));
                }
                let fg = if lit { theme::hex(0x0b141a) } else { white };
                ui.painter().text(b.center(), Align2::CENTER_CENTER, glyph, font(20.0), fg);
                if crossed {
                    slash(ui.painter(), b.center(), 12.0, fg);
                }
                if r.clicked() && !ended {
                    *act = a;
                }
            }
        });
    }

    // ------------------------------------------------------------------ profile photos

    /// A profile picture big, as WhatsApp shows it when one is clicked.
    fn photo_ui(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>, esc: bool) {
        let Some((jid, opened)) = self.photo.clone() else { return };
        let pal = self.pal;
        // a click that only closes the right-click menu leaves the picture open
        let menu_was_open = self.menu_open;
        let screen = ctx.content_rect();
        let side = (screen.height() - 150.0).min(screen.width() - 80.0).clamp(120.0, 720.0);
        let name = if self.store.is_me(&jid) {
            "You".to_string()
        } else {
            self.store.chats.get(&jid).map(|c| self.store.chat_name(c)).unwrap_or_else(|| self.store.person_name(&jid)).trim_start_matches("~ ").to_string()
        };
        // the picture at the size it shows
        if self.photo_tex.as_ref().is_none_or(|(j, _)| *j != jid) {
            let px = (side * ctx.pixels_per_point()) as u32;
            let img = std::fs::read(avatar_path(&jid)).ok().and_then(|b| media::decode(&b, px));
            self.photo_tex = img.map(|img| (jid.clone(), ctx.load_texture("photo-view", img, TextureOptions::LINEAR)));
        }
        let tex = self.photo_tex.as_ref().filter(|(j, _)| *j == jid).map(|(_, t)| t.clone());
        let t = ease((opened.elapsed().as_secs_f32() / anim_secs(0.18).max(0.001)).min(1.0));
        if t < 1.0 {
            ctx.request_repaint();
        }
        let person = !jid.ends_with("@g.us") && !self.store.is_me(&jid);
        let mut close = esc;
        egui::Area::new(Id::new("photo-view")).fixed_pos(screen.min).order(egui::Order::Foreground).show(ctx, |ui| {
            ui.set_min_size(screen.size());
            let bg = ui.interact(screen, Id::new("photo-bg"), Sense::click());
            ui.painter().rect_filled(screen, 0.0, (if pal.dark { theme::hex(0x0b141a) } else { theme::hex(0xf0f2f5) }).gamma_multiply(0.96 * t));
            ui.multiply_opacity(t);
            // top: who, and what you can do
            let head = Rect::from_min_size(screen.min, vec2(screen.width(), 60.0));
            let av = Rect::from_center_size(pos2(head.left() + 36.0, head.center().y), vec2(40.0, 40.0));
            self.draw_avatar(ui, av, &jid, &name);
            let p = ui.painter();
            let g = bidi::galley(p, &name, font(16.5), pal.text, head.width() - 300.0, 1);
            put(p, g, av.right() + 14.0, head.center().y - 11.0, pal.text);
            let mut buttons: Vec<(&str, &str, Option<Action>)> = vec![];
            if person {
                buttons.push((icon::VIDEO, "Video call", Some(Action::Call(jid.clone(), true))));
                buttons.push((icon::PHONE, "Voice call", Some(Action::Call(jid.clone(), false))));
            }
            if !self.store.is_me(&jid) {
                buttons.push((icon::SEND, "Message", Some(Action::Open(jid.clone()))));
            }
            buttons.push((icon::CLOSE, "Close (Esc)", None));
            for (i, (glyph, tip, a)) in buttons.into_iter().rev().enumerate() {
                let b = Rect::from_center_size(pos2(head.right() - 36.0 - i as f32 * 48.0, head.center().y), vec2(40.0, 40.0));
                let r = ui.interact(b, Id::new(("photo-btn", i)), Sense::click()).on_hover_text(tip);
                hover_circle(ui, &r, b.center(), 20.0, pal.hover);
                ui.painter().text(b.center(), Align2::CENTER_CENTER, glyph, font(16.0), pal.text);
                if r.clicked() {
                    close = true;
                    if let Some(a) = a {
                        actions.push(a);
                    }
                }
            }
            // the picture, growing into place
            let k = 0.9 + 0.1 * t;
            let r = Rect::from_center_size(pos2(screen.center().x, screen.center().y + 30.0), vec2(side, side) * k);
            match &tex {
                Some(tex) => {
                    let s = tex.size_vec2();
                    let f = (r.width() / s.x).min(r.height() / s.y);
                    let r = Rect::from_center_size(r.center(), s * f);
                    ui.painter().image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    // a click closes it, like one beside it; a right-click copies it
                    let pr = ui.interact(r, Id::new("photo-pic"), Sense::click());
                    if pr.clicked() && !menu_was_open {
                        close = true;
                    }
                    pr.context_menu(|ui| {
                        ui.set_min_width(170.0);
                        if mi(ui, icon::COPY, "Copy image").clicked() {
                            actions.push(Action::CopyPhoto(jid.clone()));
                        }
                    });
                }
                None => {
                    self.draw_avatar(ui, Rect::from_center_size(r.center(), vec2(side * 0.6, side * 0.6) * k), &jid, &name);
                    ui.painter().text(pos2(r.center().x, r.center().y + side * 0.36), Align2::CENTER_CENTER, "No profile photo", font(15.0), pal.dim);
                }
            }
            if bg.clicked() && !menu_was_open {
                close = true;
            }
        });
        if close {
            self.photo = None;
            self.photo_tex = None;
        }
    }

    /// The circle over a big profile picture you can change: a camera and what a click does.
    fn photo_hover(&self, ui: &Ui, r: Rect, label: &str) {
        ui.painter().circle_filled(r.center(), r.width() / 2.0, Color32::from_black_alpha(175));
        ui.painter().text(r.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, icon::PHOTO, font(24.0), Color32::WHITE);
        // every line centered (a centered galley is placed by its middle)
        let mut job = egui::text::LayoutJob::simple(label.to_uppercase(), font(12.0), Color32::WHITE, r.width() * 0.7);
        job.halign = egui::Align::Center;
        let g = ui.painter().layout_job(job);
        ui.painter().galley(pos2(r.center().x, r.center().y + 6.0), g, Color32::WHITE);
    }

    /// The menu of a picture you can change: view, upload, remove.
    fn photo_menu(&mut self, resp: &egui::Response, target: &str, jid: &str, actions: &mut Vec<Action>) {
        let has = self.avatar(jid).is_some();
        let (t, j) = (target.to_string(), jid.to_string());
        egui::Popup::menu(resp).show(|ui| {
            if has && mi(ui, "\u{E890}", "View photo").clicked() {
                actions.push(Action::ViewPhoto(j.clone()));
            }
            if mi(ui, icon::PHOTO, "Upload photo").clicked() {
                actions.push(Action::ChangePhoto(t.clone()));
            }
            if has && mi_col(ui, icon::DELETE, "Remove photo", Some(theme::pal(ui.visuals().dark_mode).danger)).clicked() {
                actions.push(Action::RemovePhoto(t.clone()));
            }
        });
    }

    /// Your profile: your photo (change it here) and your name.
    fn profile_panel(&mut self, ui: &mut Ui, area: Rect, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let me = self.store.me.clone();
        let name = if self.store.my_name.is_empty() { "You".to_string() } else { self.store.my_name.clone() };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
        egui::ScrollArea::vertical().id_salt("profile").auto_shrink([false, false]).show(&mut child, |ui| {
            let w = ui.available_width();
            ui.add_space(28.0);
            let (ar, _) = ui.allocate_exact_size(vec2(w, 200.0), Sense::hover());
            let av = Rect::from_center_size(ar.center(), vec2(200.0, 200.0));
            self.draw_avatar(ui, av, &me, &name);
            let resp = ui.interact(av, Id::new("my-photo"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.hovered() {
                self.photo_hover(ui, av, "Change profile photo");
            }
            self.photo_menu(&resp, "", &me, actions);
            ui.add_space(28.0);
            let row = |ui: &mut Ui, label: &str, value: &str| {
                ui.horizontal(|ui| {
                    ui.add_space(28.0);
                    ui.label(egui::RichText::new(label).font(font(13.5)).color(pal.accent));
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(28.0);
                    ui.label(bidi::label(ui, value, font(16.0), pal.text, w - 56.0, 2));
                });
                ui.add_space(22.0);
            };
            self.profile_field(ui, false, "Your name", &name, w);
            panels::indented(ui, 28.0, w - 56.0, |ui| {
                ui.add(egui::Label::new(egui::RichText::new("This is not your username or PIN. This name and photo are what your WhatsApp contacts see.").font(font(13.0)).color(pal.dim)).wrap());
            });
            ui.add_space(24.0);
            let about = self.my_about();
            self.profile_field(ui, true, "About", &about, w);
            row(ui, "Phone", &crate::store::pretty_number(&me));
        });
    }

    fn story_ui(&mut self, ctx: &egui::Context) {
        let Some(st) = self.story.as_ref() else { return };
        let id = st.ids.get(st.at).cloned().unwrap_or_default();
        let who = st.people.get(st.who).cloned().unwrap_or_default();
        let (opened, marked, paused, n, at, t0, viewers_open) = (st.opened.clone(), st.marked.clone(), st.paused, st.ids.len(), st.at, st.t, st.viewers);
        if st.esc {
            self.story = None;
            self.viewer = None;
            return;
        }
        let mut reply = st.reply.clone();
        let Some(m) = self.store.chats.get(STATUS).and_then(|c| c.find(&id).map(|i| c.messages[i].clone())) else {
            self.story = None;
            self.viewer = None;
            return;
        };
        let media = matches!(m.kind, Kind::Image | Kind::Video | Kind::Gif) && m.media.is_some();
        if media && opened.as_deref() != Some(id.as_str()) {
            self.run(ctx, Action::View(STATUS.into(), id.clone()));
            if let Some(st) = self.story.as_mut() {
                st.opened = Some(id.clone());
            }
        } else if media && self.viewer.as_ref().is_none_or(|v| v.id != id) {
            // the viewer was closed some other way
            self.story = None;
            return;
        } else if !media && self.viewer.is_some() {
            self.viewer = None;
        }
        // seen: as on the phone, whoever posted it can see you looked
        if marked.as_deref() != Some(id.as_str()) {
            if let Some(st) = self.story.as_mut() {
                st.marked = Some(id.clone());
            }
            if !m.from_me && m.status < Status::Read {
                if let Some(i) = self.store.chats.get(STATUS).and_then(|c| c.find(&id)) {
                    self.store.chats.get_mut(STATUS).unwrap().messages[i].status = Status::Read;
                }
                self.store.dirty = true;
                if let Some(conn) = &self.conn {
                    conn.mark_read(STATUS.into(), vec![read_ref(&m)]);
                }
            }
        }
        let pal = self.pal;
        let white = Color32::WHITE;
        let screen = ctx.content_rect();
        let col_w = (screen.width() - 160.0).clamp(200.0, 620.0);
        let col = Rect::from_center_size(screen.center(), vec2(col_w, screen.height()));
        // how long it shows and how far it is (a video by its own clock)
        let clock = Instant::now();
        let dt = self.story.as_mut().and_then(|s| s.tick.replace(clock)).map_or(0.0, |t| clock.duration_since(t).as_secs_f32().min(0.25));
        let (mut len, mut pos, mut ready, mut video, mut ended) = (6.0f32, t0, true, false, false);
        let mut loading: Option<String> = None;
        if media {
            match self.viewer.as_ref() {
                Some(v) if v.video.is_some() && v.kind != Kind::Gif => {
                    let vid = v.video.as_ref().unwrap();
                    len = vid.duration.max(0.5);
                    pos = vid.position();
                    (video, ended) = (true, vid.ended());
                }
                Some(v) if v.tex.is_some() || v.anim.is_some() || v.video.is_some() => {}
                Some(v) => {
                    // still loading (the time waits), or it can't (the preview shows a while)
                    ready = v.error.is_some();
                    loading = Some(v.error.clone().unwrap_or_else(|| "Loading…".into()));
                }
                None => ready = false,
            }
        } else {
            len = (4.0 + m.text.chars().count() as f32 * 0.06).clamp(5.0, 12.0);
        }
        let typing = !reply.is_empty() || viewers_open;
        if ready && !paused && !typing && !video {
            pos += dt;
            if let Some(st) = self.story.as_mut() {
                st.t = pos;
            }
        }
        let mut step: Option<bool> = None;
        let (mut close, mut toggle, mut viewers_toggle) = (false, false, false);
        let mut send: Option<String> = None;
        if !paused && !typing && (if video { ended } else { pos >= len }) {
            step = Some(true);
        }
        let thumb = if media && loading.is_some() { m.media.as_ref().map(|md| md.thumb.clone()).filter(|t| !t.is_empty()) } else { None };
        let thumb_tex = thumb.and_then(|t| self.thumb(&format!("{STATUS}/{}", m.id), &t));
        let name = if who.is_empty() { "My status".to_string() } else { self.store.person_name(&who).trim_start_matches("~ ").to_string() };
        let av_jid = if who.is_empty() { self.store.me.clone() } else { who.clone() };
        let av_name = if who.is_empty() { self.store.my_name.clone() } else { name.clone() };
        let today = Local::now().date_naive();
        egui::Area::new(Id::new("story")).fixed_pos(screen.min).order(egui::Order::Tooltip).show(ctx, |ui| {
            ui.set_min_size(screen.size());
            let p = ui.painter().clone();
            // a click on the left goes back, elsewhere forward
            let bg = ui.interact(screen, Id::new("story-bg"), Sense::click());
            if !media {
                // a text status: its color, the text large in the middle
                let c = if m.bg != 0 { Color32::from_rgb((m.bg >> 16) as u8, (m.bg >> 8) as u8, m.bg as u8) } else { theme::hex(0x5e35b1) };
                p.rect_filled(screen, 0.0, c);
                let g = bidi::galley(&p, &m.text, bold(if m.text.chars().count() < 60 { 34.0 } else { 24.0 }), white, col_w - 40.0, 30);
                p.galley(screen.center() - g.size() / 2.0, g, white);
            } else if let Some(t) = &thumb_tex {
                // the small preview until the photo is here
                let s = t.size_vec2();
                let k = (col_w / s.x.max(1.0)).min((screen.height() - 200.0) / s.y.max(1.0));
                let r = Rect::from_center_size(screen.center(), s * k);
                p.rect_filled(screen, 0.0, Color32::from_black_alpha(250));
                p.image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), white);
                if let Some(l) = &loading {
                    let g = p.layout_no_wrap(l.clone(), font(13.0), white);
                    let pill = Rect::from_center_size(pos2(screen.center().x, r.bottom() - 24.0), g.size() + vec2(20.0, 10.0));
                    p.rect_filled(pill, pill.height() / 2.0, Color32::from_black_alpha(160));
                    p.galley(pill.center() - g.size() / 2.0, g, white);
                }
            }
            // a shade at the top, so the bars and the name show on light photos
            let shade = Rect::from_min_size(screen.min, vec2(screen.width(), 96.0));
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(shade.left_top(), Color32::from_black_alpha(140));
            mesh.colored_vertex(shade.right_top(), Color32::from_black_alpha(140));
            mesh.colored_vertex(shade.right_bottom(), Color32::TRANSPARENT);
            mesh.colored_vertex(shade.left_bottom(), Color32::TRANSPARENT);
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            p.add(egui::Shape::mesh(mesh));
            // a bar per update
            let gap = 4.0;
            let bw = (col.width() - gap * (n as f32 - 1.0)) / n.max(1) as f32;
            for i in 0..n {
                let r = Rect::from_min_size(pos2(col.left() + i as f32 * (bw + gap), screen.top() + 14.0), vec2(bw, 3.0));
                p.rect_filled(r, 1.5, Color32::from_white_alpha(90));
                let f = if i < at { 1.0 } else if i == at { (pos / len).clamp(0.0, 1.0) } else { 0.0 };
                if f > 0.0 {
                    p.rect_filled(Rect::from_min_size(r.min, vec2(r.width() * f, 3.0)), 1.5, white);
                }
            }
            // who and when
            let av = Rect::from_center_size(pos2(col.left() + 20.0, screen.top() + 46.0), vec2(40.0, 40.0));
            self.draw_avatar(ui, av, &av_jid, &av_name);
            let ng = bidi::galley(&p, &name, bold(15.0), white, (col_w - 140.0).max(40.0), 1);
            put(&p, ng, av.right() + 12.0, av.top() + 2.0, white);
            p.text(pos2(av.right() + 12.0, av.bottom() - 9.0), Align2::LEFT_CENTER, fmt_when(m.ts, today), font(12.5), Color32::from_white_alpha(200));
            // pause, close
            let button = |ui: &mut Ui, x: f32, ic: &str, tip: &str, key: &str| {
                let r = Rect::from_center_size(pos2(x, screen.top() + 46.0), vec2(38.0, 38.0));
                let b = ui.interact(r, Id::new(("story-btn", key)), Sense::click());
                hover_circle(ui, &b, r.center(), 18.0, Color32::from_white_alpha(30));
                ui.painter().text(r.center(), Align2::CENTER_CENTER, ic, font(17.0), white);
                b.on_hover_text(tip).clicked()
            };
            if button(ui, col.right() - 18.0, if paused { icon::PLAY } else { icon::PAUSE }, if paused { "Play (Space)" } else { "Pause (Space)" }, "pause") {
                toggle = true;
            }
            if button(ui, screen.right() - 34.0, icon::CLOSE, "Close (Esc)", "close") {
                close = true;
            }
            // previous / next
            for (fwd, x, ic) in [(false, col.left() - 46.0, "\u{E76B}"), (true, col.right() + 46.0, "\u{E76C}")] {
                let r = Rect::from_center_size(pos2(x, screen.center().y), vec2(44.0, 44.0));
                let b = ui.interact(r, Id::new(("story-nav", fwd)), Sense::click());
                p.circle_filled(r.center(), 22.0, Color32::from_black_alpha(if b.hovered() { 170 } else { 110 }));
                p.text(r.center(), Align2::CENTER_CENTER, ic, font(16.0), white);
                if b.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if fwd { "Next (→)" } else { "Previous (←)" }).clicked() {
                    step = Some(fwd);
                }
            }
            // a reply box for other people's updates, and the caption above it
            let mut bottom = screen.bottom() - 24.0;
            if !who.is_empty() {
                let rr = Rect::from_center_size(pos2(screen.center().x, bottom - 22.0), vec2(col_w, 44.0));
                p.rect_filled(rr, 22.0, if pal.dark { theme::hex(0x2a3942) } else { Color32::WHITE });
                let mut c = ui.new_child(egui::UiBuilder::new().max_rect(rr.shrink2(vec2(18.0, 6.0))));
                let (te, _) = bidi::text_edit(&mut c, &mut reply, font(15.0), false, "story-reply", |t| {
                    t.hint_text("Type a reply…").frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(0, 6))).desired_width(f32::INFINITY)
                });
                if te.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !reply.trim().is_empty() {
                    send = Some(reply.trim().to_string());
                }
                bottom = rr.top() - 12.0;
            } else {
                // yours: how many have seen it; a click lists who and when
                let mut seen: Vec<(String, i64)> = m.seen.iter().filter(|s| s.read > 0).map(|s| (s.who.clone(), s.read)).collect();
                seen.sort_by_key(|(_, t)| -*t);
                let g = p.layout_no_wrap(format!("\u{E890}  {}", seen.len()), font(15.0), white);
                let br = Rect::from_center_size(pos2(screen.center().x, bottom - 20.0), vec2(g.size().x + 36.0, 40.0));
                let b = ui.interact(br, Id::new("story-views"), Sense::click());
                p.rect_filled(br, 20.0, Color32::from_black_alpha(if b.hovered() || viewers_open { 190 } else { 130 }));
                p.galley(br.center() - g.size() / 2.0, g, white);
                if b.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Viewed by").clicked() {
                    viewers_toggle = true;
                }
                bottom = br.top() - 12.0;
                if viewers_open {
                    const ROW: f32 = 56.0;
                    let rows = seen.len().clamp(1, 5) as f32;
                    let w = col_w.min(420.0);
                    let panel = Rect::from_min_size(pos2(screen.center().x - w / 2.0, bottom - (52.0 + rows * ROW)), vec2(w, 52.0 + rows * ROW));
                    // (clicks on it don't go through to the update behind)
                    ui.interact(panel, Id::new("story-views-panel"), Sense::click());
                    p.rect_filled(panel, 12.0, if pal.dark { theme::hex(0x233138) } else { Color32::WHITE });
                    let head = if seen.is_empty() { "No views yet".to_string() } else { format!("Viewed by {}", seen.len()) };
                    p.text(pos2(panel.left() + 20.0, panel.top() + 26.0), Align2::LEFT_CENTER, head, font(15.0), pal.text);
                    p.hline((panel.left() + 12.0)..=(panel.right() - 12.0), panel.top() + 51.5, Stroke::new(1.0, pal.line));
                    let list = Rect::from_min_max(pos2(panel.left(), panel.top() + 52.0), panel.max);
                    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(list));
                    egui::ScrollArea::vertical().id_salt("story-views-list").auto_shrink([false, false]).show(&mut c, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (who, t) in &seen {
                            let name = self.store.person_name(who);
                            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                            self.draw_avatar(ui, Rect::from_center_size(pos2(r.left() + 40.0, r.center().y), vec2(40.0, 40.0)), who, &name);
                            let ng = bidi::galley(ui.painter(), &name, font(15.0), pal.text, r.width() - 100.0, 1);
                            put(ui.painter(), ng, r.left() + 74.0, r.center().y - 19.0, pal.text);
                            ui.painter().text(pos2(r.left() + 74.0, r.center().y + 2.0), Align2::LEFT_TOP, fmt_when(*t, today), font(13.0), pal.dim);
                        }
                    });
                    bottom = panel.top() - 12.0;
                }
            }
            if media && !m.text.trim().is_empty() {
                let g = bidi::galley(&p, &m.text, font(15.0), white, col_w - 32.0, 4);
                let r = Rect::from_min_size(pos2(screen.center().x - g.size().x / 2.0 - 14.0, bottom - g.size().y - 16.0), g.size() + vec2(28.0, 16.0));
                p.rect_filled(r, 10.0, Color32::from_black_alpha(150));
                put(&p, g, r.left() + 14.0, r.top() + 8.0, white);
            }
            if bg.clicked() && viewers_open {
                // a click off the "Viewed by" list closes it
                viewers_toggle = true;
            } else if bg.clicked() {
                let x = bg.interact_pointer_pos().map_or(screen.right(), |p| p.x);
                step = Some(x > screen.left() + screen.width() * 0.35);
            }
            let text_focused = ui.ctx().memory(|mem| mem.focused().is_some());
            ui.input_mut(|i| {
                if !text_focused {
                    if i.consume_key(egui::Modifiers::NONE, Key::ArrowRight) {
                        step = Some(true);
                    }
                    if i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft) {
                        step = Some(false);
                    }
                    if i.consume_key(egui::Modifiers::NONE, Key::Space) {
                        toggle = true;
                    }
                }
            });
        });
        if let Some(st) = self.story.as_mut() {
            st.reply = reply;
            if viewers_toggle {
                st.viewers = !st.viewers;
            }
        }
        if let Some(text) = send {
            self.send_status_reply(&who, &m, text);
            if let Some(st) = self.story.as_mut() {
                st.reply.clear();
            }
        }
        if toggle {
            if let Some(st) = self.story.as_mut() {
                st.paused = !st.paused;
            }
            if let Some(vid) = self.viewer.as_mut().and_then(|v| v.video.as_mut()) {
                vid.toggle();
            }
        }
        if close {
            self.story = None;
            self.viewer = None;
            return;
        }
        if let Some(fwd) = step {
            self.story_step(fwd);
        }
        ctx.request_repaint();
    }

    /// A reply to someone's status update goes to your chat with them, quoting it.
    fn send_status_reply(&mut self, who: &str, m: &Msg, text: String) {
        let id = match &self.conn {
            Some(c) => match c.new_id() {
                Some(id) => id,
                None => {
                    self.notice("Not connected yet.");
                    return;
                }
            },
            None => format!("DEMO{}", now()),
        };
        let quote = Quote { id: m.id.clone(), sender: m.sender.clone(), text: m.preview(), chat: STATUS.into() };
        let msg = Msg {
            id: id.clone(),
            from_me: true,
            ts: now(),
            text: text.clone(),
            quote: Some(quote.clone()),
            status: if self.demo { Status::Read } else { Status::Pending },
            ..Default::default()
        };
        self.pending_sends.insert(id.clone());
        self.store.chat(who).upsert(msg);
        self.store.dirty = true;
        if let Some(conn) = &self.conn {
            conn.send_text(who.to_string(), id, text, Some((quote, false)), vec![], None, self.store.chats.get(who).map_or(0, |c| c.ephemeral));
        }
        self.notice("Reply sent");
    }

    /// The contact / group info panel next to the chat.
    fn info_panel(&mut self, ui: &mut Ui, r: Rect, chat: &str, actions: &mut Vec<Action>) {
        let pal = self.pal;
        ui.painter().rect_filled(r, 0.0, pal.panel);
        ui.painter().vline(r.left(), r.y_range(), Stroke::new(1.0, pal.line));
        let Some(c) = self.store.chats.get(chat) else { return };
        let is_group = c.is_group();
        let name = self.store.chat_name(c);
        let (muted, archived, eph) = (c.muted(now()), c.archived, c.ephemeral);
        let mut media: Vec<(String, Vec<u8>)> = vec![];
        let (mut n_media, mut n_docs, mut n_links, mut n_star) = (0, 0, 0, 0);
        for m in c.messages.iter().rev().filter(|m| !m.revoked) {
            match m.kind {
                Kind::Image | Kind::Video | Kind::Gif => {
                    n_media += 1;
                    if media.len() < 6 {
                        if let Some(md) = m.media.as_ref().filter(|md| !md.thumb.is_empty()) {
                            media.push((m.id.clone(), md.thumb.clone()));
                        }
                    }
                }
                Kind::Document => n_docs += 1,
                _ => {}
            }
            if first_url(&m.text).is_some() {
                n_links += 1;
            }
            if m.starred {
                n_star += 1;
            }
        }
        let info = self.infos.get(chat).cloned();
        // header
        let head = Rect::from_min_size(r.min + vec2(1.0, 0.0), vec2(r.width() - 1.0, 60.0));
        ui.painter().rect_filled(head, 0.0, pal.header);
        let xb = Rect::from_center_size(pos2(head.left() + 28.0, head.center().y), vec2(36.0, 36.0));
        let xr = ui.interact(xb, Id::new("info-x"), Sense::click());
        hover_circle(ui, &xr, xb.center(), 18.0, pal.hover);
        let in_media = self.info_media.is_some();
        let msg_info = self.msg_info.clone().filter(|id| c.find(id).is_some());
        ui.painter().text(xb.center(), Align2::CENTER_CENTER, if in_media { icon::BACK } else { icon::CLOSE }, font(14.0), pal.text);
        let title = if msg_info.is_some() { "Message info" } else if in_media { "Media, links and docs" } else if is_group { "Group info" } else { "Contact info" };
        ui.painter().text(pos2(head.left() + 60.0, head.center().y), Align2::LEFT_CENTER, title, font(16.0), pal.text);
        if xr.clicked() {
            if in_media {
                self.info_media = None;
            } else {
                self.info_open = false;
            }
        }
        let body = Rect::from_min_max(pos2(r.left() + 1.0, head.bottom()), r.max);
        if let Some(id) = msg_info {
            self.msg_info_page(ui, body, chat, &id);
            return;
        }
        if in_media {
            self.info_media_page(ui, body, chat, actions);
            return;
        }
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
        let chat_s = chat.to_string();
        let me_admin = info.as_ref().is_some_and(|i| i.members.iter().any(|(m, a)| *a && self.store.is_me(m)));
        egui::ScrollArea::vertical().id_salt(("info", chat)).auto_shrink([false, false]).show(&mut child, |ui| {
            let w = ui.available_width();
            let section = |ui: &mut Ui| {
                ui.add_space(8.0);
                let (r, _) = ui.allocate_exact_size(vec2(w, 8.0), Sense::hover());
                ui.painter().rect_filled(r, 0.0, if pal.dark { theme::hex(0x0b141a) } else { theme::hex(0xf0f2f5) });
                ui.add_space(8.0);
            };
            let label = |ui: &mut Ui, t: &str| {
                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    ui.label(egui::RichText::new(t).font(font(13.5)).color(pal.dim));
                });
            };
            let text = |ui: &mut Ui, t: &str| {
                egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 24, top: 2, bottom: 0 }).show(ui, |ui| {
                    ui.set_width(w - 48.0);
                    let t = bidi::label(ui, t, font(15.0), pal.text, w - 48.0, 60);
                    ui.add(egui::Label::new(t));
                });
            };
            ui.add_space(24.0);
            let (ar, _) = ui.allocate_exact_size(vec2(w, 140.0), Sense::hover());
            let avr = Rect::from_center_size(ar.center(), vec2(140.0, 140.0));
            self.draw_avatar(ui, avr, chat, &name);
            let ar = ui.interact(avr, Id::new(("info-photo", chat)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if is_group && me_admin {
                // admins change the group's photo here
                if ar.hovered() {
                    self.photo_hover(ui, avr, "Change group photo");
                }
                self.photo_menu(&ar, chat, chat, actions);
            } else if ar.clicked() {
                actions.push(Action::ViewPhoto(chat_s.clone()));
            }
            ui.add_space(12.0);
            let editing_name = self.info_edit.as_ref().is_some_and(|(c, d, _)| c == chat && !d);
            if editing_name {
                let mut save = false;
                let mut cancel = false;
                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    let (_, _, text) = self.info_edit.as_mut().unwrap();
                    let (r, _) = bidi::text_edit(ui, text, font(18.0), false, "edit-group-name", |t| t.desired_width(w - 110.0).char_limit(100));
                    if just_opened(ui.ctx(), Id::new("edit-group-name-focus")) {
                        r.request_focus();
                    }
                    if ui.add(egui::Button::new(egui::RichText::new(icon::CHECK).font(font(15.0)).color(pal.accent)).frame(false)).on_hover_text("Save (Enter)").clicked() {
                        save = true;
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        save = true;
                    }
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                        cancel = true;
                    }
                });
                if save {
                    let (_, _, text) = self.info_edit.take().unwrap();
                    if !text.trim().is_empty() && text.trim() != name {
                        actions.push(Action::Act(chat_s.clone(), ChatAct::Subject(text.trim().to_string())));
                    }
                } else if cancel {
                    self.info_edit = None;
                }
            } else {
                let g = bidi::galley(ui.painter(), &name, font(21.0), pal.text, w - 90.0, 2);
                let (nr, _) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
                let left = nr.center().x - g.size().x / 2.0;
                let gw = g.size().x;
                put(ui.painter(), g, left, nr.top(), pal.text);
                if is_group {
                    let pb = Rect::from_center_size(pos2(left + gw + 22.0, nr.top() + 14.0), vec2(30.0, 30.0));
                    let pr = ui.interact(pb, Id::new(("rename-group", chat)), Sense::click());
                    hover_circle(ui, &pr, pb.center(), 15.0, pal.hover);
                    ui.painter().text(pb.center(), Align2::CENTER_CENTER, icon::EDIT, font(14.0), pal.dim);
                    if pr.on_hover_text("Change the group's name").clicked() {
                        self.info_edit = Some((chat_s.clone(), false, name.clone()));
                    }
                }
            }
            let sub = if is_group {
                info.as_ref().map_or("Group".to_string(), |i| format!("Group · {} members", i.members.len()))
            } else {
                crate::store::pretty_number(chat)
            };
            ui.vertical_centered(|ui| ui.label(egui::RichText::new(sub).font(font(15.0)).color(pal.dim)));
            if !is_group && !self.store.is_me(chat) && chat != STATUS {
                // Voice, Video, Search, as on WhatsApp
                ui.add_space(14.0);
                let (row, _) = ui.allocate_exact_size(vec2(w, 66.0), Sense::hover());
                let items = [(icon::PHONE, "Voice"), (icon::VIDEO, "Video"), (icon::SEARCH, "Search")];
                let bw = 96.0;
                let x0 = row.center().x - (bw * 3.0 + 16.0) / 2.0;
                for (i, (glyph, label)) in items.into_iter().enumerate() {
                    let b = Rect::from_min_size(pos2(x0 + i as f32 * (bw + 8.0), row.top()), vec2(bw, 66.0));
                    let r = ui.interact(b, Id::new(("info-act", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    ui.painter().rect_stroke(b, 10.0, Stroke::new(1.0, if r.hovered() { pal.accent } else { pal.line }), egui::StrokeKind::Inside);
                    ui.painter().text(pos2(b.center().x, b.top() + 24.0), Align2::CENTER_CENTER, glyph, font(18.0), pal.accent);
                    ui.painter().text(pos2(b.center().x, b.top() + 50.0), Align2::CENTER_CENTER, label, font(13.5), pal.text);
                    if r.clicked() {
                        match i {
                            0 => actions.push(Action::Call(chat_s.clone(), false)),
                            1 => actions.push(Action::Call(chat_s.clone(), true)),
                            _ => self.find = Some(Find { focus: true, ..Default::default() }),
                        }
                    }
                }
            }
            section(ui);
            match &info {
                None => label(ui, "Loading…"),
                Some(i) if is_group => {
                    let editing = self.info_edit.as_ref().is_some_and(|(c, d, _)| c == chat && *d);
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        ui.label(egui::RichText::new("Description").font(font(13.5)).color(pal.dim));
                        if !editing {
                            ui.add_space(ui.available_width() - 50.0);
                            if ui.add(egui::Button::new(egui::RichText::new(icon::EDIT).font(font(13.0)).color(pal.dim)).frame(false)).on_hover_text("Change the description").clicked() {
                                self.info_edit = Some((chat_s.clone(), true, i.description.clone()));
                            }
                        }
                    });
                    if editing {
                        let mut save = false;
                        let mut cancel = false;
                        egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 24, top: 4, bottom: 0 }).show(ui, |ui| {
                            let (_, _, t) = self.info_edit.as_mut().unwrap();
                            let (r, _) = bidi::text_edit(ui, t, font(15.0), true, "edit-group-desc", |t| t.desired_width(w - 48.0).desired_rows(3).char_limit(2048).hint_text("Add a group description"));
                            if just_opened(ui.ctx(), Id::new("edit-group-desc-focus")) {
                                r.request_focus();
                            }
                            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                                cancel = true;
                            }
                            ui.horizontal(|ui| {
                                if ui.add(egui::Button::new(egui::RichText::new("Save").font(bold(13.5)).color(Color32::WHITE)).fill(pal.accent).corner_radius(14.0)).clicked() {
                                    save = true;
                                }
                                if ui.add(egui::Button::new(egui::RichText::new("Cancel").font(font(13.5))).frame(false)).clicked() {
                                    cancel = true;
                                }
                            });
                        });
                        if save {
                            let (_, _, t) = self.info_edit.take().unwrap();
                            if t.trim() != i.description.trim() {
                                actions.push(Action::Act(chat_s.clone(), ChatAct::Description(t.trim().to_string())));
                            }
                        } else if cancel {
                            self.info_edit = None;
                        }
                    } else {
                        text(ui, if i.description.is_empty() { "No description" } else { &i.description });
                    }
                    if i.created > 0 {
                        ui.add_space(6.0);
                        let d = Local.timestamp_opt(i.created, 0).single().map(|d| d.format("%d/%m/%Y").to_string()).unwrap_or_default();
                        label(ui, &format!("Created {d}"));
                    }
                }
                Some(i) => {
                    label(ui, "About");
                    text(ui, if i.about.is_empty() { "–" } else { &i.about });
                }
            }
            section(ui);
            {
                let (lr, lresp) = ui.allocate_exact_size(vec2(w, 44.0), Sense::click());
                hover_rect(ui, &lresp, lr, 0.0, pal.hover);
                ui.painter().text(pos2(lr.left() + 24.0, lr.top() + 13.0), Align2::LEFT_CENTER, "Media, links and docs", font(13.5), pal.dim);
                let total = n_media + n_docs + n_links;
                let n = |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
                let summary = format!("{} · {} · {}", n(n_media, "photo or video", "photos and videos"), n(n_docs, "document", "documents"), n(n_links, "link", "links"));
                // the count and › on the right; the summary is cut short before them
                let p = ui.painter();
                let cg = p.layout_no_wrap(format!("{total}  \u{E76C}"), font(13.0), pal.dim);
                let cw = cg.size().x;
                p.galley(pos2(lr.right() - 24.0 - cw, lr.center().y - cg.size().y / 2.0), cg, pal.dim);
                let sg = bidi::galley(p, &summary, font(14.5), pal.text, (lr.width() - 24.0 - cw - 40.0).max(40.0), 1);
                p.galley(pos2(lr.left() + 24.0, lr.top() + 33.0 - sg.size().y / 2.0), sg, pal.text);
                if lresp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.info_media = Some(if n_media > 0 { 0 } else if n_docs > 0 { 1 } else if n_links > 0 { 2 } else { 0 });
                }
            }
            if !media.is_empty() {
                ui.add_space(6.0);
                let side = ((w - 48.0 - 5.0 * 6.0) / 6.0).min(80.0);
                let (row, _) = ui.allocate_exact_size(vec2(w, side), Sense::hover());
                for (k, (mid, thumb)) in media.iter().enumerate() {
                    let tr = Rect::from_min_size(pos2(row.left() + 24.0 + k as f32 * (side + 6.0), row.top()), vec2(side, side));
                    if let Some(t) = self.thumb(&format!("{chat}/{mid}"), thumb) {
                        let s = t.size_vec2();
                        let k = s.x.min(s.y);
                        let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(k / s.x, k / s.y));
                        ui.painter().image(t.id(), tr, uv, Color32::WHITE);
                    }
                    if ui.interact(tr, Id::new(("info-media", mid)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        actions.push(Action::View(chat_s.clone(), mid.clone()));
                    }
                }
            }
            section(ui);
            if info_row(ui, pal, icon::STAR, &format!("Starred messages   {n_star}"), pal.text).clicked() {
                self.side = Side::Starred;
                self.starred_chat = Some(chat_s.clone());
            }
            let mr = info_row(ui, pal, icon::MUTE, if muted { "Unmute notifications" } else { "Mute notifications" }, pal.text);
            if muted && mr.clicked() {
                actions.push(Action::Mute(chat_s.clone(), 0));
            }
            if !muted {
                egui::Popup::menu(&mr).show(|ui| {
                    for (label, secs) in MUTE_FOR {
                        if mi(ui, icon::CLOCK, label).clicked() {
                            actions.push(Action::Mute(chat_s.clone(), if secs < 0 { -1 } else { now() + secs }));
                        }
                    }
                });
            }
            let favorite = self.store.favorites.contains(&chat_s);
            if info_row(ui, pal, if favorite { icon::HEART_FILL } else { icon::HEART }, if favorite { "Remove from favourites" } else { "Add to favourites" }, pal.text).clicked() {
                actions.push(Action::Favorite(chat_s.clone(), !favorite));
            }
            let sound = match self.settings.chat_sounds.get(chat) {
                Some(k) => self.sound_label(k),
                None => format!("Default ({})", self.sound_label(&self.settings.sound)),
            };
            let sr = info_row(ui, pal, icon::BELL, &format!("Notification sound   ·   {sound}"), pal.text);
            let me = &*self;
            // stays open after a pick, so the sounds can be tried one after another
            egui::Popup::menu(&sr)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| me.chat_sound_menu(ui, chat, actions));
            let eph_label = |s: u32| match s {
                0 => "Off",
                86400 => "24 hours",
                604800 => "7 days",
                7776000 => "90 days",
                _ => "On",
            };
            let er = info_row(ui, pal, icon::TIMER, &format!("Disappearing messages   ·   {}", eph_label(eph)), pal.text);
            egui::Popup::menu(&er).show(|ui| {
                for s in [0u32, 86400, 604800, 7776000] {
                    if panels::radio(ui, eph == s, eph_label(s)).clicked() {
                        actions.push(Action::Act(chat_s.clone(), ChatAct::Ephemeral(s)));
                        ui.close();
                    }
                }
            });
            if let Some(i) = info.as_ref().filter(|_| is_group) {
                section(ui);
                label(ui, &format!("{} members", i.members.len()));
                if me_admin && info_row(ui, pal, icon::ADD_PERSON, "Add member", pal.accent).clicked() {
                    let have: Vec<String> = i.members.iter().map(|(m, _)| m.clone()).collect();
                    let items = self.contact_list("").into_iter().filter(|(j, _)| !have.contains(j)).collect();
                    self.dialog = Some(Dialog::Pick(Picker::new(Pick::AddMembers(chat_s.clone()), items, 0)));
                }
                if me_admin {
                    let lr = info_row(ui, pal, "\u{E71B}", "Invite to group via link", pal.accent).on_hover_text("Copies the link to the clipboard");
                    if lr.clicked() {
                        match &self.conn {
                            Some(conn) => conn.invite_link(chat_s.clone(), false),
                            None => {
                                let link = "https://chat.whatsapp.com/DemoInviteLink123".to_string();
                                ui.ctx().copy_text(link.clone());
                                self.notice(format!("Invite link copied: {link}"));
                            }
                        }
                    }
                    lr.context_menu(|ui| {
                        if mi_col(ui, icon::RETRY, "Reset link", Some(pal.danger)).on_hover_text("The old link stops working").clicked() {
                            if let Some(conn) = &self.conn {
                                conn.invite_link(chat_s.clone(), true);
                            }
                        }
                    });
                }
                let mut members = i.members.clone();
                members.sort_by_key(|(m, a)| (!self.store.is_me(m), !a, self.store.person_name(m).to_lowercase()));
                for (m, admin) in members {
                    let is_me = self.store.is_me(&m);
                    let (r, resp) = ui.allocate_exact_size(vec2(w, 58.0), Sense::click());
                    hover_rect(ui, &resp, r, 0.0, pal.hover);
                    let mname = if is_me { "You".to_string() } else { self.store.person_name(&m).trim_start_matches("~ ").to_string() };
                    let av = Rect::from_center_size(pos2(r.left() + 44.0, r.center().y), vec2(40.0, 40.0));
                    self.draw_avatar(ui, av, &m, &mname);
                    if ui.interact(av, Id::new(("member-photo", &m)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        actions.push(Action::ViewPhoto(m.clone()));
                    }
                    let p = ui.painter();
                    let tag_w = if admin { 90.0 } else { 0.0 };
                    put(p, bidi::galley(p, &mname, font(15.5), pal.text, (r.right() - 90.0 - tag_w).max(20.0), 1), av.right() + 14.0, r.top() + 9.0, pal.text);
                    p.text(pos2(av.right() + 14.0, r.top() + 40.0), Align2::LEFT_CENTER, crate::store::pretty_number(&m), font(12.5), pal.dim);
                    if admin {
                        let t = p.layout_no_wrap("Group admin".into(), font(11.5), pal.accent);
                        let tr = Rect::from_min_size(pos2(r.right() - 20.0 - t.size().x - 12.0, r.center().y - 10.0), vec2(t.size().x + 12.0, 20.0));
                        p.rect_filled(tr, 6.0, pal.accent.gamma_multiply(0.15));
                        p.galley(tr.center() - t.size() / 2.0, t, pal.accent);
                    }
                    if is_me {
                        continue;
                    }
                    if resp.clicked() {
                        actions.push(Action::Open(m.clone()));
                    }
                    let (cs, mm) = (chat_s.clone(), m.clone());
                    resp.context_menu(|ui| {
                        if mi(ui, "\u{E8BD}", &format!("Message {mname}")).clicked() {
                            actions.push(Action::Open(mm.clone()));
                        }
                        if me_admin {
                            let t = if admin { "Dismiss as admin" } else { "Make group admin" };
                            if mi(ui, "\u{E8D7}", t).clicked() {
                                actions.push(Action::Act(cs.clone(), ChatAct::Admin(mm.clone(), !admin)));
                            }
                        }
                        if me_admin && mi_col(ui, "\u{E8F8}", &format!("Remove {mname}"), Some(pal.danger)).clicked() {
                            actions.push(Action::Ask(cs.clone(), format!("Remove {mname} from the group?"), "Remove".into(), ChatAct::Remove(mm.clone())));
                        }
                    });
                }
            }
            section(ui);
            if info_row(ui, pal, icon::ARCHIVE, if archived { "Unarchive chat" } else { "Archive chat" }, pal.text).clicked() {
                actions.push(Action::Archive(chat_s.clone(), !archived));
            }
            if info_row(ui, pal, icon::CLEAR, "Clear chat", pal.danger).clicked() {
                actions.push(Action::AskClear(chat_s.clone()));
            }
            if is_group {
                if info_row(ui, pal, icon::EXIT, "Exit group", pal.danger).clicked() {
                    actions.push(Action::Ask(chat_s.clone(), format!("Exit \"{name}\"?"), "Exit group".into(), ChatAct::Leave));
                }
            } else {
                let blocked = info.as_ref().is_some_and(|i| i.blocked);
                let t = if blocked { format!("Unblock {name}") } else { format!("Block {name}") };
                if info_row(ui, pal, icon::BLOCK, &t, pal.danger).clicked() {
                    if blocked {
                        actions.push(Action::Act(chat_s.clone(), ChatAct::Block(false)));
                    } else {
                        actions.push(Action::Ask(chat_s.clone(), format!("Block {name}? Blocked contacts can't call you or send you messages."), "Block".into(), ChatAct::Block(true)));
                    }
                }
                if info_row(ui, pal, icon::DELETE, "Delete chat", pal.danger).clicked() {
                    let last = self.store.chats.get(&chat_s).and_then(last_ref);
                    actions.push(Action::Ask(chat_s.clone(), format!("Delete this chat with {name}? Its messages will be deleted from this computer and your phone."), "Delete chat".into(), ChatAct::Delete { last }));
                }
            }
            ui.add_space(30.0);
        });
    }

    fn draw_wallpaper(&self, ui: &Ui, r: Rect) {
        // a sparse doodle-ish dot pattern, cheap to draw
        let pal = self.pal;
        let col = if pal.dark { Color32::from_rgba_unmultiplied(255, 255, 255, 6) } else { Color32::from_rgba_unmultiplied(0, 0, 0, 7) };
        let p = ui.painter().with_clip_rect(r);
        let step = 46.0;
        let mut y = r.top() + 10.0;
        let mut row = 0;
        while y < r.bottom() {
            let mut x = r.left() + if row % 2 == 0 { 10.0 } else { 33.0 };
            while x < r.right() {
                p.circle_filled(pos2(x, y), 2.0, col);
                x += step;
            }
            y += step / 2.0;
            row += 1;
        }
    }

    /// The screen shown while no chat is open: the app icon pops in, then now and then its
    /// dots bounce like someone typing and a soft ring ripples out. Between those bursts
    /// nothing moves, so it costs nothing while idle.
    fn landing(&self, ui: &mut Ui) {
        let pal = self.pal;
        let ctx = ui.ctx().clone();
        let r = ui.max_rect();
        let p = ui.painter().with_clip_rect(r);
        p.rect_filled(r, 0.0, if pal.dark { theme::hex(0x222e35) } else { theme::hex(0xf0f2f5) });
        let moving = crate::motion::enabled();
        let s = if moving { shown_for(&ctx, Id::new("landing")) / anim_secs(1.0) } else { 99.0 };
        let fade = |delay: f32, len: f32| ease((s - delay) / len);

        // the icon, drawn without its dots (they're animated below), cached as a texture
        let size = 112.0;
        let px = (size * ctx.pixels_per_point() * 1.1).ceil() as usize;
        // (loading the texture takes the context's lock, so not inside `data_mut`)
        let key = Id::new("landing-icon");
        let tex = match ctx.data(|d| d.get_temp::<(usize, egui::TextureHandle)>(key)) {
            Some((n, tex)) if n == px => tex,
            _ => {
                let (rgba, w, h) = crate::icon::draw(px, false);
                let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                let tex = ctx.load_texture("landing-icon", img, TextureOptions::LINEAR);
                ctx.data_mut(|d| d.insert_temp(key, (px, tex.clone())));
                tex
            }
        };

        // a burst of typing dots, a little hop and a ripple: every 7 s for the first minute,
        // then every 30 s so a window left open here stays calm
        let (start, period) = if s < 60.9 { (0.9, 7.0) } else { (60.9, 30.0) };
        let cycle = if s > start { (s - start) % period } else { -1.0 };
        let burst = cycle >= 0.0 && cycle < 2.2;
        let hop = if (0.0..0.45).contains(&cycle) { (cycle / 0.45 * std::f32::consts::PI).sin() } else { 0.0 };

        let centre = r.center() - vec2(0.0, 86.0);
        let pop = if s < 0.7 { ease_back(s / 0.6).max(0.0) } else { 1.0 };
        let alpha = fade(0.0, 0.3);
        let scale = (0.55 + 0.45 * pop) * (1.0 + 0.05 * hop);
        let icon = Rect::from_center_size(centre - vec2(0.0, 5.0 * hop), egui::Vec2::splat(size * scale));
        let unit = icon.width() / 64.0; // the icon's design units, in points
        let tile = icon.shrink(2.0 * unit);
        let corner = 14.0 * unit;

        // a soft glow behind the icon, breathing a little during bursts
        let glow = if pal.dark { 3.0 } else { 3.5 } * alpha * (1.0 + 0.5 * hop);
        for i in 0..14 {
            let rad = size * (1.12 - i as f32 * 0.04) * scale;
            p.circle_filled(centre, rad, pal.accent.gamma_multiply(glow / 255.0));
        }
        // the ripple: the tile's outline growing and fading
        if (0.0..1.4).contains(&cycle) {
            let t = cycle / 1.4;
            let e = ease(t) * 34.0;
            let a = (1.0 - t).powi(2) * 0.55;
            p.rect_stroke(tile.expand(e), corner + e, egui::Stroke::new(2.0, pal.accent.gamma_multiply(a)), egui::StrokeKind::Middle);
        }
        // a soft shadow under the tile
        for i in 0..6 {
            let e = i as f32 * 2.0;
            let sh = tile.translate(vec2(0.0, 6.0 + 3.0 * hop)).expand(e - 3.0);
            p.rect_filled(sh, corner + e, Color32::from_black_alpha((if pal.dark { 16.0 } else { 7.0 } * alpha) as u8));
        }
        p.image(tex.id(), icon, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(alpha));
        // the dots: still, or bouncing one after another like a typing indicator
        let (xs, y, dot_r, col) = crate::icon::DOTS;
        let col = Color32::from_rgb(col[0], col[1], col[2]).gamma_multiply(alpha);
        for (i, x) in xs.into_iter().enumerate() {
            let mut dy = 0.0;
            if burst {
                let ph = cycle - 0.3 - i as f32 * 0.14;
                if ph > 0.0 && ph < 1.8 {
                    let k = (ph % 0.6) / 0.42;
                    if k < 1.0 {
                        dy = (k * std::f32::consts::PI).sin() * 4.0;
                    }
                }
            }
            p.circle_filled(icon.min + vec2(x, y - dy) * unit, dot_r * unit, col);
        }

        // text, each line fading in and rising a moment after the last
        let line = |text: &str, at: f32, delay: f32, size: f32, col: Color32| {
            let a = fade(delay, 0.4);
            p.text(pos2(r.center().x, r.center().y + at + 12.0 * (1.0 - a)), Align2::CENTER_CENTER, text, font(size), col.gamma_multiply(a));
        };
        let greeting = match Local::now().hour() {
            5..=11 => "Good morning",
            12..=16 => "Good afternoon",
            17..=21 => "Good evening",
            _ => "Welcome back",
        };
        line(greeting, 18.0, 0.18, 30.0, pal.text);
        line("Pick a chat on the left to start talking.", 56.0, 0.28, 15.0, pal.dim);

        // keyboard hints as little keycaps
        let a = fade(0.38, 0.4);
        let hints: [(&[&str], &str); 3] = [(&["Ctrl", "F"], "Search"), (&["Ctrl", "Tab"], "Next chat"), (&["Ctrl", "/"], "All shortcuts")];
        let key_font = font(12.0);
        let label_font = font(13.0);
        let mut parts = vec![]; // (galley, is_key, gap after)
        for (hi, (keys, label)) in hints.iter().enumerate() {
            for k in keys.iter() {
                parts.push((p.layout_no_wrap(k.to_string(), key_font.clone(), pal.text.gamma_multiply(a)), true, 4.0));
            }
            let gap = if hi + 1 < hints.len() { 28.0 } else { 0.0 };
            parts.push((p.layout_no_wrap(label.to_string(), label_font.clone(), pal.dim.gamma_multiply(a)), false, gap));
        }
        let width = |g: &std::sync::Arc<egui::Galley>, key: bool| g.size().x + if key { 14.0 } else { 2.0 };
        let total: f32 = parts.iter().map(|(g, k, gap)| width(g, *k) + gap).sum();
        let mut x = r.center().x - total / 2.0;
        let y = r.center().y + 104.0 + 10.0 * (1.0 - a);
        for (g, key, gap) in parts {
            let w = width(&g, key);
            if key {
                let cap = Rect::from_center_size(pos2(x + w / 2.0, y), vec2(w, 24.0));
                let (face, edge) = if pal.dark { (theme::hex(0x2a3942), theme::hex(0x111b21)) } else { (Color32::WHITE, theme::hex(0xc8cfd4)) };
                p.rect_filled(cap.translate(vec2(0.0, 2.0)), 6.0, edge.gamma_multiply(a));
                p.rect_filled(cap, 6.0, face.gamma_multiply(a));
            }
            p.galley(pos2(x + (w - g.size().x) / 2.0, y - g.size().y / 2.0), g, pal.text);
            x += w + gap;
        }

        let a = fade(0.5, 0.5);
        p.text(
            pos2(r.center().x, r.bottom() - 58.0),
            Align2::CENTER_CENTER,
            "WhatsApp-rs · an unofficial native client, no browser engine",
            font(12.0),
            pal.dim.gamma_multiply(a * 0.8),
        );
        p.text(
            pos2(r.center().x, r.bottom() - 36.0),
            Align2::CENTER_CENTER,
            "🔒 Your personal messages are end-to-end encrypted",
            font(13.0),
            pal.dim.gamma_multiply(a),
        );

        // keep frames coming only while something moves
        if moving {
            if s < 1.0 || burst || (0.0..1.4).contains(&cycle) {
                ctx.request_repaint();
            } else if self.focused {
                let next = start + if cycle < 0.0 { 0.0 } else { (((s - start) / period).floor() + 1.0) * period };
                let next = if s < 60.9 { next.min(60.9) } else { next };
                let wait = next - s;
                ctx.request_repaint_after(std::time::Duration::from_secs_f32(wait.max(0.0) * anim_secs(1.0)));
            }
        }
    }

    /// Moves the middle-button scrolling along, or ends it.
    fn pan_ui(&mut self, ctx: &egui::Context) {
        let Some(p) = self.pan.as_mut() else { return };
        let pal = self.pal;
        use egui::PointerButton::{Middle, Primary, Secondary};
        let (pos, t, pressed, released, down, esc) = ctx.input_mut(|i| {
            let m = &i.pointer;
            let pressed = [Primary, Secondary, Middle].iter().any(|b| m.button_pressed(*b));
            let state = (m.latest_pos(), i.time, pressed, m.button_released(Middle), m.any_down());
            let esc = i.consume_key(egui::Modifiers::NONE, Key::Escape);
            (state.0, state.1, state.2, state.3, state.4, esc)
        });
        let d = pos.map_or(egui::Vec2::ZERO, |q| q - p.from);
        // let go after dragging; a quick click instead keeps going until the next click
        let dragged = released && (d.length() > 10.0 || t - p.since > 0.3);
        let gone = self.open.as_deref() != Some(&p.chat) || !self.focused || self.dialog.is_some() || self.viewer.is_some() || self.attach.is_some();
        if esc || gone || (p.ending && !down) {
            self.pan = None;
            return;
        }
        if dragged {
            self.pan = None;
            return;
        }
        p.ending |= pressed;
        p.by = if p.ending { 0.0 } else { pan_speed(d.y) * (t - p.last).clamp(0.0, 0.05) as f32 };
        p.last = t;
        if p.by != 0.0 {
            ctx.request_repaint();
        }
        let (from, ending) = (p.from, p.ending);
        // covers the window, so the click that ends it doesn't also press something
        egui::Area::new(Id::new("pan")).order(egui::Order::Foreground).fixed_pos(egui::Pos2::ZERO).constrain(false).show(ctx, |ui| {
            let resp = ui.allocate_rect(ctx.content_rect(), Sense::click_and_drag());
            if ending {
                return;
            }
            resp.on_hover_cursor(egui::CursorIcon::AllScroll);
            let face = if pal.dark { theme::hex(0x2a3942) } else { Color32::WHITE };
            let q = ui.painter();
            q.circle_filled(from + vec2(0.0, 1.5), 18.0, Color32::from_black_alpha(50));
            q.circle_filled(from, 18.0, face);
            let lit = |on: bool| if on { pal.accent } else { pal.dim };
            q.text(from - vec2(0.0, 9.0), Align2::CENTER_CENTER, icon::UP, font(10.0), lit(d.y < -10.0));
            q.text(from + vec2(0.0, 9.0), Align2::CENTER_CENTER, icon::DOWN, font(10.0), lit(d.y > 10.0));
            q.circle_filled(from, 2.0, pal.dim);
        });
    }

    fn messages(&mut self, ui: &mut Ui, id: &str, is_group: bool, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let total = self.store.chats[id].messages.len();
        // the wheel was clicked on the chat: scroll by moving the mouse
        if self.pan.is_none() {
            let area = ui.available_rect_before_wrap();
            let at = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Middle).then(|| i.pointer.interact_pos()).flatten());
            if let Some(from) = at.filter(|q| area.contains(*q) && ui.ctx().layer_id_at(*q) == Some(ui.layer_id())) {
                let t = ui.input(|i| i.time);
                self.pan = Some(Pan { chat: id.to_string(), from, since: t, last: t, by: 0.0, ending: false });
                ui.ctx().stop_dragging();
                ui.ctx().request_repaint();
            }
        }
        let pan = self.pan.as_mut().map_or(0.0, |p| std::mem::take(&mut p.by));
        let panning = pan != 0.0 && self.scroll_to.is_none() && self.last_content.0 == id && self.scrolled.0 == id;
        if panning {
            let to = (self.scrolled.1 + pan).clamp(0.0, (self.last_content.1 - self.last_view_h).max(0.0));
            self.scroll_to = Some(to);
            self.stick_bottom = false;
            // at the top, older messages join in, like with the button there
            if pan < 0.0 && to < 1.0 && total > self.shown {
                self.shown += 200;
            }
        }
        let start = total.saturating_sub(self.shown);
        let width = ui.available_width();
        let maxw = ((width - 120.0) * 0.72).clamp(220.0, 640.0);
        let stick = std::mem::replace(&mut self.stick_bottom, false);
        let pending = self.scroll_to.take();
        // (egui's stick-to-bottom would override an offset we set, e.g. a jump up from the bottom)
        let mut sa = egui::ScrollArea::vertical().id_salt(("msgs", id)).auto_shrink([false, false]).stick_to_bottom(pending.is_none() || stick);
        if stick {
            // Exactly the bottom as of last frame, never past it: an offset past the end makes
            // egui's overscroll spring build up an enormous momentum, which later flings the
            // chat far up the moment it stops following the bottom. If the content grew since,
            // the height check below runs this pass again with the new height.
            let bottom = if self.last_content.0 == id { (self.last_content.1 - self.last_view_h).max(0.0) } else { 0.0 };
            sa = sa.vertical_scroll_offset(bottom);
        } else if let Some(y) = pending {
            sa = sa.vertical_scroll_offset(y);
        }
        // where the date separators are in the content
        let mut days: Vec<f32> = Vec::new();
        // where each message is in the content: (id, top, height)
        let mut ys: Vec<(String, f32, f32)> = Vec::new();
        // A new message (up to 3 at once; more is a reload) first makes room, the chat sliding
        // up, then fades in: RustCord's motion, measured from Discord's native client.
        let now_t = ui.input(|i| i.time);
        {
            let list = &self.store.chats[id].messages;
            let last = list.last().map(|m| m.id.clone()).unwrap_or_default();
            if self.born.0 != id {
                self.born = (id.to_string(), last, HashMap::new());
            } else if self.born.1 != last {
                let from = if self.born.1.is_empty() { (list.len() <= 3).then_some(0) } else { list.iter().rposition(|m| m.id == self.born.1).map(|i| i + 1) };
                if let Some(from) = from.filter(|f| self.at_bottom && list.len() - f <= 3 && crate::motion::enabled()) {
                    for m in &list[from..] {
                        self.born.2.insert(m.id.clone(), now_t);
                    }
                }
                self.born.1 = last;
            }
            self.born.2.retain(|_, t| now_t - *t < anim_secs(0.6) as f64);
        }
        let mut shift = 0.0;
        let layer = ui.layer_id();
        let shapes_from = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx());
        let mut shapes_to = shapes_from;
        let highlight = self.highlight.clone().filter(|(_, t)| t.elapsed() < Duration::from_millis(1800));
        if self.select.as_ref().is_some_and(|s| s.chat != id) {
            self.select = None;
        }
        let selecting = self.select.is_some();
        self.select_k = ease(ui.ctx().animate_bool_with_time(Id::new("select-k"), selecting, anim_secs(0.16)));
        let mut toggles: Vec<(String, bool)> = vec![];
        let out = sa.show(ui, |ui| {
            let top = ui.cursor().top();
            ui.add_space(10.0);
            if start > 0 {
                ui.vertical_centered(|ui| {
                    if ui.add(egui::Button::new(egui::RichText::new("Load earlier messages").color(pal.text)).fill(pal.system).corner_radius(8.0)).clicked() {
                        self.shown += 200;
                    }
                });
                ui.add_space(6.0);
            } else if total > 0 {
                ui.vertical_centered(|ui| {
                    let t = "🔒 Messages are end-to-end encrypted. Only people in this chat can read them.";
                    let g = ui.painter().layout(t.into(), font(12.5), if pal.dark { theme::hex(0xffd279) } else { theme::hex(0x54656f) }, 420.0);
                    let (r, _) = ui.allocate_exact_size(g.size() + vec2(24.0, 14.0), Sense::hover());
                    ui.painter().rect_filled(r, 8.0, if pal.dark { theme::hex(0x182229) } else { theme::hex(0xffeecd) });
                    ui.painter().galley(r.min + vec2(12.0, 7.0), g, pal.text);
                });
                ui.add_space(8.0);
            }
            let mut prev_day = -1;
            let mut prev_sender: Option<(bool, String)> = None;
            for i in start..total {
                let m = self.store.chats[id].messages[i].clone();
                let d = day_of(m.ts);
                if d != prev_day {
                    prev_day = d;
                    prev_sender = None;
                    ui.add_space(8.0);
                    days.push(ui.cursor().top() - top);
                    ui.vertical_centered(|ui| {
                        let t = fmt_day(m.ts);
                        let g = ui.painter().layout_no_wrap(t, font(12.5), pal.dim);
                        let (r, _) = ui.allocate_exact_size(g.size() + vec2(24.0, 12.0), Sense::hover());
                        ui.painter().rect_filled(r, 8.0, pal.system);
                        ui.painter().galley(r.min + vec2(12.0, 6.0), g, pal.dim);
                    });
                    ui.add_space(8.0);
                }
                if let Some((_, _, n)) = self.unread_mark.as_ref().filter(|(c, f, _)| c == id && *f == m.id) {
                    ui.add_space(6.0);
                    let t = if *n == 1 { "1 unread message".to_string() } else { format!("{n} unread messages") };
                    let g = ui.painter().layout_no_wrap(t, font(12.5), pal.dim);
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y + 12.0), Sense::hover());
                    ui.painter().rect_filled(r, 0.0, pal.system.gamma_multiply(0.6));
                    ui.painter().galley(pos2(r.center().x - g.size().x / 2.0, r.top() + 6.0), g, pal.dim);
                    ui.add_space(4.0);
                    prev_sender = None;
                }
                let who = (m.from_me, m.sender.clone());
                let first = prev_sender.as_ref() != Some(&who);
                prev_sender = Some(who);
                if first {
                    ui.add_space(6.0);
                }
                let hl = highlight.as_ref().is_some_and(|(h, _)| *h == m.id);
                let y = ui.cursor().top() - top;
                let under = ui.painter().add(egui::Shape::Noop);
                // (room made, opacity) while it arrives
                let born = self.born.2.get(&m.id).and_then(|t| {
                    use crate::motion::Spring;
                    let t = (now_t - t) as f32 / anim_secs(1.0);
                    let (room, made) = Spring::SLIDE.progress(t);
                    let (alpha, shown) = Spring::FADE.progress(t - 0.1);
                    (!(made && shown)).then_some((room, alpha))
                });
                if let Some((_, alpha)) = born {
                    ui.scope(|ui| {
                        ui.multiply_opacity(alpha);
                        self.bubble(ui, id, &m, is_group, first, maxw, hl, actions);
                    });
                } else {
                    self.bubble(ui, id, &m, is_group, first, maxw, hl, actions);
                }
                let mh = ui.cursor().top() - top - y;
                if self.select_k > 0.0 && m.kind != Kind::System {
                    // (with the gap above it, so picked rows next to each other join up)
                    let above = if first { 7.0 } else { 1.0 };
                    let row = Rect::from_x_y_ranges(ui.max_rect().x_range(), (top + y - above)..=(top + y + mh + 1.0));
                    self.select_row(ui, id, &m.id, row, under, &mut toggles);
                }
                if let Some((room, _)) = born {
                    shift += (1.0 - room) * (mh + if first { 8.0 } else { 2.0 });
                }
                ys.push((m.id.clone(), y, mh));
                ui.add_space(2.0);
            }
            ui.add_space(12.0);
            shapes_to = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx());
        });
        for (mid, range) in toggles {
            self.toggle_select(id, &mid, range);
        }
        if shift > 0.5 {
            shift_shapes(ui.ctx(), layer, shapes_from, shapes_to, vec2(0.0, shift));
            ui.ctx().request_repaint();
        } else if !self.born.2.is_empty() {
            ui.ctx().request_repaint();
        }
        // "scroll to bottom" button
        let at_bottom = out.state.offset().y + out.inner_rect.height() >= out.content_size.y - 40.0;
        // The scroll position was computed from last frame's height. If the content grew or
        // changed (new message, chat just opened) while following the bottom, lay the frame
        // out again before painting it, instead of showing one frame scrolled wrong.
        let h = out.content_size.y;
        let changed = self.last_content.0 != id || (self.last_content.1 - h).abs() > 0.5;
        if changed && (stick || self.at_bottom) {
            ui.ctx().request_discard("conversation height changed");
            self.stick_bottom |= stick; // the next pass must scroll too
        }
        self.last_content = (id.to_string(), h);

        // keep what you're reading in place, or bring a jumped-to message into view
        let offset = out.state.offset().y;
        let view_h = out.inner_rect.height();
        self.last_view_h = view_h;
        let max_off = (h - view_h).max(0.0);
        let mut fix = None;
        if let Some(j) = self.jump.take() {
            if let Some((_, y, mh)) = ys.iter().find(|(m, ..)| *m == j) {
                // the first unread goes near the top (its banner above it); anything else to the middle
                let to = if self.unread_mark.as_ref().is_some_and(|(c, f, _)| c == id && *f == j) && self.highlight.as_ref().is_none_or(|(h, _)| *h != j) {
                    y - 40.0
                } else {
                    y + mh / 2.0 - view_h / 2.0
                };
                fix = Some(to.clamp(0.0, max_off));
            }
        } else if !stick && !self.at_bottom {
            if let Some((_, _, old)) = self.anchor.as_ref().filter(|(c, ..)| c == id) {
                let mid = &self.anchor.as_ref().unwrap().1;
                if let Some((_, y, _)) = ys.iter().find(|(m, ..)| m == mid) {
                    if (y - old).abs() > 0.5 {
                        fix = Some((offset + y - old).clamp(0.0, max_off));
                    }
                }
            }
        }
        let shown_at = fix.unwrap_or(offset);
        if let Some(v) = fix {
            self.scroll_to = Some(v);
            ui.ctx().request_discard("keep the reading position");
        }
        self.anchor = ys.iter().find(|(_, y, mh)| y + mh > shown_at).map(|(m, y, _)| (id.to_string(), m.clone(), *y));
        let at_bottom = if fix.is_some() { shown_at + view_h >= h - 40.0 } else { at_bottom };
        self.at_bottom = at_bottom;
        // the day you're looking at, on top while scrolling
        if self.scrolled.0 != id {
            self.scrolled = (id.to_string(), shown_at, None);
        } else if (self.scrolled.1 - shown_at).abs() > 0.5 {
            let moved = fix.is_none() && (pending.is_none() || panning) && !stick && !at_bottom;
            self.scrolled.1 = shown_at;
            if moved {
                self.scrolled.2 = Some(Instant::now());
            }
        }
        let recent = self.scrolled.2.is_some_and(|t| t.elapsed() < Duration::from_millis(1200));
        let dt = ease(ui.ctx().animate_bool_with_time(Id::new(("day-pill", id)), recent && !at_bottom, anim_secs(0.2)));
        if recent {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        // (not on top of the real separator passing by)
        if dt > 0.0 && !days.iter().any(|y| (-32.0..44.0).contains(&(y - shown_at))) {
            let ts = self.anchor.as_ref().and_then(|(_, a, _)| self.store.chats[id].messages.iter().rev().find(|m| m.id == *a)).map(|m| m.ts);
            if let Some(ts) = ts {
                let p = ui.painter().with_clip_rect(out.inner_rect);
                let g = p.layout_no_wrap(fmt_day(ts), font(12.5), pal.dim);
                let r = Rect::from_center_size(pos2(out.inner_rect.center().x, out.inner_rect.top() + 24.0), g.size() + vec2(24.0, 12.0));
                p.rect_filled(r.translate(vec2(0.0, 1.0)), 8.0, Color32::from_black_alpha((40.0 * dt) as u8));
                p.rect_filled(r, 8.0, pal.system.gamma_multiply(dt));
                p.galley_with_override_text_color(r.min + vec2(12.0, 6.0), g, pal.dim.gamma_multiply(dt));
            }
        }
        // messages that came in below while reading further up
        let below = {
            let list = &self.store.chats[id].messages;
            if at_bottom || self.seen.0 != id {
                let last = list.last().map(|m| m.id.as_str()).unwrap_or_default();
                if self.seen.0 != id || self.seen.1 != last {
                    self.seen = (id.to_string(), last.to_string());
                }
                0
            } else if list.iter().any(|m| m.id == self.seen.1) {
                list.iter().rev().take_while(|m| m.id != self.seen.1).filter(|m| !m.from_me && m.kind != Kind::System).count()
            } else {
                0
            }
        };
        // the jump-to-bottom button pops up from below and sinks away again
        let tb = ui.ctx().animate_bool_with_time(Id::new(("to-bottom-anim", id)), !at_bottom, anim_secs(0.2));
        if tb > 0.0 {
            let k = if at_bottom { ease(tb) } else { ease_back(tb) };
            let c = pos2(out.inner_rect.right() - 36.0, out.inner_rect.bottom() - 30.0 + 16.0 * (1.0 - ease(tb)));
            let r = Rect::from_center_size(c, vec2(42.0, 42.0));
            let resp = ui.interact(r, Id::new("to-bottom"), if at_bottom { Sense::hover() } else { Sense::click() });
            let base = if pal.dark { theme::hex(0x202c33) } else { Color32::WHITE };
            let col = base.lerp_to_gamma(if pal.dark { theme::hex(0x2a3942) } else { theme::hex(0xf0f2f5) }, hov(ui, &resp));
            ui.painter().circle_filled(c + vec2(0.0, 1.5), 21.0 * k, Color32::from_black_alpha((40.0 * ease(tb)) as u8));
            ui.painter().circle_filled(c, 21.0 * k, col.gamma_multiply(ease(tb)));
            ui.painter().text(c, Align2::CENTER_CENTER, icon::DOWN, font((15.0 * k).max(1.0)), pal.dim.gamma_multiply(ease(tb)));
            if below > 0 {
                let g = ui.painter().layout_no_wrap(below.min(999).to_string(), bold(12.0), pal.on_accent);
                let b = Rect::from_center_size(c - vec2(0.0, 21.0), vec2((g.size().x + 10.0).max(20.0), 20.0));
                ui.painter().rect_filled(b, 10.0, theme::hex(0x25d366));
                ui.painter().galley(b.center() - g.size() / 2.0, g, pal.on_accent);
            }
            if resp.clicked() && !at_bottom {
                self.stick_bottom = true;
            }
        }
        if at_bottom && self.focused {
            // reading the bottom of the chat counts as having read it
            if self.store.chats.get(id).is_some_and(|c| c.unread > 0) {
                self.mark_open_read();
            }
        }
    }

    /// While picking messages: the checkbox in front of a message, the tint behind a picked
    /// one, and a click anywhere on its row (on top of the bubble, so links, pictures and
    /// buttons in it don't react).
    fn select_row(&mut self, ui: &mut Ui, chat: &str, mid: &str, row: Rect, under: egui::layers::ShapeIdx, toggles: &mut Vec<(String, bool)>) {
        let pal = self.pal;
        let k = self.select_k;
        let on = self.select.as_ref().is_some_and(|s| s.ids.iter().any(|i| i == mid));
        let mut hovered = false;
        if self.select.is_some() {
            let r = ui.interact(row, Id::new(("sel-row", chat, mid)), Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::PointingHand);
            hovered = r.hovered();
            if r.clicked() {
                toggles.push((mid.to_string(), ui.input(|i| i.modifiers.shift)));
            }
        }
        if on {
            ui.painter().set(under, egui::Shape::rect_filled(row, 0.0, pal.accent.gamma_multiply(0.16 * k)));
        } else if hovered {
            ui.painter().set(under, egui::Shape::rect_filled(row, 0.0, pal.selected.gamma_multiply(0.5)));
        }
        // the box slides in from the left edge
        let c = pos2(row.left() + 26.0 - 20.0 * (1.0 - k), row.center().y);
        let b = Rect::from_center_size(c, vec2(18.0, 18.0));
        if on {
            ui.painter().rect_filled(b, 4.0, pal.accent.gamma_multiply(k));
            ui.painter().text(c, Align2::CENTER_CENTER, icon::CHECK, font(12.0), pal.on_accent.gamma_multiply(k));
        } else {
            ui.painter().rect_stroke(b, 4.0, Stroke::new(1.6, pal.dim.gamma_multiply(k)), StrokeKind::Inside);
        }
    }

    /// Picks or drops a message; with Shift, picks everything from the last one clicked.
    fn toggle_select(&mut self, chat: &str, mid: &str, range: bool) {
        let Some(ch) = self.store.chats.get(chat) else { return };
        let Some(s) = self.select.as_mut().filter(|s| s.chat == chat) else { return };
        toggle_pick(&mut s.ids, s.anchor.as_deref().filter(|_| range), &ch.messages, mid);
        s.anchor = Some(mid.to_string());
    }

    /// The picked messages that are still there, oldest first.
    fn selected(&self, chat: &str) -> Vec<&Msg> {
        let (Some(s), Some(ch)) = (self.select.as_ref().filter(|s| s.chat == chat), self.store.chats.get(chat)) else { return vec![] };
        ch.messages.iter().filter(|m| s.ids.contains(&m.id)).collect()
    }

    /// In place of the message box while picking messages: how many, and what to do with them.
    fn select_bar(&mut self, ui: &mut Ui, r: Rect, chat: &str, actions: &mut Vec<Action>) {
        let pal = self.pal;
        ui.painter().rect_filled(r, 0.0, pal.header);
        // what the picked messages allow (owned, so the bar can change the app below)
        let (n, ids, live_ids, all_starred, saveable, everyone, copy) = {
            let picked = self.selected(chat);
            let live: Vec<&Msg> = picked.iter().copied().filter(|m| !m.revoked).collect();
            let copy = if live.len() == 1 {
                if live[0].text.is_empty() || live[0].once { self.preview(live[0]) } else { live[0].text.clone() }
            } else {
                // like WhatsApp's own: [date, time] name: text
                live.iter()
                    .map(|m| {
                        let when = Local.timestamp_opt(m.ts, 0).single().map(|t| t.format("%d/%m/%Y, %H:%M").to_string()).unwrap_or_default();
                        let who = if m.from_me { "You".to_string() } else { self.store.person_name(if m.sender.is_empty() { chat } else { &m.sender }).trim_start_matches("~ ").to_string() };
                        let text = if m.text.is_empty() || m.once { self.preview(m) } else { m.text.clone() };
                        format!("[{when}] {who}: {text}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            (
                picked.len(),
                picked.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
                live.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
                !live.is_empty() && live.iter().all(|m| m.starred),
                live.iter().filter(|m| m.media.as_ref().is_some_and(|md| !md.proto.is_empty())).map(|m| m.id.clone()).collect::<Vec<_>>(),
                !picked.is_empty() && picked.iter().all(|m| can_revoke(m)),
                copy,
            )
        };
        let row = Rect::from_min_max(pos2(r.left(), r.bottom() - 62.0), r.max);
        // close, and the count
        let xb = Rect::from_center_size(pos2(row.left() + 32.0, row.center().y), vec2(40.0, 40.0));
        let xr = ui.interact(xb, Id::new("select-close"), Sense::click());
        hover_circle(ui, &xr, xb.center(), 20.0, pal.selected);
        ui.painter().text(xb.center(), Align2::CENTER_CENTER, icon::CLOSE, font(14.0), pal.dim);
        let top_layer = self.dialog.is_none() && self.viewer.is_none() && !self.menu_open;
        let esc = top_layer && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        if xr.on_hover_text("Cancel (Esc)").clicked() || esc {
            self.select = None;
            return;
        }
        let label = if n == 1 { "1 selected".to_string() } else { format!("{n} selected") };
        ui.painter().text(pos2(row.left() + 64.0, row.center().y), Align2::LEFT_CENTER, label, font(15.5), pal.text);
        // the buttons, from the right
        let mut x = row.right() - 34.0;
        let mut button = |ui: &mut Ui, ic: &str, tip: &str, on: bool, danger: bool| -> bool {
            let br = Rect::from_center_size(pos2(x, row.center().y), vec2(40.0, 40.0));
            x -= 50.0;
            let resp = ui.interact(br, Id::new(("select-btn", tip)), if on { Sense::click() } else { Sense::hover() });
            if on {
                hover_circle(ui, &resp, br.center(), 20.0, pal.selected);
            }
            let col = if !on { pal.dim.gamma_multiply(0.35) } else if danger { pal.danger } else { pal.dim };
            ui.painter().text(br.center(), Align2::CENTER_CENTER, ic, font(18.0), col);
            let resp = resp.on_hover_text(tip);
            on && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
        };
        if button(ui, icon::FORWARD, "Forward", !live_ids.is_empty(), false) {
            actions.push(Action::ForwardMany(live_ids.iter().map(|i| (chat.to_string(), i.clone())).collect()));
        }
        if button(ui, icon::DELETE, "Delete", n > 0, true) {
            actions.push(Action::AskDelete(chat.to_string(), ids.clone(), everyone));
        }
        if button(ui, icon::DOWNLOAD, "Save to Downloads", !saveable.is_empty(), false) {
            for id in &saveable {
                actions.push(Action::Save(chat.to_string(), id.clone()));
            }
            self.select = None;
        }
        let star_tip = if all_starred { "Unstar" } else { "Star" };
        if button(ui, if all_starred { icon::STAR_FILL } else { icon::STAR }, star_tip, !live_ids.is_empty(), false) {
            actions.push(Action::StarMany(chat.to_string(), live_ids.clone(), !all_starred));
            self.select = None;
        }
        if button(ui, icon::COPY, "Copy", !live_ids.is_empty(), false) {
            actions.push(Action::Copy(copy));
            self.notice(if live_ids.len() == 1 { "Copied".to_string() } else { format!("Copied {} messages", live_ids.len()) });
            self.select = None;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn bubble(&mut self, ui: &mut Ui, chat: &str, m: &Msg, is_group: bool, first: bool, maxw: f32, highlight: bool, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let full_w = ui.available_width();
        let pad = vec2(9.0, 6.0);
        let inner_max = maxw - pad.x * 2.0;
        let p = ui.painter().clone();
        let text_col = pal.text;
        let meta_col = if m.from_me && !pal.dark { theme::hex(0x667781) } else { pal.dim };

        // ---- measure
        let sender_name = (is_group && !m.from_me && first && m.kind != Kind::System).then(|| self.store.person_name(&m.sender));
        let name_g = sender_name.as_ref().map(|n| {
            let col = theme::name_color(&m.sender, pal.dark);
            bidi::galley(&p, n, bold(13.0), col, inner_max, 1)
        });
        // "Forwarded" (or "Forwarded many times") above the message, as on the phone
        let fwd_g = (m.forwarded && !m.revoked && m.kind != Kind::System).then(|| {
            let many = m.forwarded_many();
            let mut job = egui::text::LayoutJob::default();
            let fmt = egui::TextFormat { font_id: font(12.5), color: meta_col, italics: true, ..Default::default() };
            job.append(if many { "Forwarded many times" } else { "Forwarded" }, 0.0, fmt);
            (p.layout_job(job), many)
        });
        let fwd_icon_w = |many: bool| if many { 19.0 } else { 14.0 };
        let quote = m.quote.as_ref().map(|q| {
            let qname = if q.sender.is_empty() || self.store.is_me(&self.store.canon(&q.sender)) {
                if m.from_me && q.sender.is_empty() { "You".to_string() } else if q.sender.is_empty() { self.store.chat_name(&self.store.chats[chat]) } else { "You".to_string() }
            } else {
                self.store.person_name(&q.sender)
            };
            let col = if q.sender.is_empty() || self.store.is_me(&self.store.canon(&q.sender)) { pal.accent } else { theme::name_color(&self.store.canon(&q.sender), pal.dark) };
            let group = self.store.canon(&q.chat);
            let group = (!group.is_empty() && group != chat).then_some(group);
            let qname = match group.as_ref().and_then(|g| self.store.chats.get(g)) {
                _ if group.as_deref() == Some(STATUS) => format!("{qname} · Status"),
                Some(g) => format!("{qname} · {}", self.store.chat_name(g)),
                None if group.is_some() => format!("{qname} · Group"),
                None => qname,
            };
            let ng = bidi::galley(&p, &qname, bold(13.0), col, inner_max - 20.0, 1);
            let tg = bidi::galley(&p, &crate::format::plain(&q.text), font(13.5), pal.dim, inner_max - 20.0, 3);
            (q.id.clone(), ng, tg, col, group)
        });
        let revoked = m.revoked;
        // view once: a ① and "Photo" (or "Opened"); no picture, no caption, nothing to open
        let once_g = (m.once && !revoked).then(|| {
            let opened = m.status >= Status::Played;
            p.layout_no_wrap(m.once_label(false).to_string(), if opened { font(14.5) } else { bold(14.5) }, if opened { pal.dim } else { text_col })
        });
        let body_text = if revoked {
            if m.from_me { "🚫 You deleted this message".to_string() } else { "🚫 This message was deleted".to_string() }
        } else if once_g.is_some() {
            String::new()
        } else if let Some(pl) = &m.poll {
            pl.question.clone()
        } else if m.text_in_card {
            String::new()
        } else {
            m.text.clone()
        };
        let cards = self.measure_cards(ui, chat, m, inner_max);
        let poll = if revoked { None } else { m.poll.clone() };
        let body_font = if poll.is_some() {
            bold(15.0)
        } else if !revoked && is_emoji_only(&body_text) {
            font(34.0)
        } else {
            font(14.5)
        };
        let link_col = if pal.dark { theme::hex(0x53bdeb) } else { theme::hex(0x027eb5) };
        let (body_g, body_links, quote_bars) = if body_text.is_empty() {
            (None, vec![], vec![])
        } else if revoked || poll.is_some() {
            (Some(bidi::galley(&p, &body_text, body_font.clone(), if revoked { pal.dim } else { text_col }, inner_max, usize::MAX)), vec![], vec![])
        } else {
            let rich = crate::format::parse(&body_text, |d| self.mention(d, &m.mentions));
            let colors = bidi::RichColors { text: text_col, link: link_col, mention: link_col, code: code_bg(pal) };
            let (g, l, bars) = bidi::galley_rich(&p, &rich, body_font.clone(), &colors, inner_max, usize::MAX);
            (Some(g), l, bars)
        };
        // the link's preview card
        let link_card = m.link.clone().filter(|_| !revoked && m.media.is_none() && poll.is_none()).map(|lp| {
            let tex = (!lp.thumb.is_empty()).then(|| self.thumb(&format!("{chat}/{}/link", m.id), &lp.thumb)).flatten();
            let w = inner_max.min(340.0);
            let big = tex.as_ref().is_some_and(|t| t.size()[0] >= 200 && t.size()[0] as f32 >= t.size()[1] as f32 * 1.25);
            let text_w = if big || tex.is_none() { w - 20.0 } else { w - 76.0 - 20.0 };
            let title = (!lp.title.is_empty()).then(|| bidi::galley(&p, &lp.title, bold(14.0), text_col, text_w, 2));
            let desc = (!lp.description.is_empty()).then(|| bidi::galley(&p, &lp.description.replace('\n', " "), font(13.0), pal.dim, text_w, 2));
            let host = bidi::galley(&p, &links::domain(&lp.url), font(12.0), pal.dim, text_w, 1);
            let text_h = title.as_ref().map_or(0.0, |g| g.size().y + 2.0) + desc.as_ref().map_or(0.0, |g| g.size().y + 2.0) + host.size().y;
            let img_h = match (&tex, big) {
                (Some(t), true) => (w * t.size()[1] as f32 / t.size()[0] as f32).min(220.0),
                _ => 0.0,
            };
            let h = if big { img_h + text_h + 16.0 } else { (text_h + 16.0).max(if tex.is_some() { 76.0 } else { 0.0 }) };
            LinkCard { url: lp.url, tex, big, title, desc, host, img_h, w, h }
        });

        // media block size
        let media = if revoked { None } else { m.media.clone() };
        let mut media_size = vec2(0.0, 0.0);
        let mut thumb_tex = None;
        let is_visual = matches!(m.kind, Kind::Image | Kind::Video | Kind::Gif | Kind::Sticker);
        if let Some(md) = &media {
            if is_visual {
                if m.kind == Kind::Sticker && !md.hash.is_empty() {
                    thumb_tex = self.sticker_tex(&md.hash, &md.proto);
                }
                if matches!(m.kind, Kind::Image | Kind::Video | Kind::Gif) {
                    thumb_tex = self.preview_tex(ui.ctx(), chat, m);
                }
                if thumb_tex.is_none() && !md.thumb.is_empty() {
                    thumb_tex = self.thumb(&format!("{chat}/{}", m.id), &md.thumb);
                }
                let (w, h) = if md.w > 0 && md.h > 0 { (md.w as f32, md.h as f32) } else { thumb_tex.as_ref().map_or((4.0, 3.0), |t| (t.size()[0] as f32, t.size()[1] as f32)) };
                let target_w = if m.kind == Kind::Sticker { 150.0 } else { inner_max.min(330.0) };
                let mut s = vec2(target_w, target_w * h / w);
                if s.y > 360.0 {
                    s = s * (360.0 / s.y);
                }
                if s.x < 120.0 && m.kind != Kind::Sticker {
                    s = vec2(120.0, s.y * 120.0 / s.x.max(1.0));
                }
                media_size = s;
            } else {
                media_size = vec2(inner_max.min(300.0), 56.0);
            }
        }

        // meta (time, edited, ticks)
        let mut meta = String::new();
        if m.starred {
            meta.push_str("★ ");
        }
        if m.edited && !revoked {
            meta.push_str("Edited  ");
        }
        meta.push_str(&fmt_time(m.ts));
        let meta_g = p.layout_no_wrap(meta, font(11.0), meta_col);
        let tick_g = (m.from_me && !revoked).then(|| {
            let (t, c) = tick(m.status, pal);
            p.layout_no_wrap(t.into(), font(13.0), c)
        });
        let meta_w = meta_g.size().x + tick_g.as_ref().map_or(0.0, |g| g.size().x + 3.0);

        let mut content_w: f32 = 0.0;
        let mut h = 0.0;
        if let Some(g) = &name_g {
            content_w = content_w.max(g.size().x);
            h += g.size().y + 2.0;
        }
        if let Some((g, many)) = &fwd_g {
            content_w = content_w.max(fwd_icon_w(*many) + 4.0 + g.size().x);
            h += g.size().y + 2.0;
        }
        if let Some((_, ng, tg, _, _)) = &quote {
            content_w = content_w.max(ng.size().x.max(tg.size().x) + 20.0).max(160.0f32.min(inner_max));
            h += ng.size().y + tg.size().y + 12.0 + 4.0;
        }
        if media.is_some() {
            content_w = content_w.max(media_size.x);
            h += media_size.y + if body_g.is_some() { 4.0 } else { 0.0 };
        }
        if let Some(c) = &link_card {
            content_w = content_w.max(c.w);
            h += c.h + 4.0;
        }
        let mut meta_inline = false;
        if let Some(g) = &body_g {
            content_w = content_w.max(g.size().x);
            h += g.size().y;
            // (from the left: a quote's row starts further in)
            let last_w = g.rows.last().map_or(0.0, |r| (r.rect().right() - g.rect.left()).clamp(0.0, g.size().x));
            let rtl_last = g.job.halign == egui::Align::RIGHT;
            if !rtl_last && last_w + meta_w + 12.0 <= inner_max.max(content_w) {
                meta_inline = true;
                content_w = content_w.max(last_w + meta_w + 12.0);
            }
        }
        if let Some(g) = &once_g {
            // one row: ① Photo, then the time and ticks at its end
            content_w = content_w.max(26.0 + g.size().x + 14.0 + meta_w);
            h += 24.0;
            meta_inline = true;
        }
        let poll_h = poll.as_ref().map_or(0.0, |pl| 22.0 + pl.options.len() as f32 * 46.0);
        if poll.is_some() {
            meta_inline = false;
            content_w = content_w.max(inner_max.min(300.0));
            h += poll_h;
        }
        if !cards.is_empty() {
            meta_inline = false;
            for c in &cards {
                content_w = content_w.max(c.w);
                h += c.h + 6.0;
            }
        }
        let sticker_bare = m.kind == Kind::Sticker && quote.is_none() && name_g.is_none() && fwd_g.is_none();
        if !meta_inline {
            if media.is_some() && body_g.is_none() && is_visual && cards.is_empty() {
                // time sits on top of the picture
            } else {
                h += 16.0;
                content_w = content_w.max(meta_w);
            }
        }
        let size = vec2(content_w + pad.x * 2.0, h + pad.y * 2.0);
        let reactions = if revoked { vec![] } else { group_reactions(&m.reactions) };
        // the reaction pill pops when a reaction comes in or changes
        let react_k = pop_on_change(ui.ctx(), Id::new(("reacts-pop", chat, &m.id)), egui::util::hash(&reactions));
        let react_h = if reactions.is_empty() { 0.0 } else { 22.0 };

        // ---- place
        let (row, _) = ui.allocate_exact_size(vec2(full_w, size.y + react_h), Sense::hover());
        let room = if m.kind == Kind::System { 0.0 } else { 34.0 * self.select_k };
        let x = if m.from_me { row.right() - 24.0 - size.x } else { row.left() + 24.0 + room };
        let b = Rect::from_min_size(pos2(x, row.top()), size);
        let resp = ui.interact(b, Id::new(("bubble", chat, &m.id)), Sense::click());
        // a picture fills the top of the bubble (the hover ⌄ gets a dark backdrop there)
        let mut pic_top = (is_visual && media.is_some() && name_g.is_none() && fwd_g.is_none() && quote.is_none()) || sticker_bare;
        if m.kind == Kind::Sticker && ui.is_rect_visible(b) {
            if let Some(md) = &media {
                if let Some(t) = self.sticker_anim(ui.ctx(), &format!("{chat}/{}", m.id), &md.hash, resp.hovered()) {
                    thumb_tex = Some(t);
                }
            }
        }
        let fill = if m.kind == Kind::System {
            pal.system
        } else if sticker_bare {
            Color32::TRANSPARENT
        } else if m.from_me {
            pal.bubble_out
        } else {
            pal.bubble_in
        };
        if highlight {
            ui.painter().rect_filled(row.expand2(vec2(0.0, 2.0)), 0.0, Color32::from_rgba_unmultiplied(0, 168, 132, 40));
        }
        let rounding = if first {
            if m.from_me { CornerRadius { nw: 8, ne: 0, sw: 8, se: 8 } } else { CornerRadius { nw: 0, ne: 8, sw: 8, se: 8 } }
        } else {
            CornerRadius::same(8)
        };
        if fill != Color32::TRANSPARENT {
            // soft shadow
            ui.painter().rect_filled(b.translate(vec2(0.0, 1.0)), rounding, Color32::from_black_alpha(if pal.dark { 50 } else { 18 }));
            ui.painter().rect_filled(b, rounding, fill);
            if first {
                // tail
                let (a, c, d) = if m.from_me {
                    (b.right_top(), b.right_top() + vec2(8.0, 0.0), b.right_top() + vec2(0.0, 10.0))
                } else {
                    (b.left_top(), b.left_top() - vec2(8.0, 0.0), b.left_top() + vec2(0.0, 10.0))
                };
                ui.painter().add(egui::Shape::convex_polygon(vec![a, c, d], fill, Stroke::NONE));
            }
        }
        let p = ui.painter();
        let mut y = b.top() + pad.y;
        let left = b.left() + pad.x;
        let cw = content_w;
        // a quote or link card at the very top (the hover ⌄ goes inside it)
        let mut top_box: Option<Rect> = None;
        if let Some(g) = name_g {
            let gh = g.size().y;
            put(p, g, left, y, text_col);
            y += gh + 2.0;
        }
        if let Some((g, many)) = fwd_g {
            let gh = g.size().y;
            panels::forward_arrow(p, left, y + gh / 2.0, many, meta_col);
            p.galley(pos2(left + fwd_icon_w(many) + 4.0, y), g, meta_col);
            y += gh + 2.0;
        }
        if let Some((qid, ng, tg, col, group)) = quote {
            let qh = ng.size().y + tg.size().y + 12.0;
            let qr = Rect::from_min_size(pos2(left, y), vec2(cw, qh));
            if y == b.top() + pad.y {
                top_box = Some(qr);
            }
            p.rect_filled(qr, 6.0, pal.quote_bg);
            p.rect_filled(Rect::from_min_size(qr.min, vec2(4.0, qh)), CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 }, col);
            let nh = ng.size().y;
            put(p, ng, qr.left() + 12.0, qr.top() + 5.0, col);
            let tx = bidi::draw_x(&tg, qr.left() + 12.0, qr.right() - 8.0);
            p.galley(pos2(tx, qr.top() + 6.0 + nh), tg, pal.dim);
            let qresp = ui.interact(qr, Id::new(("quote", chat, &m.id)), Sense::click());
            if qresp.clicked() {
                // a private reply's quote is in the group (a status isn't a chat to open)
                match group {
                    Some(g) if g == STATUS => {}
                    Some(g) => {
                        actions.push(Action::Open(g));
                        actions.push(Action::JumpTo(qid));
                    }
                    None => actions.push(Action::JumpTo(qid)),
                }
            }
            y += qh + 4.0;
        }
        if let Some(c) = link_card {
            let cr = Rect::from_min_size(pos2(left, y), vec2(cw, c.h));
            if y == b.top() + pad.y {
                if c.big {
                    pic_top = true;
                } else {
                    top_box = Some(cr);
                }
            }
            let p = ui.painter();
            p.rect_filled(cr, 6.0, pal.quote_bg);
            let mut tx = cr.left() + 10.0;
            let mut ty = cr.top() + 8.0;
            if let Some(t) = &c.tex {
                if c.big {
                    p.image(t.id(), Rect::from_min_size(cr.min, vec2(cw, c.img_h)), crop_uv(t, cw / c.img_h), Color32::WHITE);
                    ty += c.img_h;
                } else {
                    p.image(t.id(), Rect::from_min_size(cr.min, vec2(76.0, 76.0)), square_uv(t), Color32::WHITE);
                    tx += 76.0;
                }
            }
            let right = cr.right() - 10.0;
            for (g, col) in [(c.title, text_col), (c.desc, pal.dim)] {
                if let Some(g) = g {
                    let gh = g.size().y;
                    p.galley(pos2(bidi::draw_x(&g, tx, right), ty), g, col);
                    ty += gh + 2.0;
                }
            }
            p.galley(pos2(tx, ty), c.host, pal.dim);
            let cresp = ui.interact(cr, Id::new(("link", chat, &m.id)), Sense::click());
            if cresp.clicked() {
                links::open(&c.url);
            }
            cresp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(&c.url);
            y += c.h + 4.0;
        }
        if let Some(md) = &media {
            let mr = Rect::from_min_size(pos2(left, y), media_size);
            if is_visual {
                let p = ui.painter();
                match &thumb_tex {
                    Some(t) => {
                        p.image(t.id(), mr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    None => {
                        p.rect_filled(mr, 6.0, pal.quote_bg);
                        let ic = match m.kind {
                            Kind::Video | Kind::Gif => icon::VIDEO,
                            Kind::Sticker => icon::STICKER,
                            _ => icon::PHOTO,
                        };
                        p.text(mr.center(), Align2::CENTER_CENTER, ic, font(30.0), pal.dim);
                    }
                }
                if matches!(m.kind, Kind::Video | Kind::Gif) {
                    p.circle_filled(mr.center(), 24.0, Color32::from_black_alpha(140));
                    p.text(mr.center(), Align2::CENTER_CENTER, icon::PLAY, font(20.0), Color32::WHITE);
                    if md.seconds > 0 {
                        let t = format!("{}:{:02}", md.seconds / 60, md.seconds % 60);
                        p.text(mr.left_bottom() + vec2(8.0, -8.0), Align2::LEFT_BOTTOM, t, font(11.5), Color32::WHITE);
                    }
                }
                let mresp = ui.interact(mr, Id::new(("media", chat, &m.id)), Sense::click());
                if mresp.clicked() {
                    actions.push(Action::View(chat.to_string(), m.id.clone()));
                }
                mresp.on_hover_cursor(egui::CursorIcon::PointingHand);
            } else if matches!(m.kind, Kind::Voice | Kind::Audio) || (m.kind == Kind::Document && media::is_audio_name(&md.file_name)) {
                self.voice_row(ui, chat, m, md, mr, actions);
            } else {
                let p = ui.painter();
                p.rect_filled(mr, 6.0, pal.quote_bg);
                let (ic, title, subtitle) = match m.kind {
                    Kind::Voice => (icon::MIC, "Voice message".to_string(), dur(md.seconds)),
                    Kind::Audio => (icon::PLAY, "Audio".to_string(), dur(md.seconds)),
                    _ => (icon::DOC, md.file_name.clone(), {
                        let ext = md.file_name.rsplit('.').next().filter(|e| e.len() <= 5 && *e != md.file_name).unwrap_or("").to_uppercase();
                        let size = media::human_size(md.size);
                        [ext, size].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
                    }),
                };
                p.text(pos2(mr.left() + 24.0, mr.center().y), Align2::CENTER_CENTER, ic, font(22.0), if m.kind == Kind::Voice { pal.accent } else { pal.dim });
                let tg = bidi::galley(p, &title, font(14.0), text_col, mr.width() - 90.0, 1);
                put(p, tg, mr.left() + 46.0, mr.top() + 9.0, text_col);
                p.text(pos2(mr.left() + 46.0, mr.top() + 36.0), Align2::LEFT_CENTER, subtitle, font(12.0), pal.dim);
                let local = md.local.clone().filter(|p| p.exists());
                // still uploading; a file already on this PC (or the demo's) opens anyway
                let pending = md.proto.is_empty() && local.is_none() && !self.demo;
                let bic = if local.is_some() { icon::OPEN } else if pending { icon::CLOCK } else { icon::DOWNLOAD };
                let br = Rect::from_center_size(pos2(mr.right() - 24.0, mr.center().y), vec2(34.0, 34.0));
                p.circle_stroke(br.center(), 16.0, Stroke::new(1.0, pal.dim));
                p.text(br.center(), Align2::CENTER_CENTER, bic, font(14.0), pal.dim);
                let dresp = ui.interact(mr, Id::new(("doc", chat, &m.id)), Sense::click());
                if dresp.clicked() && !pending {
                    // programs keep the careful path (saved, then shown in their folder);
                    // everything else opens: PDFs, text and videos in the app, the rest in
                    // its own app, from the media cache
                    match local {
                        Some(path) if media::is_risky(&path) => actions.push(Action::OpenFile(path)),
                        None if media::is_risky(std::path::Path::new(&md.file_name)) => actions.push(Action::Download(chat.to_string(), m.id.clone(), false)),
                        _ => actions.push(Action::View(chat.to_string(), m.id.clone())),
                    }
                }
                dresp.on_hover_cursor(egui::CursorIcon::PointingHand);
            }
            y += media_size.y + if body_g.is_some() { 4.0 } else { 0.0 };
        }
        if let Some(g) = once_g {
            let (gw, gh) = (g.size().x, g.size().y);
            let opened = m.status >= Status::Played;
            // the ① in green until it's opened (theirs, which you still have to open on your phone)
            let mark = if opened || m.from_me { meta_col } else { pal.accent };
            once_mark(ui.painter(), pos2(left + 10.0, y + 12.0), 8.5, mark);
            let gc = if opened { pal.dim } else { text_col };
            ui.painter().galley(pos2(left + 26.0, y + 12.0 - gh / 2.0), g, gc);
            let tip = if m.from_me {
                "You sent this as view once: it can't be opened again"
            } else if opened {
                "You opened this view-once message on your phone"
            } else {
                "View once: for your privacy, this opens only on your phone"
            };
            let or = ui.interact(Rect::from_min_size(pos2(left, y), vec2(26.0 + gw, 24.0)), Id::new(("once", chat, &m.id)), Sense::click());
            if or.on_hover_text(tip).clicked() {
                self.notice(tip);
            }
            y += 24.0;
        }
        let mut selected: Option<String> = None;
        if let Some(g) = body_g {
            let gx = bidi::draw_x(&g, left, left + cw);
            let gh = g.size().y;
            let at = pos2(gx, y);
            // the text is selectable (see below); Ctrl+C or Copy copies it.
            // Done here rather than by egui, whose selection only knows left-to-right text.
            // the whole width of the bubble, so a drag can start just before the first letter
            let text_rect = g.rect.translate(vec2(at.x, at.y));
            let tresp = ui.interact(Rect::from_x_y_ranges(b.x_range(), text_rect.y_range()), Id::new(("body", chat, &m.id)), Sense::click_and_drag());
            let hit = tresp.hover_pos().and_then(|hp| bidi::link_at(&g, &body_links, hp - at)).cloned();
            let mine = |s: &Option<(String, String, usize, usize)>| s.as_ref().is_some_and(|(c, i, ..)| c == chat && *i == m.id);
            // as in other apps: a press starts a selection, a double-click selects the word and a
            // triple-click the paragraph (dragging on adds whole ones), Shift+click extends
            let (pressed, down, shift, clicks) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.modifiers.shift, i.pointer.press_click_count()));
            if pressed && tresp.hovered() {
                if let Some(pp) = ui.input(|i| i.pointer.press_origin().or(i.pointer.interact_pos())) {
                    let unit = bidi::Unit::of_clicks(clicks);
                    let r = bidi::unit_at(&g, pp - at, unit);
                    if shift && unit == bidi::Unit::Char && mine(&self.msg_sel) {
                        if let Some(sel) = self.msg_sel.as_mut() {
                            sel.3 = r.start;
                            self.msg_sel_from = (sel.2..sel.2, unit);
                        }
                    } else {
                        self.msg_sel = Some((chat.to_string(), m.id.clone(), r.start, r.end));
                        self.msg_sel_from = (r, unit);
                    }
                }
            } else if pressed && mine(&self.msg_sel) {
                self.msg_sel = None;
            } else if down && mine(&self.msg_sel) && (tresp.dragged() || (tresp.is_pointer_button_down_on() && self.msg_sel_from.1 != bidi::Unit::Char)) {
                if let (Some(pp), Some(sel)) = (tresp.interact_pointer_pos(), self.msg_sel.as_mut()) {
                    let (from, unit) = &self.msg_sel_from;
                    let r = bidi::unit_at(&g, pp - at, *unit);
                    (sel.2, sel.3) = if r.start < from.start { (from.end, r.start) } else { (from.start, r.end.max(from.end)) };
                }
            }
            // what's searched for in this chat
            if let Some(f) = self.find.as_ref().filter(|f| !f.done.0.is_empty() && self.open.as_deref() == Some(chat)) {
                let found = find_text(&g.job.text, &f.done.0);
                if !found.is_empty() {
                    let rects = bidi::char_rects(&g);
                    let cur = f.hits.get(f.at) == Some(&m.id);
                    let col = if cur { Color32::from_rgba_unmultiplied(255, 152, 0, 150) } else { Color32::from_rgba_unmultiplied(255, 213, 0, 85) };
                    for r in found.into_iter().flat_map(|r| rects[r.start.min(rects.len())..r.end.min(rects.len())].iter()).filter(|r| r.is_positive()) {
                        ui.painter().rect_filled(r.translate(vec2(at.x, at.y)), 0.0, col);
                    }
                }
            }
            if let Some((_, _, a, b)) = self.msg_sel.clone().filter(|_| mine(&self.msg_sel)) {
                let (a, b) = (a.min(b), a.max(b));
                if a < b {
                    let sel_col = if pal.dark { Color32::from_rgba_unmultiplied(83, 189, 235, 90) } else { Color32::from_rgba_unmultiplied(2, 126, 181, 70) };
                    for r in bidi::char_rects(&g).iter().skip(a).take(b - a).filter(|r| r.is_positive()) {
                        ui.painter().rect_filled(r.translate(vec2(at.x, at.y)), 0.0, sel_col);
                    }
                    let t: String = g.job.text.chars().skip(a).take(b - a).collect();
                    if ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
                        ui.ctx().copy_text(t.clone());
                    }
                    selected = Some(t);
                }
            }
            if tresp.hovered() && hit.is_none() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
            }
            for r in &quote_bars {
                ui.painter().rect_filled(r.translate(at.to_vec2()), 1.5, text_col.gamma_multiply(0.4));
            }
            ui.painter().galley(at, g, text_col);
            if tresp.clicked() && hit.is_none() && ui.input(|i| i.modifiers.ctrl) {
                if let Some(url) = first_url(&m.text) {
                    links::open(&url);
                }
            }
            if let Some(t) = hit {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if tresp.clicked() && !ui.input(|i| i.modifiers.ctrl) {
                    match t {
                        bidi::Target::Url(url) => {
                            links::open(&url);
                        }
                        bidi::Target::Person(j) => {
                            let j = self.store.canon(&j);
                            if !self.store.is_me(&j) {
                                actions.push(Action::Open(j));
                            }
                        }
                    }
                }
            }
            y += gh;
        }
        if let Some(pl) = &poll {
            self.poll_block(ui, chat, m, pl, Rect::from_min_size(pos2(left, y), vec2(cw, poll_h)), actions);
            y += poll_h;
        }
        for (i, c) in cards.iter().enumerate() {
            self.draw_card(ui, chat, m, i, c, Rect::from_min_size(pos2(left, y + 4.0), vec2(cw, c.h)), text_col, link_col, actions);
            y += c.h + 6.0;
        }
        let p = ui.painter();
        // meta
        let meta_y = if meta_inline { y - 1.0 } else if media.is_some() && body_text.is_empty() && is_visual && cards.is_empty() { y - 4.0 } else { y + 15.0 };
        let mut mx = b.right() - pad.x;
        let on_picture = media.is_some() && body_text.is_empty() && is_visual && cards.is_empty() && !meta_inline;
        if on_picture {
            let bg = Rect::from_min_max(pos2(mx - meta_w - 8.0, meta_y - 18.0), pos2(mx + 2.0, meta_y));
            p.rect_filled(bg, 8.0, Color32::from_black_alpha(110));
        }
        let mc = if on_picture { Color32::WHITE } else { meta_col };
        if let Some(tg) = tick_g {
            let tw = tg.size().x;
            let col = tg.job.sections.first().map_or(mc, |s| s.format.color);
            let col = if on_picture && m.status < Status::Read { Color32::WHITE } else { col };
            let at = pos2(mx - tw, meta_y - tg.size().y + 1.0);
            // a tick pops when the message is delivered or read
            let k = pop_on_change(ui.ctx(), Id::new(("tick", chat, &m.id)), m.status as u64);
            if k < 1.0 {
                let c = at + tg.size() / 2.0;
                let gk = p.layout_no_wrap(tg.text().to_string(), font(13.0 * k), col);
                p.galley(c - gk.size() / 2.0, gk, col);
            } else {
                p.galley(at, tg, col);
            }
            mx -= tw + 3.0;
        }
        let mw = meta_g.size().x;
        let mh = meta_g.size().y;
        p.galley(pos2(mx - mw, meta_y - mh - 1.0), meta_g, mc);

        // reactions
        if !reactions.is_empty() {
            let mut t = String::new();
            let mut count = 0;
            for (e, n) in &reactions {
                t.push_str(e);
                count += n;
            }
            if count > 1 {
                t.push_str(&format!(" {count}"));
            }
            let g = p.layout_no_wrap(t, font(13.0), pal.text);
            let rw = g.size().x + 14.0;
            let rx = if m.from_me { b.right() - rw - 6.0 } else { b.left() + 6.0 };
            let rr = Rect::from_min_size(pos2(rx, b.bottom() - 4.0), vec2(rw, 24.0));
            // the pill pops when a reaction comes in or changes
            let k = react_k;
            let pill = Rect::from_center_size(rr.center(), rr.size() * k);
            p.rect_filled(pill, 12.0 * k, if pal.dark { theme::hex(0x202c33) } else { Color32::WHITE });
            p.rect_stroke(pill, 12.0 * k, Stroke::new(1.5, pal.chat_bg), StrokeKind::Outside);
            if k < 1.0 {
                let gk = p.layout_no_wrap(g.text().to_string(), font(13.0 * k), pal.text);
                p.galley(pill.center() - gk.size() / 2.0, gk, pal.text);
            } else {
                p.galley(rr.center() - g.size() / 2.0, g, pal.text);
            }
            // a click lists who reacted (and lets you take yours back)
            let listed = self.react_list.as_ref().is_some_and(|l| l.chat == chat && l.id == m.id);
            let resp = ui.interact(rr, Id::new(("reacts", chat, &m.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.hovered() && !listed {
                ui.painter().rect_filled(pill, 12.0, pal.hover.gamma_multiply(0.5));
            }
            if resp.clicked() {
                self.react_list = if listed { None } else { Some(ReactList { chat: chat.to_string(), id: m.id.clone(), at: rr, tab: None }) };
                self.react_bar = None;
            }
        }

        // hovering shows a react button beside the bubble and a ⌄ in its corner that opens the
        // menu, as in WhatsApp
        let bar_here = self.react_bar.as_ref().is_some_and(|r| r.chat == chat && r.id == m.id);
        let rb = Rect::from_center_size(pos2(if m.from_me { b.left() - 24.0 } else { b.right() + 24.0 }, b.center().y), vec2(32.0, 32.0));
        let can_hover = m.kind != Kind::System && self.select.is_none() && !ui.input(|i| i.pointer.is_decidedly_dragging());
        let hovering = (can_hover && ui.rect_contains_pointer(b.union(rb).expand2(vec2(6.0, 1.0)))) || bar_here;
        let hk = ease(ui.ctx().animate_bool_with_time(Id::new(("hover-acts", chat, &m.id)), hovering, anim_secs(0.12)));
        let mut open_menu = false;
        if hk > 0.0 {
            if bar_here {
                // the bar follows the message as the chat scrolls
                if let Some(bar) = &mut self.react_bar {
                    bar.at = rb;
                }
            }
            if !revoked {
                let rr = ui.interact(rb, Id::new(("react-btn", chat, &m.id)), Sense::click());
                let g = hov(ui, &rr);
                let p = ui.painter();
                p.circle_filled(rb.center() + vec2(0.0, 1.0), 15.0 * hk, Color32::from_black_alpha(((if pal.dark { 70.0 } else { 30.0 }) * hk) as u8));
                p.circle_filled(rb.center(), 15.0 * hk, (if pal.dark { theme::hex(0x202c33) } else { Color32::WHITE }).gamma_multiply(hk));
                let col = if bar_here { pal.accent } else { pal.dim.lerp_to_gamma(pal.text, g) };
                p.text(rb.center(), Align2::CENTER_CENTER, icon::EMOJI, font(15.0 + 1.5 * g), col.gamma_multiply(hk));
                if rr.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("React").clicked() {
                    self.react_bar = if bar_here { None } else { Some(ReactBar { chat: chat.to_string(), id: m.id.clone(), at: rb, full: false }) };
                }
            }
            // in the corner of the bubble, or of the quote / link card at its top
            let (cr, layers): (Rect, &[Color32]) = match top_box {
                Some(q) => (Rect::from_min_size(pos2(q.right() - 25.0, q.top() + 1.0), vec2(24.0, 20.0)), &[fill, pal.quote_bg]),
                None => (Rect::from_min_size(pos2(b.right() - 30.0, b.top() + 3.0), vec2(26.0, 22.0)), &[fill]),
            };
            let cresp = ui.interact(cr, Id::new(("menu-btn", chat, &m.id)), Sense::click());
            let p = ui.painter();
            if pic_top {
                p.circle_filled(cr.center(), 11.0, Color32::from_black_alpha((90.0 * hk) as u8));
            } else {
                // what's under it, fading out to the left so text under it doesn't look cut
                for col in layers {
                    let f = col.gamma_multiply(hk);
                    let grad = Rect::from_min_max(pos2(cr.left() - 14.0, cr.top()), pos2(cr.left() + 1.0, cr.bottom()));
                    let mut mesh = egui::Mesh::default();
                    mesh.colored_vertex(grad.left_top(), Color32::TRANSPARENT);
                    mesh.colored_vertex(grad.right_top(), f);
                    mesh.colored_vertex(grad.right_bottom(), f);
                    mesh.colored_vertex(grad.left_bottom(), Color32::TRANSPARENT);
                    mesh.add_triangle(0, 1, 2);
                    mesh.add_triangle(0, 2, 3);
                    p.add(mesh);
                    p.rect_filled(cr, CornerRadius { nw: 0, ne: 6, sw: 0, se: 0 }, f);
                }
            }
            let ccol = if pic_top { Color32::WHITE } else { meta_col.lerp_to_gamma(pal.text, hov(ui, &cresp)) };
            p.text(cr.center() + vec2(0.0, 1.0), Align2::CENTER_CENTER, icon::DOWN, font(11.0), ccol.gamma_multiply(hk));
            open_menu = cresp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
        }

        // context menu
        let chat_s = chat.to_string();
        let can_edit = m.from_me && !revoked && matches!(m.kind, Kind::Text) && now() - m.ts < 15 * 60;
        let can_delete = can_revoke(m);
        let has_media = media.as_ref().is_some_and(|md| !md.proto.is_empty());
        let copy_pic = media.is_some() && matches!(m.kind, Kind::Image | Kind::Sticker);
        let sticker = media.as_ref().filter(|md| m.kind == Kind::Sticker && !md.hash.is_empty()).map(|md| {
            let fav = self.store.stickers.iter().any(|f| f.hash == md.hash);
            (md.hash.clone(), md.proto.clone(), fav)
        });
        // a view-once message can't be copied, forwarded, starred or pinned (as on the phone)
        let once = m.once;
        let text = if once { String::new() } else { m.text.clone() };
        let mid = m.id.clone();
        let starred = m.starred;
        let mine = m.reactions.iter().find(|(w, _)| w == "me").map(|(_, e)| e.clone());
        let mut more_react = false;
        if m.kind == Kind::System || revoked {
            msg_menu(&resp, open_menu, |ui| {
                ui.set_min_width(170.0);
                if m.kind != Kind::System && mi(ui, icon::CHECK, "Select").clicked() {
                    actions.push(Action::Select(chat_s.clone(), mid.clone()));
                }
                if mi_col(ui, icon::DELETE, "Delete for me", Some(pal.danger)).clicked() {
                    actions.push(Action::AskDelete(chat_s.clone(), vec![mid.clone()], false));
                }
            });
            return;
        }
        if resp.double_clicked() {
            actions.push(Action::Reply(chat_s.clone(), mid.clone()));
        }
        let msg_pinned = resp.context_menu_opened() && self.store.chats.get(chat).is_some_and(|c| c.pinned_now(now()).contains(&m.id));
        // right-clicking anything in the bubble (text, sticker, picture, file…) opens the menu
        msg_menu(&resp, open_menu, |ui| {
            ui.set_min_width(190.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for e in QUICK_REACTIONS {
                    // yours is highlighted (clicking it again takes it back)
                    let on = mine.as_deref() == Some(e);
                    if ui.add(egui::Button::new(egui::RichText::new(e).font(font(20.0))).frame(on).fill(pal.selected).corner_radius(15.0).min_size(vec2(30.0, 30.0))).clicked() {
                        actions.push(Action::React(chat_s.clone(), mid.clone(), e.to_string()));
                        ui.close();
                    }
                }
                if ui.add(egui::Button::new(egui::RichText::new(icon::ADD).font(font(13.0)).color(pal.dim)).frame(false).min_size(vec2(30.0, 30.0))).on_hover_text("More reactions").clicked() {
                    more_react = true;
                    ui.close();
                }
            });
            ui.separator();
            if m.from_me && chat_s != STATUS && mi(ui, icon::INFO, "Message info").clicked() {
                actions.push(Action::MsgInfo(chat_s.clone(), mid.clone()));
            }
            if mi(ui, icon::REPLY, "Reply").clicked() {
                actions.push(Action::Reply(chat_s.clone(), mid.clone()));
            }
            if chat_s.ends_with("@g.us") && !m.from_me && !m.sender.is_empty() && mi(ui, icon::REPLY, "Reply privately").clicked() {
                actions.push(Action::ReplyPrivately(chat_s.clone(), mid.clone()));
            }
            // (a photo's caption is "Copy text", beside "Copy image")
            if !text.is_empty() && mi(ui, icon::COPY, if copy_pic { "Copy text" } else { "Copy" }).clicked() {
                // the selected part, if some of the text is selected
                actions.push(Action::Copy(selected.clone().unwrap_or_else(|| text.clone())));
            }
            if copy_pic && mi(ui, icon::COPY, "Copy image").clicked() {
                actions.push(Action::CopyImage(chat_s.clone(), mid.clone()));
            }
            if let Some((hash, proto, fav)) = &sticker {
                if mi(ui, icon::STICKER, if *fav { "Remove from favorites" } else { "Add to favorite stickers" }).clicked() {
                    actions.push(Action::FavSticker(hash.clone(), proto.clone(), !fav));
                }
            }
            if m.from_me && m.status == Status::Error && mi(ui, icon::RETRY, "Try again").clicked() {
                actions.push(Action::Retry(chat_s.clone(), mid.clone()));
            }
            if !once && mi(ui, icon::FORWARD, "Forward").clicked() {
                actions.push(Action::Forward(chat_s.clone(), mid.clone()));
            }
            if (!once || starred) && mi(ui, if starred { icon::STAR_FILL } else { icon::STAR }, if starred { "Unstar" } else { "Star" }).clicked() {
                actions.push(Action::Star(chat_s.clone(), mid.clone()));
            }
            if (!once || msg_pinned) && mi(ui, icon::PIN, if msg_pinned { "Unpin" } else { "Pin for everyone" }).clicked() {
                actions.push(Action::PinMsg(chat_s.clone(), mid.clone(), !msg_pinned));
            }
            if has_media && mi(ui, icon::DOWNLOAD, "Save to Downloads").clicked() {
                actions.push(Action::Save(chat_s.clone(), mid.clone()));
            }
            if can_edit && mi(ui, icon::EDIT, "Edit").clicked() {
                actions.push(Action::Edit(chat_s.clone(), mid.clone()));
            }
            if mi(ui, icon::CHECK, "Select").clicked() {
                actions.push(Action::Select(chat_s.clone(), mid.clone()));
            }
            if mi_col(ui, icon::DELETE, "Delete", Some(pal.danger)).clicked() {
                actions.push(Action::AskDelete(chat_s.clone(), vec![mid.clone()], can_delete));
            }
            if let Some(url) = first_url(&text) {
                ui.separator();
                if mi(ui, icon::OPEN, "Open link").clicked() {
                    links::open(&url);
                }
            }
        });
        if more_react {
            let at = ui.ctx().pointer_interact_pos().unwrap_or(b.center());
            self.emoji_q.clear();
            self.recent_emoji = self.settings.recent_emoji.clone();
            self.react_bar = Some(ReactBar { chat: chat_s.clone(), id: mid.clone(), at: Rect::from_center_size(at, vec2(2.0, 2.0)), full: true });
        }
        if resp.clicked() && ui.input(|i| i.modifiers.ctrl) {
            if let Some(url) = first_url(&text) {
                links::open(&url);
            }
        }
    }

    /// Lays out a message's cards (see `kinds.rs`).
    fn measure_cards(&mut self, ui: &Ui, chat: &str, m: &Msg, inner_max: f32) -> Vec<CardLayout> {
        if m.revoked || m.cards.is_empty() {
            return vec![];
        }
        let (pal, p) = (self.pal, ui.painter().clone());
        let w = inner_max.min(300.0);
        let cards = m.cards.iter().enumerate();
        cards
            .map(|(i, c)| {
                let tex = (!c.thumb.is_empty()).then(|| self.thumb(&format!("{chat}/{}/card{i}", m.id), &c.thumb)).flatten();
                let side = if c.person || (tex.is_some() && !c.map) { 60.0 } else { 0.0 };
                let tw = w - 24.0 - side;
                let title = (!c.title.is_empty()).then(|| bidi::galley(&p, &c.title, bold(14.5), pal.text, tw, 2));
                let sub = (!c.sub.is_empty()).then(|| bidi::galley(&p, &c.sub, font(13.0), pal.dim, tw, 6));
                let text_h = title.as_ref().map_or(0.0, |g| g.size().y) + sub.as_ref().map_or(0.0, |g| g.size().y + 2.0);
                let img_h = if c.map { 130.0 } else { 0.0 };
                let head_h = if text_h > 0.0 || side > 0.0 { (text_h + 18.0).max(if side > 0.0 { 64.0 } else { 0.0 }) } else { 0.0 };
                let h = img_h + head_h + c.buttons.len() as f32 * 38.0;
                CardLayout { tex, side, title, sub, text_h, img_h, head_h, w, h }
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_card(&mut self, ui: &mut Ui, chat: &str, m: &Msg, i: usize, l: &CardLayout, r: Rect, text_col: Color32, link_col: Color32, actions: &mut Vec<Action>) {
        let pal = self.pal;
        if !ui.is_rect_visible(r) {
            return;
        }
        let Some(c) = m.cards.get(i) else { return };
        ui.painter().rect_filled(r, 8.0, pal.quote_bg);
        let mut y = r.top();
        if l.img_h > 0.0 {
            let ir = Rect::from_min_size(r.min, vec2(r.width(), l.img_h));
            let round = CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 };
            match &l.tex {
                Some(t) => {
                    ui.painter().add(egui::epaint::RectShape::filled(ir, round, Color32::WHITE).with_texture(t.id(), crop_uv(t, ir.width() / ir.height())));
                }
                None => {
                    ui.painter().rect_filled(ir, round, pal.selected);
                }
            }
            // the place is in the middle of the map
            let at = ir.center();
            ui.painter().circle_filled(at + vec2(0.0, 1.0), 11.0, Color32::from_black_alpha(70));
            ui.painter().circle_filled(at, 10.0, Color32::WHITE);
            ui.painter().circle_filled(at, 7.0, theme::hex(0xea4335));
            y += l.img_h;
        }
        if l.head_h > 0.0 {
            let mut x = r.left() + 12.0;
            if l.side > 0.0 {
                let a = Rect::from_center_size(pos2(x + 22.0, y + l.head_h / 2.0), vec2(44.0, 44.0));
                match &l.tex {
                    Some(t) if !c.person => {
                        ui.painter().add(egui::epaint::RectShape::filled(a, 6.0, Color32::WHITE).with_texture(t.id(), square_uv(t)));
                    }
                    _ => self.draw_avatar(ui, a, if c.jid.is_empty() { &c.title } else { &c.jid }, &c.title),
                }
                x += l.side;
            }
            let mut ty = y + (l.head_h - l.text_h) / 2.0;
            let right = r.right() - 12.0;
            for (g, col) in [(&l.title, text_col), (&l.sub, pal.dim)] {
                if let Some(g) = g {
                    ui.painter().galley_with_override_text_color(pos2(bidi::draw_x(g, x, right), ty), g.clone(), col);
                    ty += g.size().y + 2.0;
                }
            }
            y += l.head_h;
        }
        for (k, b) in c.buttons.iter().enumerate() {
            let br = Rect::from_min_size(pos2(r.left(), y), vec2(r.width(), 38.0));
            let resp = ui.interact(br, Id::new(("card", chat, &m.id, i, k)), Sense::click());
            hover_rect(ui, &resp, br.shrink(2.0), 6.0, pal.selected.gamma_multiply(0.7));
            if y > r.top() + 1.0 {
                ui.painter().hline(br.x_range(), br.top(), Stroke::new(1.0, pal.dim.gamma_multiply(0.25)));
            }
            use crate::store::CardAct as A;
            let ic = match &b.act {
                A::Open(_) => icon::OPEN,
                A::Chat(_) => icon::SEND,
                A::Copy(_) => icon::COPY,
                A::Reply => icon::REPLY,
                A::Join { .. } => icon::PEOPLE,
            };
            let p = ui.painter();
            let g = bidi::galley(p, &b.label, font(14.0), link_col, br.width() - 56.0, 1);
            let w = g.size().x.min(br.width() - 56.0) + 22.0;
            let x = br.center().x - w / 2.0;
            p.text(pos2(x + 7.0, br.center().y), Align2::CENTER_CENTER, ic, font(13.0), link_col);
            let gy = br.center().y - g.size().y / 2.0;
            p.galley(pos2(bidi::draw_x(&g, x + 22.0, x + w), gy), g, link_col);
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            // where a link really goes
            let resp = match &b.act {
                A::Open(u) => resp.on_hover_text(u.chars().take(120).collect::<String>()),
                _ => resp,
            };
            if resp.clicked() {
                actions.push(Action::Card(chat.to_string(), m.id.clone(), b.label.clone(), b.act.clone()));
            }
            y += 38.0;
        }
    }

    /// While recording: discard, the time and a level meter, and send.
    fn recording_bar(&mut self, ui: &mut Ui, row: Rect) {
        let pal = self.pal;
        let Some((_, rec)) = &self.recorder else { return };
        let (secs, level) = (rec.seconds(), rec.level());
        let p = ui.painter().clone();
        // discard
        let db = Rect::from_center_size(pos2(row.left() + 30.0, row.bottom() - 31.0), vec2(40.0, 40.0));
        let dr = ui.interact(db, Id::new("rec-discard"), Sense::click());
        hover_circle(ui, &dr, db.center(), 20.0, pal.selected);
        p.text(db.center(), Align2::CENTER_CENTER, icon::DELETE, font(18.0), pal.danger);
        let dr = dr.on_hover_text("Discard");
        // red dot (blinking), time, level meter
        let field = Rect::from_min_max(pos2(row.left() + 60.0, row.top() + 10.0), pos2(row.right() - 64.0, row.bottom() - 10.0));
        p.rect_filled(field, 10.0, if pal.dark { theme::hex(0x2a3942) } else { Color32::WHITE });
        let blink = (rec.started.elapsed().as_millis() / 500) % 2 == 0;
        let cy = field.center().y;
        p.circle_filled(pos2(field.left() + 20.0, cy), 6.0, if blink { theme::hex(0xea0038) } else { theme::hex(0xea0038).gamma_multiply(0.35) });
        p.text(pos2(field.left() + 34.0, cy), Align2::LEFT_CENTER, dur(secs as u32), font(15.0), pal.text);
        let ml = field.left() + 90.0;
        let mw = (field.right() - 16.0 - ml).max(0.0);
        let bars = (mw / 6.0) as usize;
        // a meter that rises from the left with the voice
        for i in 0..bars {
            let x = ml + i as f32 * 6.0;
            let lit = (i as f32 / bars.max(1) as f32) < level;
            let h = if lit { 6.0 + 14.0 * (1.0 - i as f32 / bars.max(1) as f32) * level } else { 4.0 };
            p.rect_filled(Rect::from_center_size(pos2(x, cy), vec2(3.0, h)), 1.5, if lit { pal.accent } else { pal.dim.gamma_multiply(0.4) });
        }
        // send
        let sb = Rect::from_center_size(pos2(row.right() - 32.0, row.bottom() - 31.0), vec2(42.0, 42.0));
        let sr = ui.interact(sb, Id::new("rec-send"), Sense::click());
        p.circle_filled(sb.center(), 21.0, pal.accent);
        p.text(sb.center(), Align2::CENTER_CENTER, icon::SEND, font(17.0), if pal.dark { theme::hex(0x111b21) } else { Color32::WHITE });
        let sr = sr.on_hover_text("Send (Enter)");
        let enter = ui.input(|i| i.key_pressed(Key::Enter));
        let esc = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        if sr.clicked() || enter {
            self.finish_recording(true);
        } else if dr.clicked() || esc {
            self.finish_recording(false);
        }
    }

    /// A poll's options: tick, name, count and a bar for each. Clicking one votes.
    fn poll_block(&mut self, ui: &mut Ui, chat: &str, m: &Msg, pl: &crate::store::Poll, r: Rect, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let p = ui.painter().clone();
        let (counts, voters) = pl.tally();
        let most = counts.iter().copied().max().unwrap_or(0).max(1);
        let mine = pl.votes.get("me").cloned().unwrap_or_default();
        let sub = if pl.multi { "Select one or more" } else { "Select one" };
        p.text(pos2(r.left(), r.top() + 10.0), Align2::LEFT_CENTER, format!("{}  {sub}", icon::POLL), font(12.0), pal.dim);
        let mut y = r.top() + 22.0;
        for (i, opt) in pl.options.iter().enumerate() {
            let row = Rect::from_min_size(pos2(r.left(), y), vec2(r.width(), 46.0));
            let resp = ui.interact(row, Id::new(("poll", chat, &m.id, i)), Sense::click());
            hover_rect(ui, &resp, row, 6.0, pal.selected.gamma_multiply(0.5));
            let chosen = mine.contains(&i);
            let c = pos2(row.left() + 12.0, row.top() + 16.0);
            if chosen {
                p.circle_filled(c, 9.0, pal.accent);
                p.text(c, Align2::CENTER_CENTER, icon::CHECK, font(10.0), if pal.dark { theme::hex(0x111b21) } else { Color32::WHITE });
            } else {
                p.circle_stroke(c, 9.0, Stroke::new(1.5, pal.dim));
            }
            let g = bidi::galley(&p, opt, font(14.0), pal.text, r.width() - 70.0, 1);
            put(&p, g, row.left() + 30.0, row.top() + 7.0, pal.text);
            let n = counts.get(i).copied().unwrap_or(0);
            p.text(pos2(row.right() - 4.0, row.top() + 16.0), Align2::RIGHT_CENTER, n.to_string(), font(13.0), pal.dim);
            let bar = Rect::from_min_max(pos2(row.left() + 30.0, row.top() + 32.0), pos2(row.right() - 4.0, row.top() + 37.0));
            p.rect_filled(bar, 3.0, pal.dim.gamma_multiply(0.25));
            if n > 0 {
                let w = bar.width() * n as f32 / most.max(voters).max(1) as f32;
                p.rect_filled(Rect::from_min_size(bar.min, vec2(w, bar.height())), 3.0, pal.accent);
            }
            let names: Vec<String> = pl.votes.iter().filter(|(_, v)| v.contains(&i)).map(|(w, _)| if w == "me" { "You".to_string() } else { self.store.person_name(w) }).collect();
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            let resp = if names.is_empty() { resp } else { resp.on_hover_text(names.join("
")) };
            if resp.clicked() {
                actions.push(Action::Vote(chat.to_string(), m.id.clone(), i));
            }
            y += 46.0;
        }
    }

    /// A voice / audio message: play button, waveform (click to jump), time and speed.
    fn voice_row(&mut self, ui: &mut Ui, chat: &str, m: &Msg, md: &crate::store::Media, r: Rect, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let p = ui.painter().clone();
        let playing = self.player.as_ref().filter(|pl| pl.is(chat, &m.id));
        let loading = self.audio_loading.contains(&m.id) || self.want_play.as_ref().is_some_and(|w| w.1 == m.id);
        let (pos, length, paused) = match playing {
            Some(pl) => (pl.position(), pl.duration(), pl.paused()),
            None => (0.0, md.seconds as f32, true),
        };
        let speed = playing.map(|pl| pl.speed());
        let wave = if !md.waveform.is_empty() { md.waveform.clone() } else { playing.map(|pl| pl.waveform(64)).unwrap_or_default() };
        let voice = m.kind == Kind::Voice;

        // play / pause
        let bc = pos2(r.left() + 22.0, r.center().y);
        let bresp = ui.interact(Rect::from_center_size(bc, vec2(40.0, 40.0)), Id::new(("play", chat, &m.id)), Sense::click());
        let ic = if loading { icon::CLOCK } else if playing.is_some() && !paused { icon::PAUSE } else { icon::PLAY };
        p.circle_filled(bc, 19.0, if voice { pal.accent } else { theme::hex(0xf39c12) });
        p.text(bc + vec2(if ic == icon::PLAY { 1.5 } else { 0.0 }, 0.0), Align2::CENTER_CENTER, ic, font(15.0), Color32::WHITE);
        if bresp.clicked() {
            actions.push(Action::Play(chat.to_string(), m.id.clone()));
        }
        bresp.on_hover_cursor(egui::CursorIcon::PointingHand);

        // waveform; the played part in color
        let (wl, wr) = (r.left() + 52.0, r.right() - 8.0);
        let area = Rect::from_min_max(pos2(wl, r.top() + 6.0), pos2(wr, r.top() + 34.0));
        let n = (((wr - wl) / 5.0) as usize).clamp(10, 64);
        let frac = if length > 0.0 { (pos / length).clamp(0.0, 1.0) } else { 0.0 };
        let played = if voice { theme::hex(0x34b7f1) } else { theme::hex(0xf39c12) };
        for i in 0..n {
            let v = if wave.is_empty() {
                14.0
            } else {
                let (a, b) = (i * wave.len() / n, ((i + 1) * wave.len() / n).max(i * wave.len() / n + 1).min(wave.len()));
                wave[a..b].iter().copied().max().unwrap_or(0) as f32
            };
            let h = 3.0 + v / 100.0 * (area.height() - 4.0);
            let x = wl + (i as f32 + 0.5) * (wr - wl) / n as f32;
            let on = (i as f32 + 0.5) / n as f32 <= frac && playing.is_some();
            p.rect_filled(Rect::from_center_size(pos2(x, area.center().y), vec2(3.0, h)), 1.5, if on { played } else { pal.dim.gamma_multiply(0.55) });
        }
        if playing.is_some() {
            p.circle_filled(pos2(wl + frac * (wr - wl), area.center().y), 6.0, played);
        }
        let wresp = ui.interact(area, Id::new(("wave", chat, &m.id)), Sense::click_and_drag());
        if let Some(pp) = wresp.interact_pointer_pos() {
            let f = ((pp.x - wl) / (wr - wl)).clamp(0.0, 1.0);
            if wresp.clicked() || (wresp.dragged() && playing.is_some()) {
                actions.push(Action::Seek(chat.to_string(), m.id.clone(), f));
            }
        }
        wresp.on_hover_cursor(egui::CursorIcon::PointingHand);

        // time, and the speed while playing
        let t = if playing.is_some() { dur(pos as u32) } else { dur(md.seconds) };
        p.text(pos2(wl, r.bottom() - 9.0), Align2::LEFT_CENTER, t, font(11.5), pal.dim);
        if let Some(s) = speed {
            let label = format!("{}×", if s == 1.0 { "1".to_string() } else { format!("{s}") });
            let sr = Rect::from_center_size(pos2(wl + 62.0, r.bottom() - 9.0), vec2(34.0, 17.0));
            let sresp = ui.interact(sr, Id::new(("speed", chat, &m.id)), Sense::click());
            p.rect_filled(sr, 8.5, pal.dim.gamma_multiply(0.35));
            p.text(sr.center(), Align2::CENTER_CENTER, label, bold(11.0), pal.text);
            if sresp.clicked() {
                actions.push(Action::Speed);
            }
            sresp.on_hover_text("Playback speed");
        } else if !voice && !md.file_name.is_empty() {
            let g = bidi::galley(&p, &md.file_name, font(11.5), pal.dim, (wr - wl - 50.0).max(10.0), 1);
            put(&p, g, wl + 44.0, r.bottom() - 16.0, pal.dim);
        }
    }

    fn composer(&mut self, ui: &mut Ui, r: Rect, chat: &str, actions: &mut Vec<Action>) {
        let pal = self.pal;
        ui.painter().rect_filled(r, 0.0, pal.header);
        let mut top = r.top();
        // link preview of the draft
        if let Some((url, lp)) = self.editing.is_none().then(|| self.drafts.get(chat).and_then(|d| self.draft_link(d))).flatten() {
            let br = Rect::from_min_size(pos2(r.left() + 16.0, top + 8.0), vec2(r.width() - 70.0, 52.0));
            ui.painter().rect_filled(br, 8.0, if pal.dark { theme::hex(0x1d282f) } else { theme::hex(0xe9edef) });
            let mut tx = br.left() + 14.0;
            match &lp {
                Some(l) => {
                    if let Some(t) = (!l.thumb.is_empty()).then(|| self.thumb(&format!("draft-link/{url}"), &l.thumb)).flatten() {
                        let ir = Rect::from_min_size(br.min, vec2(52.0, 52.0));
                        ui.painter().image(t.id(), ir, square_uv(&t), Color32::WHITE);
                        tx = ir.right() + 12.0;
                    }
                    let w = br.right() - tx - 8.0;
                    let title = if l.title.is_empty() { links::domain(&l.url) } else { l.title.clone() };
                    let g = bidi::galley(ui.painter(), &title, bold(13.0), pal.text, w, 1);
                    put(ui.painter(), g, tx, br.top() + 8.0, pal.text);
                    let sub = if l.description.is_empty() { links::domain(&l.url) } else { l.description.replace('\n', " ") };
                    let g = bidi::galley(ui.painter(), &sub, font(12.5), pal.dim, w, 1);
                    put(ui.painter(), g, tx, br.top() + 28.0, pal.dim);
                }
                None => {
                    ui.painter().text(pos2(tx, br.center().y), Align2::LEFT_CENTER, format!("Loading preview of {}…", links::domain(&url)), font(13.0), pal.dim);
                }
            }
            let xr = Rect::from_center_size(pos2(r.right() - 30.0, br.center().y), vec2(30.0, 30.0));
            let x = ui.interact(xr, Id::new("link-x"), Sense::click());
            ui.painter().text(xr.center(), Align2::CENTER_CENTER, icon::CLOSE, font(13.0), pal.dim);
            if x.on_hover_text("Send without a preview").clicked() {
                self.link_dismissed.insert(url);
            }
            top += 64.0;
        }
        // reply / edit bar
        let bar = if let Some((c, mid)) = self.reply_to.clone().filter(|(c, _)| c == chat) {
            let src = self.reply_from.clone().unwrap_or(c);
            let group = (src != chat).then(|| self.store.chats.get(&src).map(|g| self.store.chat_name(g))).flatten();
            self.store.chats.get(&src).and_then(|ch| ch.find(&mid).map(|i| ch.messages[i].clone())).map(|m| {
                let name = if m.from_me { "You".to_string() } else { self.store.person_name(&m.sender) };
                let name = match &group {
                    Some(g) => format!("{name} · {g}"),
                    None => name,
                };
                let col = if m.from_me { pal.accent } else { theme::name_color(&m.sender, pal.dark) };
                (name, self.preview(&m), col, false)
            })
        } else if let Some((c, mid)) = self.editing.clone().filter(|(c, _)| c == chat) {
            self.store.chats.get(&c).and_then(|ch| ch.find(&mid).map(|i| ch.messages[i].clone())).map(|m| ("Edit message".to_string(), m.preview(), pal.accent, true))
        } else {
            None
        };
        if let Some((name, text, col, _editing)) = bar {
            let br = Rect::from_min_size(pos2(r.left() + 16.0, top + 8.0), vec2(r.width() - 70.0, 52.0));
            ui.painter().rect_filled(br, 8.0, if pal.dark { theme::hex(0x1d282f) } else { theme::hex(0xe9edef) });
            ui.painter().rect_filled(Rect::from_min_size(br.min, vec2(4.0, br.height())), CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 }, col);
            let g = bidi::galley(ui.painter(), &name, bold(13.0), col, br.width() - 30.0, 1);
            let name_y = br.top() + 15.0 - g.size().y / 2.0;
            put(ui.painter(), g, br.left() + 14.0, name_y, col);
            let g = bidi::galley(ui.painter(), &text.replace('\n', " "), font(13.5), pal.dim, br.width() - 30.0, 1);
            put(ui.painter(), g, br.left() + 14.0, br.top() + 27.0, pal.dim);
            let xr = Rect::from_center_size(pos2(r.right() - 30.0, br.center().y), vec2(30.0, 30.0));
            let x = ui.interact(xr, Id::new("bar-x"), Sense::click());
            ui.painter().text(xr.center(), Align2::CENTER_CENTER, icon::CLOSE, font(13.0), pal.dim);
            if x.clicked() || (!self.menu_open && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))) {
                if self.editing.take().is_some() {
                    self.drafts.remove(chat);
                }
                self.reply_to = None;
            }
            top += 64.0;
        }
        let row = Rect::from_min_max(pos2(r.left(), top), r.max);
        if self.recorder.as_ref().is_some_and(|(c, _)| c == chat) {
            self.recording_bar(ui, row);
            return;
        }
        // emoji + attach buttons
        let eb = Rect::from_center_size(pos2(row.left() + 30.0, row.bottom() - 31.0), vec2(40.0, 40.0));
        let er = ui.interact(eb, Id::new("emoji-btn"), Sense::click());
        let t = ease(ui.ctx().animate_bool_with_time(Id::new("emoji-btn-hl"), er.hovered() || self.emoji_open, anim_secs(0.12)));
        hover_circle_t(ui, &er, eb.center(), 20.0, pal.selected, t);
        ui.painter().text(eb.center(), Align2::CENTER_CENTER, icon::EMOJI, font(20.0), pal.dim);
        if er.on_hover_text("Emoji and stickers").clicked() {
            self.emoji_open = !self.emoji_open;
            // on the first tab (Stickers, unless Emoji was dragged before it)
            if self.emoji_open {
                self.sticker_tab = !self.settings.emoji_first;
            }
            self.recent_emoji = self.settings.recent_emoji.clone();
            self.emoji_q.clear();
            self.sticker_list = None;
        }
        let ab = Rect::from_center_size(pos2(row.left() + 74.0, row.bottom() - 31.0), vec2(40.0, 40.0));
        let ar = ui.interact(ab, Id::new("attach-btn"), Sense::click());
        hover_circle(ui, &ar, ab.center(), 20.0, pal.selected);
        ui.painter().text(ab.center(), Align2::CENTER_CENTER, icon::ADD, font(19.0), pal.dim);
        let mut pick = false;
        let mut new_poll = false;
        let mut contacts = false;
        let mut pick_media = false;
        let (mut camera, mut audio, mut location, mut event, mut sticker) = (false, false, false, false, false);
        if self.demo && ui.ctx().cumulative_frame_nr() == 2 && std::env::args().any(|a| a == "--attach-menu") {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&ar));
        }
        egui::Popup::menu(&ar).close_behavior(egui::PopupCloseBehavior::CloseOnClick).show(|ui| {
            ui.set_min_width(210.0);
            if panels::mi_tint(ui, icon::DOC, theme::hex(0x7f66ff), "Document").clicked() {
                pick = true;
            }
            if panels::mi_tint(ui, icon::PHOTO, theme::hex(0x007bfc), "Photos & videos").clicked() {
                pick_media = true;
            }
            if panels::mi_tint(ui, icon::CAMERA, theme::hex(0xff2e74), "Camera").clicked() {
                camera = true;
            }
            if panels::mi_tint(ui, icon::AUDIO, theme::hex(0xff7a29), "Audio").clicked() {
                audio = true;
            }
            if panels::mi_tint(ui, icon::MAP_PIN, theme::hex(0x1fa855), "Location").clicked() {
                location = true;
            }
            if panels::mi_tint(ui, icon::CONTACT, theme::hex(0x009de2), "Contact").clicked() {
                contacts = true;
            }
            if panels::mi_tint(ui, icon::POLL, theme::hex(0xffbc38), "Poll").clicked() {
                new_poll = true;
            }
            if panels::mi_tint(ui, icon::CALENDAR, theme::hex(0xd3396d), "Event").clicked() {
                event = true;
            }
            if panels::mi_tint(ui, icon::STICKER, theme::hex(0x02a698), "New sticker").clicked() {
                sticker = true;
            }
        });
        if camera {
            self.open_camera(chat);
        }
        if audio {
            let owner = crate::sys::own_window();
            self.stage_async(move || {
                let files = crate::sys::pick_audio(owner);
                (!files.is_empty()).then(|| media::stage_files(files))
            });
        }
        if location {
            self.open_location(chat);
        }
        if event {
            self.open_event(chat);
        }
        if sticker {
            self.new_sticker(chat);
        }
        if pick_media {
            let owner = crate::sys::own_window();
            self.stage_async(move || {
                let files = crate::sys::pick_media(owner);
                (!files.is_empty()).then(|| media::stage_files(files))
            });
        }
        if pick {
            // documents go as files, photos too (in full quality), as on WhatsApp
            let owner = crate::sys::own_window();
            self.stage_async(move || {
                let files = crate::sys::pick_files(owner);
                (!files.is_empty()).then(|| media::Staged { doc: true, ..media::stage_files(files) })
            });
        }
        if contacts {
            self.dialog = Some(Dialog::Pick(Picker::new(Pick::Contacts(chat.to_string()), self.contact_list(""), 0)));
        }
        if new_poll {
            self.dialog = Some(Dialog::Poll { chat: chat.to_string(), question: String::new(), options: vec![String::new(), String::new()], multi: false });
        }
        ar.on_hover_text("Attach");

        // text field
        let field = Rect::from_min_max(pos2(row.left() + 104.0, row.top() + 10.0), pos2(row.right() - 64.0, row.bottom() - 10.0));
        ui.painter().rect_filled(field, 10.0, if pal.dark { theme::hex(0x2a3942) } else { Color32::WHITE });
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(field.shrink2(vec2(12.0, 4.0))));
        let picks = self.mention_candidates(chat);
        if self.mention_sel >= picks.len() {
            self.mention_sel = 0;
        }
        let mut pick = None;
        // ":name" emoji suggestions (not while the @mention list shows; Esc closes them)
        let emoji_picks: Vec<&'static emojis::Emoji> = {
            let d = self.drafts.get(chat).map_or("", |d| d.as_str());
            match crate::emoji::typed_code(d) {
                Some(q) if picks.is_empty() && self.editing.is_none() && self.emoji_shut.as_deref() != Some(d) => crate::emoji::search(emoji_sections(ui.ctx()), q, 7),
                _ => vec![],
            }
        };
        if self.emoji_sel >= emoji_picks.len() {
            self.emoji_sel = 0;
        }
        let (mut emoji_pick, mut emoji_close) = (None, false);
        let draft = self.drafts.entry(chat.to_string()).or_default();
        // Enter sends; Shift+Enter is a new line (consumed before the TextEdit sees it)
        let text_id = egui::Id::new(("bidi_edit", "composer"));
        // typing or pasting while nothing has the keyboard (after clicking a message, say) goes
        // into the box, as in WhatsApp
        let typed = child.input(|i| !i.modifiers.ctrl && !i.modifiers.alt && i.events.iter().any(|e| matches!(e, egui::Event::Text(t) if !t.trim().is_empty())))
            || child.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
        if typed && self.dialog.is_none() && self.viewer.is_none() && self.attach.is_none() && self.snap.is_none() && child.memory(|m| m.focused().is_none()) {
            child.memory_mut(|m| m.request_focus(text_id));
        }
        let has_focus = child.memory(|m| m.has_focus(text_id));
        // Up in an empty box edits your last message (if it can still be edited), as on WhatsApp Web
        let last_mine = (draft.is_empty() && self.editing.is_none() && picks.is_empty())
            .then(|| self.store.chats.get(chat))
            .flatten()
            .and_then(|c| c.messages.iter().rev().find(|m| m.from_me && m.kind != Kind::System))
            .filter(|m| matches!(m.kind, Kind::Text) && !m.revoked && now() - m.ts < 15 * 60)
            .map(|m| m.id.clone());
        let mut send = false;
        if has_focus {
            if let Some(mid) = &last_mine {
                if child.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp)) {
                    actions.push(Action::Edit(chat.to_string(), mid.clone()));
                }
            }
            // egui's `consume_key` would also match Shift+Enter, which must insert a new line
            let enter_sends = self.settings.enter_sends || !picks.is_empty() || !emoji_picks.is_empty();
            child.input_mut(|i| {
                let before = i.events.len();
                i.events.retain(|e| !matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if !modifiers.shift && !modifiers.alt && modifiers.ctrl != enter_sends));
                send = i.events.len() != before;
                if !picks.is_empty() {
                    // the @mention list has the keys: Enter or Tab picks, arrows move
                    if i.consume_key(egui::Modifiers::NONE, Key::Tab) || send {
                        pick = Some(self.mention_sel);
                        send = false;
                    }
                    if i.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
                        self.mention_sel = (self.mention_sel + 1) % picks.len();
                    }
                    if i.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
                        self.mention_sel = (self.mention_sel + picks.len() - 1) % picks.len();
                    }
                }
                if !emoji_picks.is_empty() {
                    // the same keys for ":name" suggestions, and Esc closes them
                    if i.consume_key(egui::Modifiers::NONE, Key::Tab) || send {
                        emoji_pick = Some(self.emoji_sel);
                        send = false;
                    }
                    if i.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
                        self.emoji_sel = (self.emoji_sel + 1) % emoji_picks.len();
                    }
                    if i.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
                        self.emoji_sel = (self.emoji_sel + emoji_picks.len() - 1) % emoji_picks.len();
                    }
                    emoji_close = i.consume_key(egui::Modifiers::NONE, Key::Escape);
                }
            });
        }
        // a new line in a list starts its next item (and on an empty item, ends the list), and one
        // in a quote goes on with the quote, as in WhatsApp
        if has_focus && !send && picks.is_empty() && emoji_picks.is_empty() {
            let enter = |e: &egui::Event| matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, .. });
            if child.input(|i| i.events.iter().any(enter)) {
                let mut st = egui::TextEdit::load_state(child.ctx(), text_id).unwrap_or_default();
                if let Some((t, at)) = st.cursor.char_range().and_then(|r| r.single()).and_then(|c| crate::format::next_line(draft, c.index.0)) {
                    child.input_mut(|i| i.events.retain(|e| !enter(e)));
                    *draft = t;
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(at))));
                    st.store(child.ctx(), text_id);
                }
            }
        }
        if emoji_close {
            self.emoji_shut = Some(draft.clone());
        }
        let before = draft.clone();
        // the formatting shows as it's typed (see `bidi::typed_looks`)
        let (faint, code) = (pal.dim.gamma_multiply(0.8), code_bg(pal));
        let looks = move |t: &str, color: Color32| bidi::typed_looks(t, &font(15.0), color, faint, code);
        // a click on the formatting buttons leaves the keyboard with the box, and the words picked
        // in it (egui would take both away)
        let bar = ui.ctx().data(|d| d.get_temp::<Rect>(Id::new("format-bar")));
        let on_bar = bar.is_some_and(|b| ui.input(|i| i.pointer.interact_pos().is_some_and(|p| b.contains(p))));
        let surrender = ui.ctx().options(|o| o.input_options.surrender_focus_on);
        if on_bar {
            ui.ctx().options_mut(|o| o.input_options.surrender_focus_on = egui::SurrenderFocusOn::Never);
        }
        // scrolls once the text is taller than the box (the box grows up to 6 rows)
        let (resp, rows) = egui::ScrollArea::vertical()
            .id_salt("composer-scroll")
            .auto_shrink([false, false])
            .show(&mut child, |ui| {
                bidi::text_edit_styled(ui, draft, font(15.0), true, "composer", Some(&looks), |t| {
                    // (with a frame set, egui ignores `margin`)
                    t.frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(0, 6))).hint_text("Type a message").desired_width(f32::INFINITY).desired_rows(1)
                })
            })
            .inner;
        if on_bar {
            ui.ctx().options_mut(|o| o.input_options.surrender_focus_on = surrender);
        }
        if rows != self.composer_rows {
            self.composer_rows = rows;
            ui.ctx().request_repaint();
        }
        let changed = *draft != before;
        let empty = draft.trim().is_empty();
        if self.focus_composer {
            resp.request_focus();
            self.focus_composer = false;
        }
        // typing indicator
        if changed && !empty {
            let fresh = self.typing_sent.as_ref().is_some_and(|(c, t)| c == chat && t.elapsed() < Duration::from_secs(8));
            if !fresh {
                if let Some(c) = &self.conn {
                    c.typing(chat.to_string(), true);
                }
                self.typing_sent = Some((chat.to_string(), Instant::now()));
            }
        }
        if let Some((c, t)) = &self.typing_sent {
            if t.elapsed() > Duration::from_secs(6) {
                if let Some(conn) = &self.conn {
                    conn.typing(c.clone(), false);
                }
                self.typing_sent = None;
            }
        }
        // the @mention list, above the text field
        if !picks.is_empty() {
            let rh = 46.0;
            let size = vec2(field.width().min(360.0), rh * picks.len() as f32 + 8.0);
            let at = pos2(field.left(), field.top() - size.y - 8.0);
            egui::Area::new(Id::new("mention-list")).current_pos(at).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
                crate::motion::tag(ui, crate::motion::Motion::Slide(vec2(0.0, 10.0)), 0);
                let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter().rect_filled(r.translate(vec2(0.0, 2.0)), 10.0, Color32::from_black_alpha(if pal.dark { 90 } else { 35 }));
                ui.painter().rect_filled(r, 10.0, if pal.dark { theme::hex(0x233138) } else { Color32::WHITE });
                for (i, (name, jid)) in picks.iter().enumerate() {
                    let rr = Rect::from_min_size(pos2(r.left() + 4.0, r.top() + 4.0 + i as f32 * rh), vec2(r.width() - 8.0, rh));
                    let resp = ui.interact(rr, Id::new(("mention", i)), Sense::click());
                    if resp.hovered() && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                        self.mention_sel = i;
                    }
                    if i == self.mention_sel {
                        ui.painter().rect_filled(rr, 8.0, pal.selected);
                    }
                    let av = Rect::from_center_size(pos2(rr.left() + 24.0, rr.center().y), vec2(32.0, 32.0));
                    self.draw_avatar(ui, av, jid, name);
                    let p = ui.painter();
                    let w = rr.right() - av.right() - 20.0;
                    put(p, bidi::galley(p, name, font(14.5), pal.text, w, 1), av.right() + 12.0, rr.top() + 6.0, pal.text);
                    p.text(pos2(av.right() + 12.0, rr.top() + 33.0), Align2::LEFT_CENTER, crate::store::pretty_number(jid), font(12.0), pal.dim);
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        pick = Some(i);
                    }
                }
            });
        }
        if let Some(i) = pick {
            self.apply_mention(ui.ctx(), chat, &picks[i]);
        }
        // the ":name" suggestions, above the text field
        if !emoji_picks.is_empty() && !emoji_close {
            let rh = 38.0;
            let size = vec2(field.width().min(340.0), rh * emoji_picks.len() as f32 + 8.0);
            let at = pos2(field.left(), field.top() - size.y - 8.0);
            egui::Area::new(Id::new("emoji-suggest")).current_pos(at).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
                crate::motion::tag(ui, crate::motion::Motion::Slide(vec2(0.0, 10.0)), 0);
                let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter().rect_filled(r.translate(vec2(0.0, 2.0)), 10.0, Color32::from_black_alpha(if pal.dark { 90 } else { 35 }));
                ui.painter().rect_filled(r, 10.0, if pal.dark { theme::hex(0x233138) } else { Color32::WHITE });
                for (i, e) in emoji_picks.iter().enumerate() {
                    let rr = Rect::from_min_size(pos2(r.left() + 4.0, r.top() + 4.0 + i as f32 * rh), vec2(r.width() - 8.0, rh));
                    let resp = ui.interact(rr, Id::new(("emoji-suggest", i)), Sense::click());
                    if resp.hovered() && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                        self.emoji_sel = i;
                    }
                    if i == self.emoji_sel {
                        ui.painter().rect_filled(rr, 8.0, pal.selected);
                    }
                    let p = ui.painter();
                    p.text(pos2(rr.left() + 22.0, rr.center().y), Align2::CENTER_CENTER, e.as_str(), font(22.0), pal.text);
                    let code = e.shortcode().map(|c| format!(":{c}:")).unwrap_or_default();
                    let cg = p.layout_no_wrap(code, font(12.5), pal.dim);
                    let name_w = (rr.width() - 60.0 - cg.size().x - 12.0).max(20.0);
                    put(p, bidi::galley(p, e.name(), font(14.0), pal.text, name_w, 1), rr.left() + 44.0, rr.center().y - 9.0, pal.text);
                    p.galley(pos2(rr.right() - 10.0 - cg.size().x, rr.center().y - cg.size().y / 2.0), cg, pal.dim);
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        emoji_pick = Some(i);
                    }
                }
            });
        }
        if let Some(i) = emoji_pick {
            self.apply_emoji_code(ui.ctx(), chat, emoji_picks[i].as_str());
        }
        // buttons for formatting, above the words picked (not while they're being picked)
        let picked = ui.ctx().data(|d| d.get_temp::<Rect>(text_id.with("picked")));
        if let Some(at) = picked.filter(|_| has_focus && picks.is_empty() && emoji_picks.is_empty() && !self.emoji_open && !resp.is_pointer_button_down_on()) {
            if let Some(f) = self.format_bar(ui.ctx(), chat, at, r) {
                match f {
                    Fmt::Mark(m) => self.wrap_draft(ui.ctx(), chat, m),
                    Fmt::Lead(l) => self.lead_draft(ui.ctx(), chat, l),
                }
                ui.ctx().memory_mut(|m| m.request_focus(text_id));
                ui.ctx().request_repaint();
            }
        } else if bar.is_some() {
            ui.ctx().data_mut(|d| d.remove::<Rect>(Id::new("format-bar")));
        }
        // send button
        let sb = Rect::from_center_size(pos2(row.right() - 32.0, row.bottom() - 31.0), vec2(42.0, 42.0));
        let sr = ui.interact(sb, Id::new("send-btn"), Sense::click());
        // typing morphs the microphone into a green send button (it pops in with a little bounce)
        let lin = ui.ctx().animate_bool_with_time(Id::new("send-morph"), !empty, anim_secs(0.2));
        let down = ease(ui.ctx().animate_bool_with_time(Id::new("send-down"), sr.is_pointer_button_down_on(), anim_secs(0.08)));
        if lin < 1.0 {
            // nothing typed: the button records a voice message
            let k = 1.0 - ease(lin);
            hover_circle_t(ui, &sr, sb.center(), 21.0, pal.selected, hov(ui, &sr) * k);
            ui.painter().text(sb.center(), Align2::CENTER_CENTER, icon::MIC, font(18.0 * (0.6 + 0.4 * k)), pal.dim.gamma_multiply(k));
        }
        if lin > 0.0 {
            let k = ease_back(lin) * (1.0 - 0.08 * down);
            ui.painter().circle_filled(sb.center(), 21.0 * k, pal.accent);
            let fg = if pal.dark { theme::hex(0x111b21) } else { Color32::WHITE };
            ui.painter().text(sb.center() + vec2(-3.0 * (1.0 - ease(lin)), 0.0), Align2::CENTER_CENTER, icon::SEND, font((17.0 * k).max(1.0)), fg.gamma_multiply(ease(lin)));
        }
        if (sr.clicked() || send) && !empty {
            self.send_current();
            self.focus_composer = true;
        } else if sr.clicked() && self.editing.is_none() {
            match crate::audio::Recorder::start() {
                Ok(rec) => self.recorder = Some((chat.to_string(), rec)),
                Err(e) => self.notice(e),
            }
        }
        let sr = if empty && self.editing.is_none() { sr.on_hover_text("Record a voice message") } else { sr };
        let _ = sr;
        let _ = actions;

        // emoji picker
        if self.emoji_open {
            const GRID: f32 = 290.0;
            let w = 400.0f32.min(r.width() - 20.0);
            let pr = Rect::from_min_size(pos2(r.left() + 10.0, r.top() - GRID - 120.0), vec2(w, GRID + 110.0));
            let mut close = false;
            egui::Area::new(Id::new("emoji-picker")).current_pos(pr.min).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
                crate::motion::tag(ui, crate::motion::Motion::Slide(vec2(0.0, 10.0)), 0);
                egui::Frame::popup(ui.style()).fill(if pal.dark { theme::hex(0x233138) } else { Color32::WHITE }).show(ui, |ui| {
                    ui.set_width(w - 16.0);
                    // the tabs, in your order: drag one past the other to swap them
                    let order = if self.settings.emoji_first { [false, true] } else { [true, false] };
                    let mut tabs: Vec<(bool, egui::Response)> = vec![];
                    ui.horizontal(|ui| {
                        for stickers in order {
                            let label = if stickers { format!("{}  Stickers", icon::STICKER) } else { format!("{}  Emoji", icon::EMOJI) };
                            let on = self.sticker_tab == stickers;
                            let t = egui::RichText::new(label).font(font(13.5)).color(if on { pal.accent } else { pal.dim });
                            // (an id of its own, not one from its place in the row, so a drag carries on when the tabs swap)
                            let r = ui.add(egui::Button::new(t).frame(false).sense(Sense::hover())).rect;
                            let resp = ui.interact(r, Id::new(("picker-tab", stickers)), Sense::click_and_drag());
                            if resp.dragged() {
                                // lifted: a box around the one being moved
                                ui.painter().rect(resp.rect.expand2(vec2(6.0, 3.0)), 8.0, pal.selected, Stroke::new(1.0, pal.accent.gamma_multiply(0.7)), StrokeKind::Inside);
                                ui.painter().text(resp.rect.center(), Align2::CENTER_CENTER, if stickers { format!("{}  Stickers", icon::STICKER) } else { format!("{}  Emoji", icon::EMOJI) }, font(13.5), if on { pal.accent } else { pal.text });
                                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                            }
                            if resp.clicked() && !on {
                                self.sticker_tab = stickers;
                                self.sticker_list = None;
                            }
                            tabs.push((stickers, resp));
                        }
                    });
                    if let ([(first, a), (_, b)], Some(x)) = (tabs.as_slice(), ui.ctx().pointer_interact_pos().map(|p| p.x)) {
                        // the first one dragged past the second's middle, or the second past the first's
                        if (a.dragged() && x > b.rect.center().x) || (b.dragged() && x < a.rect.center().x) {
                            self.settings.emoji_first = *first;
                            self.settings.save();
                        }
                    }
                    if let Some((_, r)) = tabs.iter().find(|(_, r)| r.hovered() && !r.dragged()) {
                        r.clone().on_hover_text("Drag to change the order. The picker opens on the first tab.");
                    }
                    ui.separator();
                    if self.sticker_tab {
                        egui::ScrollArea::vertical().id_salt("sticker-grid").max_height(GRID + 64.0).auto_shrink([false, false]).show(ui, |ui| {
                            self.sticker_grid(ui, chat, actions);
                        });
                    } else if let Some(e) = self.emoji_panel(ui, w - 16.0, GRID, "compose") {
                        self.insert_emoji(ui.ctx(), chat, e);
                    }
                });
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                    close = true;
                }
            });
            if close {
                self.emoji_open = false;
            }
            if ui.input(|i| i.pointer.any_pressed()) {
                let pos = ui.input(|i| i.pointer.interact_pos());
                if let Some(pos) = pos {
                    if !pr.expand(10.0).contains(pos) && !eb.contains(pos) {
                        self.emoji_open = false;
                    }
                }
            }
        }
    }

    /// Runs `f` on a worker thread and hands its files to the send preview.
    fn stage_async(&self, f: impl FnOnce() -> Option<media::Staged> + Send + 'static) {
        let picked = self.picked.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            if let Some(s) = f() {
                picked.lock().unwrap().push(s);
                wake();
            }
        });
    }

    /// "Drop files here" while dragging, and the preview card before photos and files are sent.
    fn attach_ui(&mut self, ctx: &egui::Context) {
        let pal = self.pal;
        let screen = ctx.content_rect();
        if self.open.is_some() && ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::new("drop-hint")));
            p.rect_filled(screen, 0.0, Color32::from_black_alpha(170));
            p.text(screen.center(), Align2::CENTER_CENTER, format!("{}   Drop to send", icon::ADD), bold(22.0), Color32::WHITE);
        }
        let Some(a) = &self.attach else { return };
        if self.open.as_deref() != Some(a.chat.as_str()) && a.chat != STATUS {
            self.attach = None;
            return;
        }
        let (chat, files, tex, focus, once, doc) = (a.chat.clone(), a.files.clone(), a.tex.clone(), a.focus, a.once, a.doc);
        // view once: one photo or video, to a chat (not a status)
        let once_as = if chat != STATUS && files.len() == 1 && !doc { files.first().and_then(|f| once_kind(f)) } else { None };
        let all_audio = !doc && files.iter().all(|f| media::sends_as_audio(f));
        let once = once && once_as.is_some();
        let mut toggle_once = false;
        // Enter sends, Shift+Enter is a new line in the caption, Escape cancels
        let (mut send, mut cancel) = ctx.input_mut(|i| {
            let before = i.events.len();
            i.events.retain(|e| !matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if !modifiers.shift && !modifiers.ctrl && !modifiers.alt));
            (i.events.len() != before, i.consume_key(egui::Modifiers::NONE, Key::Escape))
        });
        let name = if chat == STATUS { "My status".to_string() } else { self.store.chats.get(&chat).map(|c| self.store.chat_name(c)).unwrap_or_default() };
        egui::Area::new(Id::new("attach-bg")).fixed_pos(pos2(0.0, 0.0)).order(egui::Order::Foreground).show(ctx, |ui| {
            if ui.interact(screen, Id::new("attach-block"), Sense::click()).clicked() {
                cancel = true;
            }
            ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(150));
        });
        let card = if pal.dark { theme::hex(0x233138) } else { Color32::WHITE };
        egui::Area::new(Id::new("attach-card")).order(egui::Order::Tooltip).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            crate::motion::tag(ui, crate::motion::Motion::Modal, 0);
            egui::Frame::popup(ui.style()).fill(card).inner_margin(18.0).corner_radius(12.0).show(ui, |ui| {
                let w = 460.0f32.min(screen.width() - 80.0);
                ui.set_width(w);
                ui.label(bidi::label(ui, &format!("Send to {name}"), bold(16.0), pal.text, w, 1));
                ui.add_space(10.0);
                if let Some(t) = tex.as_ref().filter(|_| !doc) {
                    let s = t.size_vec2();
                    let k = (w / s.x).min((screen.height() * 0.45) / s.y).min(1.0);
                    ui.vertical_centered(|ui| ui.image((t.id(), s * k)));
                    ui.add_space(6.0);
                }
                if tex.is_none() || files.len() > 1 || doc {
                    for f in files.iter().take(6) {
                        let n = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        let size = std::fs::metadata(f).map(|m| media::human_size(m.len())).unwrap_or_default();
                        let ic = if !doc && media::sends_as_audio(f) { icon::AUDIO } else { icon::DOC };
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(ic).font(font(13.5)).color(pal.text));
                            ui.label(bidi::label(ui, &media::display_file_name(&n), font(13.5), pal.text, w - 110.0, 1));
                            ui.label(egui::RichText::new(size).font(font(13.5)).color(pal.dim));
                        });
                    }
                    if files.len() > 6 {
                        ui.label(egui::RichText::new(format!("and {} more", files.len() - 6)).font(font(13.0)).color(pal.dim));
                    }
                    if doc && files.iter().any(|f| media::is_photo(f)) {
                        ui.label(egui::RichText::new("Photos go as files, in full quality").font(font(12.5)).color(pal.dim));
                    }
                    ui.add_space(6.0);
                }
                let draft = self.drafts.entry(chat.clone()).or_default();
                let hint = if all_audio { "Add a message" } else { "Add a caption" };
                let (faint, code) = (pal.dim.gamma_multiply(0.8), code_bg(pal));
                let looks = move |t: &str, color: Color32| bidi::typed_looks(t, &font(14.0), color, faint, code);
                let (te, _) = bidi::text_edit_styled(ui, draft, font(14.0), true, "caption", Some(&looks), |t| t.hint_text(hint).desired_rows(1).desired_width(f32::INFINITY));
                if focus {
                    te.request_focus();
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    // the ① that makes it view once, as on the phone
                    if let Some(kind) = once_as {
                        let (r, resp) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
                        let g = hov(ui, &resp);
                        let p = ui.painter();
                        if once {
                            p.circle_filled(r.center(), 17.0, pal.accent);
                        } else if g > 0.0 {
                            p.circle_filled(r.center(), 17.0, pal.hover.gamma_multiply(g));
                        }
                        once_mark(p, r.center(), 9.5, if once { Color32::WHITE } else { pal.dim.lerp_to_gamma(pal.text, g) });
                        let what = if kind == Kind::Video { "video" } else { "photo" };
                        let tip = if once { format!("View once is on: they can open this {what} once (click to turn it off)") } else { format!("Send as view once: they can open this {what} once") };
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
                            toggle_once = true;
                        }
                        if once {
                            ui.label(egui::RichText::new(if kind == Kind::Video { "Video set to view once" } else { "Photo set to view once" }).font(font(13.0)).color(pal.accent));
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if files.len() > 1 { format!("{}  Send {}", icon::SEND, files.len()) } else { format!("{}  Send", icon::SEND) };
                        if ui.add(egui::Button::new(egui::RichText::new(label).font(bold(14.0)).color(Color32::WHITE)).fill(pal.accent).min_size(vec2(96.0, 34.0)).corner_radius(17.0)).clicked() {
                            send = true;
                        }
                        if ui.add(egui::Button::new(egui::RichText::new("Cancel").font(font(14.0))).frame(false).min_size(vec2(80.0, 34.0))).clicked() {
                            cancel = true;
                        }
                    });
                });
            });
        });
        if let Some(a) = self.attach.as_mut() {
            a.focus = false;
            if toggle_once {
                a.once = !once;
                // back to the caption, to go on typing
                a.focus = true;
            }
        }
        if send {
            self.attach = None;
            self.send_files(chat, files, if once { SendAs::Once } else if doc { SendAs::Document } else { SendAs::Auto });
            self.focus_composer = true;
        } else if cancel {
            self.attach = None;
            self.focus_composer = true;
        }
    }

    /// A dimmed backdrop with a card in the middle. Returns true when it should close
    /// (backdrop clicked or Escape).
    fn modal(pal: Pal, ctx: &egui::Context, id: &str, width: f32, add: impl FnOnce(&mut Ui)) -> bool {
        Self::modal_at(pal, ctx, id, width, egui::Order::Tooltip, add)
    }

    /// [`Self::modal`] with its card on the `Foreground` layer, so the card's own pop-ups (a
    /// calendar, a list of times) open over it.
    fn modal_at(pal: Pal, ctx: &egui::Context, id: &str, width: f32, order: egui::Order, add: impl FnOnce(&mut Ui)) -> bool {
        let screen = ctx.content_rect();
        let mut close = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        // (motion.rs fades the backdrop and zooms the card in and out)
        egui::Area::new(Id::new((id, "bg"))).fixed_pos(pos2(0.0, 0.0)).order(egui::Order::Foreground).show(ctx, |ui| {
            if ui.interact(screen, Id::new((id, "block")), Sense::click()).clicked() {
                close = true;
            }
            ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(150));
        });
        let card = if pal.dark { theme::hex(0x233138) } else { Color32::WHITE };
        egui::Area::new(Id::new((id, "card"))).order(order).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            crate::motion::tag(ui, crate::motion::Motion::Modal, 0);
            egui::Frame::popup(ui.style()).fill(card).inner_margin(18.0).corner_radius(12.0).show(ui, |ui| {
                ui.set_width(width.min(screen.width() - 80.0));
                ui.set_max_height(screen.height() - 120.0);
                add(ui);
            });
        });
        close
    }

    fn dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(d) = self.dialog.take() else { return };
        let pal = self.pal;
        let title = |ui: &mut Ui, t: &str| {
            ui.label(egui::RichText::new(t).font(bold(16.0)).color(pal.text));
            ui.add_space(10.0);
        };
        let primary = |ui: &mut Ui, t: &str, enabled: bool| {
            ui.add_enabled(enabled, egui::Button::new(egui::RichText::new(t).font(bold(14.0)).color(Color32::WHITE)).fill(pal.accent).min_size(vec2(96.0, 34.0)).corner_radius(17.0)).clicked()
        };
        let cancel_btn = |ui: &mut Ui| ui.add(egui::Button::new(egui::RichText::new("Cancel").font(font(14.0))).frame(false).min_size(vec2(80.0, 34.0))).clicked();
        match d {
            Dialog::Location(l) => {
                if let Some(l) = self.location_dialog(ctx, l) {
                    self.dialog = Some(Dialog::Location(l));
                }
            }
            Dialog::Event(e) => {
                if let Some(e) = self.event_dialog(ctx, e) {
                    self.dialog = Some(Dialog::Event(e));
                }
            }
            Dialog::Sticker(st) => {
                if let Some(st) = self.sticker_dialog(ctx, st) {
                    self.dialog = Some(Dialog::Sticker(st));
                }
            }
            Dialog::Poll { chat, mut question, mut options, mut multi } => {
                let mut done = None;
                let mut close = Self::modal(pal, ctx, "poll-dialog", 420.0, |ui| {
                    title(ui, "Create poll");
                    ui.label(egui::RichText::new("Question").font(font(13.0)).color(pal.dim));
                    let (qr, _) = bidi::text_edit(ui, &mut question, font(14.0), false, "poll-question", |t| t.hint_text("Ask a question").desired_width(f32::INFINITY));
                    if just_opened(ui.ctx(), Id::new("poll-dialog-focus")) {
                        qr.request_focus();
                    }
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("Options").font(font(13.0)).color(pal.dim));
                    let mut remove = None;
                    for (i, o) in options.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            let w = ui.available_width() - 30.0;
                            bidi::text_edit(ui, o, font(14.0), false, &format!("poll-option-{i}"), |t| t.hint_text("+ Add").desired_width(w));
                            if ui.add(egui::Button::new(icon::CLOSE).frame(false)).on_hover_text("Remove").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        options.remove(i);
                    }
                    // always one empty row at the end to type the next option into (up to 12)
                    if options.len() < 12 && options.last().is_none_or(|o| !o.trim().is_empty()) {
                        options.push(String::new());
                    }
                    ui.add_space(8.0);
                    check(ui, &mut multi, "Allow multiple answers");
                    ui.add_space(12.0);
                    let filled: Vec<String> = options.iter().map(|o| o.trim().to_string()).filter(|o| !o.is_empty()).collect();
                    let mut unique = filled.clone();
                    unique.sort();
                    unique.dedup();
                    let ok = !question.trim().is_empty() && filled.len() >= 2 && unique.len() == filled.len();
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 36.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if primary(ui, &format!("{}  Send", icon::SEND), ok) {
                            done = Some(filled.clone());
                        }
                        if cancel_btn(ui) {
                            done = Some(vec![]);
                        }
                        if unique.len() != filled.len() {
                            ui.label(egui::RichText::new("Options must differ").font(font(12.0)).color(pal.danger));
                        }
                    });
                });
                if let Some(opts) = done {
                    close = true;
                    if !opts.is_empty() {
                        self.send_poll(chat.clone(), question.trim().to_string(), opts, multi);
                    }
                }
                if !close {
                    self.dialog = Some(Dialog::Poll { chat, question, options, multi });
                }
            }
            Dialog::Delete { chat, ids, everyone } => {
                let (mut all, mut me, mut no) = (false, false, false);
                let title = if ids.len() == 1 { "Delete message?".to_string() } else { format!("Delete {} messages?", ids.len()) };
                let close = Self::modal(pal, ctx, "delete", 360.0, |ui| {
                    ui.label(egui::RichText::new(&title).font(bold(16.0)).color(pal.text));
                    ui.add_space(18.0);
                    let btn = |ui: &mut Ui, t: &str| {
                        ui.add(egui::Button::new(egui::RichText::new(t).font(bold(14.0)).color(pal.accent)).stroke(Stroke::new(1.0, pal.line)).min_size(vec2(170.0, 34.0)).corner_radius(17.0)).clicked()
                    };
                    ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                        if everyone {
                            all = btn(ui, "Delete for everyone");
                            ui.add_space(6.0);
                        }
                        me = btn(ui, "Delete for me");
                        ui.add_space(6.0);
                        no = cancel_btn(ui);
                    });
                });
                if all || me {
                    for id in ids {
                        self.run(ctx, if all { Action::Delete(chat.clone(), id) } else { Action::DeleteForMe(chat.clone(), id) });
                    }
                    self.select = None;
                } else if !(close || no) {
                    self.dialog = Some(Dialog::Delete { chat, ids, everyone });
                }
            }
            Dialog::Confirm { text, button, chat, act } => {
                let (mut yes, mut no) = (false, false);
                // red only for what takes something away
                let fill = if matches!(act, ChatAct::Join { .. }) { pal.accent } else { pal.danger };
                let close = Self::modal(pal, ctx, "confirm", 380.0, |ui| {
                    ui.label(bidi::label(ui, &text, font(15.0), pal.text, ui.available_width(), 10));
                    ui.add_space(16.0);
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 36.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        yes = ui.add(egui::Button::new(egui::RichText::new(&button).font(bold(14.0)).color(Color32::WHITE)).fill(fill).min_size(vec2(96.0, 34.0)).corner_radius(17.0)).clicked();
                        no = cancel_btn(ui);
                    });
                });
                if yes {
                    self.run(ctx, Action::Act(chat, act));
                } else if !(close || no) {
                    self.dialog = Some(Dialog::Confirm { text, button, chat, act });
                }
            }
            Dialog::Clear { chat, mut keep_starred } => {
                let (mut yes, mut no) = (false, false);
                let close = Self::modal(pal, ctx, "clear", 380.0, |ui| {
                    ui.label(egui::RichText::new("Clear this chat?").font(bold(16.0)).color(pal.text));
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("Its messages will be deleted from this computer and your phone. The chat stays in the list.").font(font(14.0)).color(pal.dim));
                    ui.add_space(12.0);
                    check(ui, &mut keep_starred, "Keep starred messages");
                    ui.add_space(16.0);
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 36.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        yes = ui.add(egui::Button::new(egui::RichText::new("Clear chat").font(bold(14.0)).color(Color32::WHITE)).fill(pal.danger).min_size(vec2(110.0, 34.0)).corner_radius(17.0)).clicked();
                        no = cancel_btn(ui);
                    });
                });
                if yes {
                    let last = self.store.chats.get(&chat).and_then(last_ref);
                    self.run(ctx, Action::Act(chat, ChatAct::Clear { keep_starred, last }));
                } else if !(close || no) {
                    self.dialog = Some(Dialog::Clear { chat, keep_starred });
                }
            }
            Dialog::Pick(p) => self.pick_ui(ctx, p),
            Dialog::Logout => {
                let (mut yes, mut no) = (false, false);
                let close = Self::modal(pal, ctx, "logout", 380.0, |ui| {
                    ui.label(egui::RichText::new("Log out?").font(bold(16.0)).color(pal.text));
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("Your phone stays signed in. To use WhatsApp-rs again, link it with the QR code.").font(font(14.0)).color(pal.dim));
                    ui.add_space(16.0);
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 36.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        yes = ui.add(egui::Button::new(egui::RichText::new("Log out").font(bold(14.0)).color(Color32::WHITE)).fill(pal.danger).min_size(vec2(96.0, 34.0)).corner_radius(17.0)).clicked();
                        no = cancel_btn(ui);
                    });
                });
                if yes {
                    match &self.conn {
                        Some(c) => c.logout(),
                        None => self.notice("Demo mode: you can't log out."),
                    }
                } else if !(close || no) {
                    self.dialog = Some(Dialog::Logout);
                }
            }
        }
    }

    /// The keyboard shortcuts window.
    fn keys_ui(&mut self, ctx: &egui::Context) {
        if !self.keys_open {
            return;
        }
        let pal = self.pal;
        let max_h = (ctx.content_rect().height() - 200.0).max(200.0);
        let mut ok = false;
        let close = Self::modal(pal, ctx, "keys", 470.0, |ui| {
            ui.label(egui::RichText::new("Keyboard shortcuts").font(bold(16.0)).color(pal.text));
            ui.add_space(8.0);
            egui::ScrollArea::vertical().max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                for (what, keys) in KEYS {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
                    let p = ui.painter();
                    let start = keycaps(p, pal, keys, r.right() - 4.0, r.center().y);
                    let g = bidi::galley(p, what, font(14.0), pal.text, (start - r.left() - 12.0).max(10.0), 1);
                    put(p, g, r.left() + 2.0, r.center().y - 9.0, pal.text);
                }
            });
            ui.add_space(10.0);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 36.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ok = ui.add(egui::Button::new(egui::RichText::new("OK").font(bold(14.0)).color(Color32::WHITE)).fill(pal.accent).min_size(vec2(96.0, 34.0)).corner_radius(17.0)).clicked();
            });
        });
        if close || ok {
            self.keys_open = false;
        }
    }

    /// The dialog that picks people or chats: search, a list with pictures, what's picked,
    /// and for forwarding also the message itself and a note to send along.
    ///
    /// Keyboard: type to search, ↑/↓ to move, Enter to pick; Enter again goes ahead. Escape
    /// clears the search, then closes.
    fn pick_ui(&mut self, ctx: &egui::Context, mut d: Picker) {
        const ROW: f32 = 54.0;
        const HEAD: f32 = 30.0;
        let pal = self.pal;
        let forward = matches!(d.kind, Pick::Forward(_));
        let group = matches!(d.kind, Pick::NewGroup);
        let (heading, verb) = match &d.kind {
            Pick::NewGroup => ("New group", "Create"),
            Pick::Forward(_) => ("Forward to", "Forward"),
            Pick::AddMembers(_) => ("Add members", "Add"),
            Pick::Contacts(_) => ("Send contacts", "Send"),
            Pick::Block => ("Block contacts", "Block"),
        };
        let field_bg = if pal.dark { theme::hex(0x2a3942) } else { pal.field };
        let edit_id = |salt: &str| Id::new(("bidi_edit", salt));
        let mut submit = false;
        let mut cancel = false;
        let mut reveal = false;

        // keys first, before the text boxes see them
        if !d.q.is_empty() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            d.q.clear();
            d.cur = 0;
            d.to_top = true;
        }
        let shown = pick_matches(&d.items, &d.q);
        d.cur = d.cur.min(shown.len().saturating_sub(1));
        let (up, down, enter) = ctx.input_mut(|i| {
            // (a held Enter must not pick someone and then send right away)
            let fresh = i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, repeat: false, .. }));
            let m = egui::Modifiers::NONE;
            (i.count_and_consume_key(m, Key::ArrowUp), i.count_and_consume_key(m, Key::ArrowDown), i.consume_key(m, Key::Enter) && fresh)
        });
        if up + down > 0 && !shown.is_empty() {
            let lit = d.moved || !d.q.is_empty();
            if down > 0 {
                // the first press only lights up the first row
                let first = usize::from(!lit && d.cur == 0);
                d.cur = (d.cur + down - first).min(shown.len() - 1);
            } else {
                d.cur = d.cur.saturating_sub(up);
            }
            d.moved = true;
            reveal = true;
        }
        if enter {
            if ctx.memory(|m| m.has_focus(edit_id("pick-note"))) {
                submit = d.ready();
            } else if ctx.memory(|m| m.has_focus(edit_id("group-name"))) {
                ctx.memory_mut(|m| m.request_focus(edit_id("pick-search")));
            } else if d.moved || !d.q.trim().is_empty() {
                if let Some(&i) = shown.get(d.cur) {
                    let jid = d.items[i].0.clone();
                    d.toggle(&jid);
                    if !d.q.is_empty() {
                        d.q.clear();
                        d.cur = 0;
                        d.to_top = true;
                    }
                    d.moved = false;
                }
            } else {
                submit = d.ready();
            }
        }
        let shown = pick_matches(&d.items, &d.q);

        let list_h = (ctx.content_rect().height() - 400.0 - if group { 46.0 } else { 0.0 }).clamp(110.0, 380.0);
        let close = Self::modal(pal, ctx, "pick", 440.0, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let full = ui.available_width();

            // title and close button
            let (tr, _) = ui.allocate_exact_size(vec2(full, 30.0), Sense::hover());
            ui.painter().text(pos2(tr.left(), tr.center().y), Align2::LEFT_CENTER, heading, bold(17.0), pal.text);
            let xb = Rect::from_center_size(pos2(tr.right() - 14.0, tr.center().y), vec2(32.0, 32.0));
            let xr = ui.interact(xb, Id::new("pick-close"), Sense::click());
            hover_circle(ui, &xr, xb.center(), 16.0, pal.selected);
            ui.painter().text(xb.center(), Align2::CENTER_CENTER, icon::CLOSE, font(13.0), pal.dim);
            cancel |= xr.on_hover_text("Close").clicked();
            ui.add_space(10.0);

            if let Pick::Forward(msgs) = &d.kind {
                self.forward_preview(ui, msgs);
                ui.add_space(10.0);
            }

            // a rounded text box with an icon in front
            let pill = |ui: &mut Ui, w: f32, ic: &str, text: &mut String, salt: &str, hint: &str| {
                let (r, bg) = ui.allocate_exact_size(vec2(w, 38.0), Sense::click());
                ui.painter().rect_filled(r, 19.0, field_bg);
                ui.painter().text(pos2(r.left() + 20.0, r.center().y), Align2::CENTER_CENTER, ic, font(14.0), pal.dim);
                let inner = Rect::from_min_max(pos2(r.left() + 40.0, r.top() + 7.0), pos2(r.right() - 16.0, r.bottom() - 2.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
                let (te, _) = bidi::text_edit(&mut child, text, font(15.0), false, salt, |t| {
                    t.frame(egui::Frame::NONE).hint_text(hint).desired_width(f32::INFINITY).margin(vec2(0.0, 5.0))
                });
                if bg.clicked() {
                    te.request_focus();
                }
                te
            };
            let opened = just_opened(ui.ctx(), Id::new("pick-opened"));
            if group {
                let te = pill(ui, full, icon::PEOPLE, &mut d.subject, "group-name", "Group name");
                if opened {
                    te.request_focus();
                }
                ui.add_space(8.0);
            }
            let before = d.q.clone();
            let te = pill(ui, full, icon::SEARCH, &mut d.q, "pick-search", "Search name or number");
            if opened && !group {
                te.request_focus();
            }
            if d.q != before {
                d.cur = 0;
                d.moved = false;
                d.to_top = true;
                ui.ctx().request_repaint();
            }
            ui.add_space(8.0);

            // the list, with headings between chats and contacts while not searching
            // (`shown` is from before this frame's typing, so it goes by the search from then)
            let heads = before.trim().is_empty() && d.recent > 0;
            let mut area = egui::ScrollArea::vertical().id_salt("pick-list").max_height(list_h).min_scrolled_height(list_h).auto_shrink([false, false]);
            if std::mem::take(&mut d.to_top) {
                area = area.vertical_scroll_offset(0.0);
            }
            area.show_viewport(ui, |ui, view| {
                let top_of = |k: usize| k as f32 * ROW + if heads { HEAD + if k >= d.recent { HEAD } else { 0.0 } } else { 0.0 };
                let total = if shown.is_empty() { list_h } else { top_of(shown.len() - 1) + ROW };
                let (x0, y0) = (ui.max_rect().left(), ui.max_rect().top());
                ui.set_height(total);
                if shown.is_empty() {
                    ui.painter().text(pos2(x0 + full / 2.0, y0 + list_h / 2.0), Align2::CENTER_CENTER, "No chats or contacts found", font(14.0), pal.dim);
                }
                if heads {
                    let head = |y: f32, t: &str| ui.painter().text(pos2(x0 + 8.0, y0 + y + HEAD / 2.0), Align2::LEFT_CENTER, t, bold(12.5), pal.accent);
                    head(0.0, "Recent chats");
                    if d.recent < shown.len() {
                        head(top_of(d.recent) - HEAD, "Contacts");
                    }
                }
                let lit = d.moved || !before.trim().is_empty();
                let mut toggled = None;
                for (k, &i) in shown.iter().enumerate() {
                    let y = top_of(k);
                    let r = Rect::from_min_size(pos2(x0, y0 + y), vec2(full, ROW));
                    if k == d.cur && reveal {
                        ui.scroll_to_rect(r, None);
                    }
                    if y + ROW < view.top() || y > view.bottom() {
                        continue;
                    }
                    let (jid, name) = &d.items[i];
                    let resp = ui.interact(r, Id::new(("pick-row", jid)), Sense::click());
                    let bg = r.shrink2(vec2(0.0, 1.0));
                    if lit && k == d.cur {
                        ui.painter().rect_filled(bg, 8.0, pal.selected);
                    }
                    hover_rect(ui, &resp, bg, 8.0, pal.selected);
                    let av = Rect::from_center_size(pos2(r.left() + 28.0, r.center().y), vec2(40.0, 40.0));
                    self.draw_avatar(ui, av, jid, name);
                    let on = d.picked.contains(jid);
                    let sub = if jid.ends_with("@g.us") {
                        "Group".to_string()
                    } else if *jid == self.store.me {
                        "Message yourself".to_string()
                    } else if name.starts_with('+') || !jid.ends_with("@s.whatsapp.net") {
                        String::new()
                    } else {
                        crate::store::pretty_number(jid)
                    };
                    let p = ui.painter();
                    let (tx, tw) = (av.right() + 12.0, (r.right() - 44.0 - av.right() - 12.0).max(20.0));
                    let g = bidi::galley(p, name, font(15.5), pal.text, tw, 1);
                    let ny = if sub.is_empty() { r.center().y - g.size().y / 2.0 } else { r.top() + 7.0 };
                    put(p, g, tx, ny, pal.text);
                    if !sub.is_empty() {
                        put(p, bidi::galley(p, &sub, font(12.5), pal.dim, tw, 1), tx, r.top() + 29.0, pal.dim);
                    }
                    // a round tick box
                    let c = pos2(r.right() - 24.0, r.center().y);
                    let t = ease(ui.ctx().animate_bool_with_time(resp.id.with("on"), on, anim_secs(0.14)));
                    if t < 1.0 {
                        p.circle_stroke(c, 10.0, Stroke::new(1.5, pal.dim));
                    }
                    if t > 0.0 {
                        p.circle_filled(c, 11.0 * t, pal.accent);
                        p.text(c, Align2::CENTER_CENTER, icon::CHECK, font(12.0), Color32::WHITE.gamma_multiply(t));
                    }
                    if resp.clicked() {
                        toggled = Some((k, jid.clone()));
                    }
                }
                if let Some((k, jid)) = toggled {
                    d.toggle(&jid);
                    d.cur = k;
                    d.moved = false;
                    te.request_focus();
                }
            });
            let (line, _) = ui.allocate_exact_size(vec2(full, 1.0), Sense::hover());
            ui.painter().rect_filled(line, 0.0, pal.selected);
            ui.add_space(8.0);

            // who's picked (always the same height, so the list doesn't jump)
            let (cr, _) = ui.allocate_exact_size(vec2(full, 32.0), Sense::hover());
            if d.picked.is_empty() {
                let t = if forward { "Pick one or more chats" } else { "Pick one or more people" };
                ui.painter().text(pos2(cr.left() + 4.0, cr.center().y), Align2::LEFT_CENTER, t, font(13.5), pal.dim);
            } else {
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cr));
                child.style_mut().always_scroll_the_only_direction = true;
                let mut drop = None;
                egui::ScrollArea::horizontal()
                    .id_salt("pick-chips")
                    .auto_shrink([false, false])
                    .stick_to_right(true)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(&mut child, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for jid in &d.picked {
                                let name = d.items.iter().find(|(j, _)| j == jid).map_or(jid.as_str(), |(_, n)| n.as_str());
                                let g = bidi::galley(ui.painter(), name, font(13.0), pal.text, 150.0, 1);
                                let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 62.0, 30.0), Sense::click());
                                ui.painter().rect_filled(r, 15.0, field_bg);
                                hover_rect(ui, &resp, r, 15.0, pal.selected);
                                self.draw_avatar(ui, Rect::from_center_size(pos2(r.left() + 16.0, r.center().y), vec2(24.0, 24.0)), jid, name);
                                let gy = r.center().y - g.size().y / 2.0;
                                put(ui.painter(), g, r.left() + 34.0, gy, pal.text);
                                ui.painter().text(pos2(r.right() - 14.0, r.center().y), Align2::CENTER_CENTER, icon::CLOSE, font(9.5), pal.dim);
                                if resp.on_hover_text("Remove").clicked() {
                                    drop = Some(jid.clone());
                                }
                            }
                        });
                    });
                if let Some(j) = drop {
                    d.toggle(&j);
                }
            }
            ui.add_space(10.0);

            let ok = d.ready();
            if forward {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    pill(ui, full - 52.0, icon::EDIT, &mut d.note, "pick-note", "Add a message (optional)");
                    let (r, resp) = ui.allocate_exact_size(vec2(42.0, 38.0), if ok { Sense::click() } else { Sense::hover() });
                    let t = ease(ui.ctx().animate_bool_with_time(Id::new("pick-send-on"), ok, anim_secs(0.16)));
                    let grow = 1.0 + 0.06 * if ok { hov(ui, &resp) } else { 0.0 };
                    ui.painter().circle_filled(r.center(), 20.0 * grow, field_bg.lerp_to_gamma(pal.accent, t));
                    ui.painter().text(r.center() + vec2(1.0, 0.0), Align2::CENTER_CENTER, icon::SEND, font(17.0), pal.dim.lerp_to_gamma(Color32::WHITE, t));
                    let tip = match d.picked.len() {
                        0 => "Pick a chat first".to_string(),
                        1 => "Forward".to_string(),
                        n => format!("Forward to {n} chats"),
                    };
                    submit |= resp.on_hover_text(tip).clicked();
                });
            } else {
                ui.allocate_ui_with_layout(vec2(full, 36.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if d.picked.is_empty() { verb.to_string() } else { format!("{verb} ({})", d.picked.len()) };
                    let b = egui::Button::new(egui::RichText::new(label).font(bold(14.0)).color(Color32::WHITE)).fill(pal.accent).min_size(vec2(96.0, 34.0)).corner_radius(17.0);
                    submit |= ui.add_enabled(ok, b).clicked();
                    cancel |= ui.add(egui::Button::new(egui::RichText::new("Cancel").font(font(14.0))).frame(false).min_size(vec2(80.0, 34.0))).clicked();
                    if group && !d.picked.is_empty() && !ok {
                        ui.label(egui::RichText::new("Name the group").font(font(12.0)).color(pal.dim));
                    }
                });
            }
        });

        if submit && self.conn.as_ref().is_some_and(|c| c.new_id().is_none()) {
            // keep what was picked and typed for when the connection is back
            self.notice("Not connected yet.");
            submit = false;
        }
        if !submit {
            if !(close || cancel) {
                self.dialog = Some(Dialog::Pick(d));
            }
            return;
        }
        match d.kind {
            Pick::NewGroup => match &self.conn {
                Some(c) => {
                    c.create_group(d.subject.trim().to_string(), d.picked);
                    self.notice("Creating the group…");
                }
                None => {
                    let id = format!("120363{}@g.us", now());
                    let c = self.store.chat(&id);
                    c.name = d.subject.trim().to_string();
                    c.last_ts = now();
                    let msg = Msg { id: format!("DEMO{}", now()), ts: now(), kind: Kind::System, text: "You created this group".into(), ..Default::default() };
                    c.upsert(msg);
                    self.store.dirty = true;
                    self.side = Side::Chats;
                    self.open_chat(id);
                }
            },
            Pick::Forward(msgs) => self.forward(msgs, d.picked, d.note.trim().to_string()),
            Pick::AddMembers(g) => self.run(ctx, Action::Act(g, ChatAct::Add(d.picked))),
            Pick::Contacts(c) => {
                let people: Vec<(String, String)> = d.picked.iter().filter_map(|j| d.items.iter().find(|(x, _)| x == j)).map(|(j, n)| (n.clone(), j.clone())).collect();
                self.send_contacts(c, &people);
            }
            Pick::Block => {
                for j in d.picked {
                    self.blocked.get_or_insert_with(Vec::new).push(j.clone());
                    self.run(ctx, Action::Act(j, ChatAct::Block(true)));
                }
            }
        }
    }

    /// Sends contact cards for (name, JID)s.
    fn send_contacts(&mut self, chat: String, people: &[(String, String)]) {
        let msg = crate::kinds::share_contacts(people);
        let id = match &self.conn {
            Some(c) => match c.new_id() {
                Some(id) => id,
                None => return self.notice("Not connected yet."),
            },
            None => format!("DEMO{}C", now()),
        };
        if let Some(Item::New(mut m)) = crate::net::convert(&msg, id.clone(), true, String::new(), String::new(), now()) {
            m.status = if self.demo { Status::Read } else { Status::Pending };
            self.pending_sends.insert(id.clone());
            let c = self.store.chat(&chat);
            c.upsert(m);
            let timer = c.ephemeral;
            self.store.dirty = true;
            self.stick_bottom = true;
            if let Some(conn) = &self.conn {
                conn.send_raw(chat, id, msg, timer);
            }
        }
    }

    /// The message being forwarded, at the top of the dialog: picture, who wrote it, text.
    fn forward_preview(&mut self, ui: &mut Ui, msgs: &[(String, String)]) {
        let pal = self.pal;
        let Some((chat, m)) = msgs.first().and_then(|(c, id)| {
            let ch = self.store.chats.get(c)?;
            Some((c.clone(), ch.messages[ch.find(id)?].clone()))
        }) else {
            return;
        };
        let mut tex = None;
        if let Some(md) = &m.media {
            match m.kind {
                Kind::Sticker => tex = self.sticker_tex(&md.hash, &md.proto),
                Kind::Image | Kind::Video | Kind::Gif => tex = self.preview_tex(ui.ctx(), &chat, &m),
                _ => {}
            }
            if tex.is_none() && !md.thumb.is_empty() {
                tex = self.thumb(&format!("{chat}/{}", m.id), &md.thumb);
            }
        } else if let Some(l) = m.link.as_ref().filter(|l| !l.thumb.is_empty()) {
            tex = self.thumb(&format!("{chat}/{}/link", m.id), &l.thumb);
        }
        let mut who = if m.from_me { "You".to_string() } else { self.store.person_name(if m.sender.is_empty() { &chat } else { &m.sender }) };
        let mut text = self.preview(&m);
        if msgs.len() > 1 {
            // several picked messages: how many, and a line of what they are
            who = format!("{} messages", msgs.len());
            text = msgs
                .iter()
                .filter_map(|(c, id)| {
                    let ch = self.store.chats.get(c)?;
                    Some(self.preview(&ch.messages[ch.find(id)?]).replace('\n', " "))
                })
                .collect::<Vec<_>>()
                .join("  ·  ");
        }
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::hover());
        let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        p.rect_filled(r, 8.0, pal.quote_bg);
        p.rect_filled(Rect::from_min_size(r.min, vec2(4.0, r.height())), egui::CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 }, pal.accent);
        let mut right = r.right() - 12.0;
        if let Some(t) = tex {
            let b = Rect::from_center_size(pos2(r.right() - 33.0, r.center().y), vec2(50.0, 50.0));
            p.add(egui::epaint::RectShape::filled(b, 6.0, Color32::WHITE).with_texture(t.id(), square_uv(&t)));
            right = b.left() - 10.0;
        }
        let x = r.left() + 14.0;
        let w = (right - x).max(20.0);
        put(&p, bidi::galley(&p, &who, bold(13.0), pal.accent, w, 1), x, r.top() + 6.0, pal.accent);
        let g = bidi::galley(&p, &text, font(13.5), pal.dim, w, 2);
        p.galley(pos2(bidi::draw_x(&g, x, right), r.top() + 25.0), g, pal.dim);
    }

    /// What forwarding these messages sends: (encoded message or empty, text, forwarding count) each.
    fn forward_payload(&self, msgs: &[(String, String)]) -> Vec<(Vec<u8>, String, u32)> {
        msgs.iter()
            .filter_map(|(c, id)| {
                let ch = self.store.chats.get(c)?;
                let m = &ch.messages[ch.find(id)?];
                let proto = m.media.as_ref().map(|md| md.proto.clone()).unwrap_or_else(|| m.raw.clone());
                // (view once can't be forwarded: it would go on as its caption alone)
                if m.waiting || m.once {
                    return None;
                }
                if proto.is_empty() && m.text.is_empty() && !(self.demo && m.media.is_some()) {
                    return None;
                }
                Some((proto, m.text.clone(), m.forward_score()))
            })
            .collect()
    }

    /// Sends copies of messages to other chats, followed by a note if there is one.
    fn forward(&mut self, msgs: Vec<(String, String)>, targets: Vec<String>, note: String) {
        self.select = None;
        let payload = self.forward_payload(&msgs);
        if payload.is_empty() {
            self.notice("That message can't be forwarded.");
            return;
        }
        let done = match targets.as_slice() {
            [one] => {
                let name = self.store.chats.get(one).map_or_else(|| self.store.person_name(one), |c| self.store.chat_name(c));
                format!("Forwarded to {}", name.trim_start_matches("~ "))
            }
            many => format!("Forwarded to {} chats", many.len()),
        };
        match &self.conn {
            Some(c) => {
                let targets = targets.into_iter().map(|t| {
                    let timer = self.store.chats.get(&t).map_or(0, |c| c.ephemeral);
                    (t, timer)
                });
                c.forward(targets.collect(), payload, note);
            }
            None => {
                let mut copies: Vec<Msg> = msgs
                    .iter()
                    .filter_map(|(c, id)| {
                        let ch = self.store.chats.get(c)?;
                        let m = &ch.messages[ch.find(id)?];
                        let score = m.forward_score();
                        Some(Msg { kind: m.kind, text: m.text.clone(), media: m.media.clone(), link: m.link.clone(), cards: m.cards.clone(), text_in_card: m.text_in_card, raw: m.raw.clone(), forwarded: score > 0, fwd_score: score, ..Default::default() })
                    })
                    .collect();
                if !note.is_empty() {
                    copies.push(Msg { text: note, ..Default::default() });
                }
                for t in targets {
                    for (i, m) in copies.iter().enumerate() {
                        let m = Msg { id: format!("DEMO{}F{i}", now()), from_me: true, ts: now(), status: Status::Read, ..m.clone() };
                        self.store.chat(&t).upsert(m);
                    }
                }
                self.store.dirty = true;
            }
        }
        self.notice(done);
    }

    fn send_poll(&mut self, chat: String, question: String, options: Vec<String>, multi: bool) {
        self.stick_bottom = true;
        match &self.conn {
            Some(c) => c.create_poll(chat, question, options, multi),
            None => {
                let mut text = question.clone();
                for o in &options {
                    text.push_str("\n○ ");
                    text.push_str(o);
                }
                let m = Msg {
                    id: format!("DEMO{}", now()),
                    from_me: true,
                    ts: now(),
                    kind: Kind::Poll,
                    text,
                    status: Status::Read,
                    poll: Some(crate::store::Poll { question, options, multi, ..Default::default() }),
                    ..Default::default()
                };
                self.store.chat(&chat).upsert(m);
                self.store.dirty = true;
            }
        }
    }

    fn viewer_ui(&mut self, ctx: &egui::Context) {
        // under a status update: the status view has its own bar, keys and closing
        let story = self.story.is_some();
        // a click that only closes a right-click menu doesn't close the viewer too
        let menu_was_open = self.menu_open;
        let Some(v) = self.viewer.as_mut() else { return };
        let mut close = false;
        // a right-click on the picture: copy it or save it
        let pic_menu = |resp: &egui::Response, v: &Viewer| {
            let (c, i) = (v.chat.clone(), v.id.clone());
            resp.context_menu(|ui| {
                ui.set_min_width(180.0);
                if mi(ui, icon::COPY, "Copy image").clicked() {
                    DEFERRED.with(|d| d.borrow_mut().push(Action::CopyImage(c.clone(), i.clone())));
                }
                if mi(ui, icon::DOWNLOAD, "Save to Downloads").clicked() {
                    DEFERRED.with(|d| d.borrow_mut().push(Action::Save(c.clone(), i.clone())));
                }
            });
        };
        let pass = ctx.cumulative_pass_nr();
        // keys go to the viewer, not a text box behind it (a status's reply box is in front)
        if !story {
            ctx.memory_mut(|m| {
                if let Some(f) = m.focused() {
                    m.surrender_focus(f);
                }
            });
        }
        if let Some(vid) = v.video.as_mut() {
            vid.update(ctx, &format!("vid-{}", v.id));
        }
        if let Some(crate::docview::Doc::Pdf(p)) = v.doc.as_mut() {
            p.forget_hidden(pass);
        }
        egui::Area::new(Id::new("viewer")).fixed_pos(pos2(0.0, 0.0)).order(egui::Order::Foreground).show(ctx, |ui| {
            let screen = ctx.content_rect();
            let bg = ui.interact(screen, Id::new("viewer-bg"), Sense::click());
            ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(235));
            let white = Color32::WHITE;
            let content = Rect::from_min_max(pos2(screen.left() + 60.0, screen.top() + 70.0), pos2(screen.right() - 60.0, screen.bottom() - 70.0));
            // clicks inside this don't close the viewer
            let mut inside: Option<Rect> = None;
            let fit = |s: egui::Vec2, max_k: f32| {
                let k = (content.width() / s.x.max(1.0)).min(content.height() / s.y.max(1.0)).min(max_k);
                Rect::from_center_size(content.center(), s * k)
            };
            if let Some(e) = &v.error {
                ui.painter().text(screen.center(), Align2::CENTER_CENTER, e, font(15.0), white);
            } else if let Some(vid) = v.video.as_mut() {
                let gif = v.kind == Kind::Gif;
                let mut r = fit(vec2(vid.w as f32, vid.h as f32), 3.0);
                if gif {
                    r = zoom_pan(ui, &mut v.zoom, &mut v.pan, v.wheel, r, screen).0;
                }
                inside = Some(r);
                match &vid.tex {
                    Some(t) => {
                        ui.painter().image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), white);
                    }
                    None => {
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, "Loading…", font(15.0), white);
                    }
                }
                if !gif && !story {
                    let click = ui.interact(r, Id::new("video-click"), Sense::click());
                    if click.clicked() {
                        vid.toggle();
                    }
                    if vid.paused() && vid.tex.is_some() {
                        ui.painter().circle_filled(r.center(), 32.0, Color32::from_black_alpha(150));
                        ui.painter().text(r.center() + vec2(2.0, 0.0), Align2::CENTER_CENTER, icon::PLAY, font(26.0), white);
                    }
                    // controls: play / pause, time, a bar to seek on
                    let y = screen.bottom() - 36.0;
                    let pr = Rect::from_center_size(pos2(screen.left() + 80.0, y), vec2(36.0, 36.0));
                    let pb = ui.interact(pr, Id::new("video-play"), Sense::click());
                    ui.painter().text(pr.center(), Align2::CENTER_CENTER, if vid.paused() { icon::PLAY } else { icon::PAUSE }, font(18.0), white);
                    if pb.clicked() {
                        vid.toggle();
                    }
                    let (pos, dur) = (vid.position(), vid.duration);
                    let time = format!("{} / {}", clock(pos), clock(dur));
                    let tg = ui.painter().layout_no_wrap(time, font(13.0), white);
                    let tw = tg.size().x;
                    ui.painter().galley(pos2(screen.right() - 70.0 - tw, y - tg.size().y / 2.0), tg, white);
                    let bar = Rect::from_min_max(pos2(pr.right() + 16.0, y - 2.0), pos2(screen.right() - 90.0 - tw, y + 2.0));
                    let br = ui.interact(bar.expand2(vec2(0.0, 10.0)), Id::new("video-seek"), Sense::click_and_drag());
                    let frac = if dur > 0.0 { (pos / dur).clamp(0.0, 1.0) } else { 0.0 };
                    ui.painter().rect_filled(bar, 2.0, Color32::from_white_alpha(70));
                    ui.painter().rect_filled(Rect::from_min_max(bar.min, pos2(bar.left() + bar.width() * frac, bar.bottom())), 2.0, self.pal.accent);
                    ui.painter().circle_filled(pos2(bar.left() + bar.width() * frac, y), if br.hovered() || br.dragged() { 7.0 } else { 5.0 }, white);
                    if br.clicked() || br.dragged() {
                        if let Some(pp) = br.interact_pointer_pos() {
                            let to = ((pp.x - bar.left()) / bar.width().max(1.0)).clamp(0.0, 1.0) * dur;
                            if (to - pos).abs() > 0.2 {
                                vid.seek(to);
                            }
                        }
                    }
                    br.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Space)) {
                        vid.toggle();
                    }
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowRight)) {
                        vid.seek(pos + 5.0);
                    }
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft)) {
                        vid.seek(pos - 5.0);
                    }
                }
            } else if let Some(doc) = v.doc.as_mut() {
                let area = Rect::from_min_max(pos2(screen.left() + 40.0, screen.top() + 64.0), pos2(screen.right() - 40.0, screen.bottom() - 8.0));
                inside = Some(area);
                let ppp = ctx.pixels_per_point();
                ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match doc {
                        crate::docview::Doc::Pdf(p) => {
                            let w = (ui.available_width() - 24.0).min(900.0);
                            let clip = ui.clip_rect().expand(600.0);
                            for i in 0..p.sizes.len() {
                                let (pw, ph) = p.sizes[i];
                                let h = w * ph / pw.max(1.0);
                                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
                                let page = Rect::from_center_size(r.center(), vec2(w, h));
                                if page.intersects(clip) {
                                    match p.page(ctx, i, (w * ppp) as u32) {
                                        Some(t) => {
                                            ui.painter().image(t.id(), page, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), white);
                                        }
                                        None => {
                                            ui.painter().rect_filled(page, 0.0, white);
                                        }
                                    }
                                }
                                ui.add_space(12.0);
                            }
                        }
                        crate::docview::Doc::Text(s) => {
                            egui::Frame::NONE.fill(self.pal.panel).corner_radius(6.0).inner_margin(16.0).show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.add(egui::Label::new(egui::RichText::new(s.as_str()).font(egui::FontId::monospace(13.0)).color(self.pal.text)).selectable(true).wrap());
                            });
                        }
                    });
                });
            } else if let Some((frames, start)) = &v.anim {
                let total: u32 = frames.iter().map(|f| f.1).sum::<u32>().max(1);
                let mut at = (start.elapsed().as_millis() as u64 % total as u64) as u32;
                let mut cur = &frames[0];
                for f in frames {
                    if at < f.1 {
                        cur = f;
                        ctx.request_repaint_after(Duration::from_millis((f.1 - at) as u64));
                        break;
                    }
                    at -= f.1;
                }
                let (r, resp) = zoom_pan(ui, &mut v.zoom, &mut v.pan, v.wheel, fit(cur.0.size_vec2(), 2.0), screen);
                inside = Some(r);
                ui.painter().image(cur.0.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), white);
                if !story {
                    pic_menu(&resp, v);
                }
            } else if let Some(t) = &v.tex {
                let r = fit(t.size_vec2(), 1.0 / ctx.pixels_per_point().max(0.5) * 2.0);
                let (r, resp) = zoom_pan(ui, &mut v.zoom, &mut v.pan, v.wheel, r, screen);
                inside = Some(r);
                ui.painter().image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), white);
                if !story {
                    pic_menu(&resp, v);
                }
            } else {
                ui.painter().text(screen.center(), Align2::CENTER_CENTER, "Loading…", font(15.0), white);
            }

            // while zoomed: how far, and how to go back
            if v.zoom > 1.001 {
                let t = format!("{:.0}%   ·   double-click to fit", v.zoom * 100.0);
                let g = ui.painter().layout_no_wrap(t, font(13.0), white);
                let pill = Rect::from_center_size(pos2(screen.center().x, screen.bottom() - 32.0), g.size() + vec2(24.0, 12.0));
                ui.painter().rect_filled(pill, pill.height() / 2.0, Color32::from_black_alpha(170));
                ui.painter().galley(pill.center() - g.size() / 2.0, g, white);
            }
            // top bar: the file's name, then open in its app (documents), save, close
            let top = Rect::from_min_max(screen.min, pos2(screen.right(), screen.top() + 64.0));
            if !v.name.is_empty() && v.kind == Kind::Document {
                let name = media::display_file_name(&v.name);
                let g = bidi::galley(ui.painter(), &name, font(15.0), white, (screen.width() - 260.0).max(50.0), 1);
                put(ui.painter(), g, screen.left() + 24.0, screen.top() + 24.0, white);
            }
            let mut x = if story { f32::NAN } else { screen.right() - 34.0 };
            let mut button = |ui: &mut Ui, ic: &str, tip: &str, id: &str| {
                if x.is_nan() {
                    return false;
                }
                let r = Rect::from_center_size(pos2(x, screen.top() + 34.0), vec2(40.0, 40.0));
                x -= 50.0;
                let b = ui.interact(r, Id::new(id), Sense::click());
                hover_circle(ui, &b, r.center(), 19.0, Color32::from_white_alpha(30));
                ui.painter().text(r.center(), Align2::CENTER_CENTER, ic, font(18.0), white);
                b.on_hover_text(tip).clicked()
            };
            if button(ui, icon::CLOSE, "Close (Esc)", "viewer-x") {
                close = true;
            }
            if v.error.is_none() && button(ui, icon::DOWNLOAD, "Save to Downloads", "viewer-dl") {
                let (c, i) = (v.chat.clone(), v.id.clone());
                DEFERRED.with(|d| d.borrow_mut().push(Action::Save(c, i)));
            }
            if v.error.is_none() && matches!(v.kind, Kind::Image | Kind::Sticker) && button(ui, icon::COPY, "Copy image (Ctrl+C)", "viewer-copy") {
                let (c, i) = (v.chat.clone(), v.id.clone());
                DEFERRED.with(|d| d.borrow_mut().push(Action::CopyImage(c, i)));
            }
            if v.doc.is_some() || v.video.is_some() {
                if let Some(p) = v.path.clone() {
                    if button(ui, icon::OPEN, "Open in its app", "viewer-open") {
                        DEFERRED.with(|d| d.borrow_mut().push(Action::OpenFile(p)));
                    }
                }
            }
            let off = bg.interact_pointer_pos().is_some_and(|p| !top.contains(p) && inside.is_none_or(|r| !r.contains(p)));
            if !story && !menu_was_open && ((bg.clicked() && off) || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))) {
                close = true;
            }
        });
        if close {
            self.viewer = None;
        }
    }

    fn notices_ui(&mut self, ctx: &egui::Context) {
        self.notices.retain(|(_, t)| t.elapsed() < Duration::from_secs(5));
        if self.notices.is_empty() {
            return;
        }
        let pal = self.pal;
        let screen = ctx.content_rect();
        let mut y = screen.bottom() - 90.0;
        let mut moving = false;
        for (t, born) in self.notices.iter().rev().take(3) {
            // slides up and fades in, glides up when a newer one comes, fades out at the end
            let age = born.elapsed().as_secs_f32();
            let k = ease(age / anim_secs(0.25)) * ease((5.0 - age) / anim_secs(0.35));
            let key = Id::new(("notice", t, format!("{born:?}")));
            let ny = ctx.animate_value_with_time(key.with("y"), y, anim_secs(0.2));
            moving |= k < 1.0 || (ny - y).abs() > 0.5;
            egui::Area::new(key).fixed_pos(pos2(screen.center().x, ny + 20.0 * (1.0 - k))).pivot(Align2::CENTER_TOP).order(egui::Order::Tooltip).show(ctx, |ui| {
                crate::motion::tag(ui, crate::motion::Motion::Still, 0);
                ui.multiply_opacity(k);
                egui::Frame::NONE.fill(if pal.dark { theme::hex(0xe9edef) } else { theme::hex(0x111b21) }).corner_radius(8.0).inner_margin(vec2(16.0, 10.0)).show(ui, |ui| {
                    ui.set_max_width(440.0);
                    ui.label(bidi::label(ui, t, font(14.0), if pal.dark { theme::hex(0x111b21) } else { Color32::WHITE }, 440.0, 12));
                });
            });
            y -= 50.0;
        }
        if moving {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

thread_local! {
    static CTX: std::cell::RefCell<Option<egui::Context>> = const { std::cell::RefCell::new(None) };
    static DEFERRED: std::cell::RefCell<Vec<Action>> = const { std::cell::RefCell::new(vec![]) };
}

/// "1:05" from seconds.
fn clock(secs: f32) -> String {
    let s = secs.max(0.0) as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

/// The newest real message of a chat, as (id, sender, from_me, ts), for read marks.
fn last_ref(c: &crate::store::Chat) -> Option<(String, String, bool, i64)> {
    c.messages.iter().rev().find(|m| m.kind != Kind::System && !m.id.is_empty()).map(|m| (m.id.clone(), m.sender.clone(), m.from_me, m.ts))
}

/// Shown when a received file could run code, so it was shown in its folder, not opened.
const PROGRAM_NOTICE: &str = "This file could run a program, so it's shown in its folder instead of opened. Only open it if you trust the sender.";

fn avatar_path(jid: &str) -> PathBuf {
    let d = crate::store::data_dir().join("avatars");
    let _ = std::fs::create_dir_all(&d);
    let name: String = jid.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    d.join(format!("{name}.full.jpg"))
}

/// Where versions up to 0.2.2 kept the small preview of the picture at `path`.
fn old_avatar_path(path: &std::path::Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().replace(".full.jpg", ".jpg"))
}

/// Pixels for a picture in the chat list: twice its size there, so it scales down cleanly.
fn small_avatar(ctx: &egui::Context) -> u32 {
    (98.0 * ctx.pixels_per_point()).round().clamp(96.0, 320.0) as u32
}

/// Draws a galley with its left edge at `x`, whatever its alignment (right-to-left galleys
/// from [`bidi::galley`] are anchored at their right edge).
/// What's behind `inline code`, in a message and in the box it's typed in.
fn code_bg(pal: Pal) -> Color32 {
    if pal.dark { Color32::from_white_alpha(22) } else { Color32::from_black_alpha(16) }
}

fn put(p: &egui::Painter, g: Arc<egui::Galley>, x: f32, y: f32, col: Color32) {
    let ax = if g.job.halign == egui::Align::RIGHT { x + g.size().x } else { x };
    p.galley(pos2(ax, y), g, col);
}

fn tick(s: Status, pal: Pal) -> (&'static str, Color32) {
    match s {
        Status::Error => ("⚠", pal.danger),
        Status::Pending => (icon::CLOCK, pal.dim),
        Status::Sent => ("✓", pal.dim),
        Status::Delivered => ("✓✓", pal.dim),
        Status::Read | Status::Played => ("✓✓", pal.tick_read),
    }
}

fn dur(s: u32) -> String {
    if s == 0 { String::new() } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn group_reactions(r: &[(String, String)]) -> Vec<(String, usize)> {
    let mut v: Vec<(String, usize)> = vec![];
    for (_, e) in r {
        match v.iter_mut().find(|(x, _)| x == e) {
            Some((_, n)) => *n += 1,
            None => v.push((e.clone(), 1)),
        }
    }
    v.sort_by(|a, b| b.1.cmp(&a.1));
    v.truncate(3);
    v
}

/// Wraps `chars[a..b]` in `mark`s, or unwraps it when it already is, and gives the new
/// selection. Spaces at the ends stay outside (WhatsApp only formats `*words*` that touch
/// their marks), and each line is wrapped on its own, since a mark doesn't carry over a line
/// (but a "```" block takes all of them).
fn wrap_marks(chars: &mut Vec<char>, a: usize, b: usize, mark: &str) -> (usize, usize) {
    let m: Vec<char> = mark.chars().collect();
    let n = m.len();
    if a == b {
        chars.splice(a..a, m.iter().chain(&m).copied());
        return (a + n, a + n);
    }
    if a >= n && b + n <= chars.len() && chars[a - n..a] == m[..] && chars[b..b + n] == m[..] {
        chars.drain(b..b + n);
        chars.drain(a - n..a);
        return (a - n, b - n);
    }
    // (a ``` block may have several lines; the other marks are each on one)
    let block = n == 3;
    if b - a >= 2 * n && chars[a..a + n] == m[..] && chars[b - n..b] == m[..] && (block || !chars[a..b].contains(&'\n')) {
        chars.drain(b - n..b);
        chars.drain(a..a + n);
        return (a, b - 2 * n);
    }
    let mut out = Vec::with_capacity(b - a + 8);
    let mut inner = None;
    let lines: Vec<&[char]> = if block { vec![&chars[a..b]] } else { chars[a..b].split(|c| *c == '\n').collect() };
    for (k, line) in lines.iter().enumerate() {
        if k > 0 {
            out.push('\n');
        }
        match (line.iter().position(|c| !c.is_whitespace()), line.iter().rposition(|c| !c.is_whitespace())) {
            (Some(s), Some(e)) => {
                out.extend_from_slice(&line[..s]);
                out.extend_from_slice(&m);
                let start = out.len();
                out.extend_from_slice(&line[s..=e]);
                inner = Some((start, out.len()));
                out.extend_from_slice(&m);
                out.extend_from_slice(&line[e + 1..]);
            }
            _ => out.extend_from_slice(line),
        }
    }
    let (len, one_line) = (out.len(), lines.len() == 1);
    chars.splice(a..b, out);
    match inner {
        // one line: the words stay picked, so the same keys take the marks off again
        Some((s, e)) if one_line => (a + s, a + e),
        _ => (a, a + len),
    }
}

/// Whether the characters `a..b` have a mark around them (as [`wrap_marks`] would take off).
fn marked_with(chars: &[char], a: usize, b: usize, mark: &str) -> bool {
    let m: Vec<char> = mark.chars().collect();
    let n = m.len();
    (a >= n && b + n <= chars.len() && chars[a - n..a] == m[..] && chars[b..b + n] == m[..]) || (b >= a + 2 * n && chars[a..a + n] == m[..] && chars[b - n..b] == m[..])
}

/// What a button of the bar above the words picked in the message box does.
#[derive(Clone, Copy, PartialEq)]
enum Fmt {
    Mark(&'static str),
    Lead(crate::format::Lead),
}

/// The buttons of that bar, and what they say when pointed at.
const FORMATS: [(Fmt, &str); 8] = [
    (Fmt::Mark("*"), "Bold  (Ctrl+B)"),
    (Fmt::Mark("_"), "Italic  (Ctrl+I)"),
    (Fmt::Mark("~"), "Strikethrough  (Ctrl+Shift+X)"),
    (Fmt::Mark("```"), "Monospace"),
    (Fmt::Mark("`"), "Inline code"),
    (Fmt::Lead(crate::format::Lead::Quote), "Quote"),
    (Fmt::Lead(crate::format::Lead::Bullet), "Bulleted list"),
    (Fmt::Lead(crate::format::Lead::Number), "Numbered list"),
];

/// Draws a button of that bar: its sign, centered on `c`.
fn format_sign(p: &egui::Painter, f: Fmt, c: egui::Pos2, col: Color32) {
    use crate::format::Lead;
    use egui::TextFormat;
    let text = |t: &str, fmt: TextFormat| {
        let g = p.layout_job(egui::text::LayoutJob::single_section(t.into(), fmt));
        p.galley(c - g.size() / 2.0, g, col);
    };
    let line = |y: f32, x0: f32, x1: f32| p.line_segment([pos2(c.x + x0, c.y + y), pos2(c.x + x1, c.y + y)], Stroke::new(1.6, col));
    match f {
        Fmt::Mark("*") => text("B", TextFormat::simple(bold(16.0), col)),
        Fmt::Mark("_") => {
            // (a slanted I of Segoe UI is a bare stroke: this one has its serifs)
            let s = Stroke::new(1.7, col);
            p.line_segment([pos2(c.x + 1.8, c.y - 6.0), pos2(c.x - 1.8, c.y + 6.0)], s);
            p.line_segment([pos2(c.x - 1.2, c.y - 6.0), pos2(c.x + 5.0, c.y - 6.0)], s);
            p.line_segment([pos2(c.x - 5.0, c.y + 6.0), pos2(c.x + 1.2, c.y + 6.0)], s);
        }
        Fmt::Mark("~") => text("S", TextFormat { strikethrough: Stroke::new(1.4, col), ..TextFormat::simple(font(16.0), col) }),
        Fmt::Mark("```") => text("M", TextFormat::simple(egui::FontId::monospace(15.0), col)),
        Fmt::Mark(_) => text("</>", TextFormat::simple(egui::FontId::monospace(12.5), col)),
        Fmt::Lead(Lead::Quote) => {
            p.rect_filled(Rect::from_min_max(pos2(c.x - 8.0, c.y - 7.0), pos2(c.x - 5.5, c.y + 7.0)), 1.0, col);
            for y in [-4.5, 0.0, 4.5] {
                line(y, -1.5, 8.0);
            }
        }
        Fmt::Lead(Lead::Bullet) => {
            for y in [-5.0, 0.0, 5.0] {
                p.circle_filled(pos2(c.x - 6.5, c.y + y), 1.7, col);
                line(y, -2.5, 8.5);
            }
        }
        Fmt::Lead(Lead::Number) => {
            for (y, n) in [(-4.5, "1"), (4.5, "2")] {
                let g = p.layout_no_wrap(n.into(), bold(9.0), col);
                p.galley(pos2(c.x - 6.5 - g.size().x / 2.0, c.y + y - g.size().y / 2.0), g, col);
                line(y, -2.0, 8.5);
            }
        }
    }
}

/// A clickable row in the info panel: icon and text.
fn info_row(ui: &mut Ui, pal: Pal, ic: &str, text: &str, col: Color32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
    hover_rect(ui, &resp, r, 0.0, pal.hover);
    let ic_col = if col == pal.text { pal.dim } else { col };
    ui.painter().text(pos2(r.left() + 36.0, r.center().y), Align2::CENTER_CENTER, ic, font(17.0), ic_col);
    let g = bidi::galley(ui.painter(), text, font(15.0), col, (r.width() - 84.0).max(20.0), 1);
    let top = r.center().y - g.size().y / 2.0;
    put(ui.painter(), g, r.left() + 68.0, top, col);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

impl App {
    /// People to @mention while typing "@…" in a group: (name, JID), best matches first.
    fn mention_candidates(&mut self, chat: &str) -> Vec<(String, String)> {
        if !chat.ends_with("@g.us") || self.editing.is_some() {
            return vec![];
        }
        let Some(draft) = self.drafts.get(chat) else { return vec![] };
        if draft.ends_with(char::is_whitespace) {
            return vec![];
        }
        let tail = draft.rsplit(char::is_whitespace).next().unwrap_or("");
        let Some(q) = tail.strip_prefix('@').filter(|q| !q.contains('@')) else { return vec![] };
        let q = q.to_lowercase();
        let members: Vec<String> = match self.infos.get(chat) {
            Some(i) if !i.members.is_empty() => i.members.iter().map(|(j, _)| j.clone()).collect(),
            _ => {
                if self.mention_asked.insert(chat.to_string()) {
                    self.load_info(chat);
                }
                let mut seen: Vec<String> = vec![];
                for m in self.store.chats.get(chat).map(|c| c.messages.as_slice()).unwrap_or_default() {
                    if !m.sender.is_empty() && !seen.contains(&m.sender) {
                        seen.push(m.sender.clone());
                    }
                }
                seen
            }
        };
        let mut out: Vec<(String, String)> = members
            .into_iter()
            .filter(|j| !self.store.is_me(&self.store.canon(j)))
            .map(|j| (self.store.person_name(&j).trim_start_matches("~ ").to_string(), j))
            .filter(|(n, j)| q.is_empty() || n.to_lowercase().contains(&q) || j.split('@').next().unwrap_or("").contains(&q))
            .collect();
        out.sort_by_key(|(n, _)| (!n.to_lowercase().starts_with(&q), n.to_lowercase()));
        out.dedup_by(|a, b| a.1 == b.1);
        out.truncate(6);
        out
    }

    /// Puts an emoji where the cursor is in the message box (replacing selected text), and
    /// first in the recent ones.
    fn insert_emoji(&mut self, ctx: &egui::Context, chat: &str, e: String) {
        let draft = self.drafts.entry(chat.to_string()).or_default();
        let id = Id::new(("bidi_edit", "composer"));
        let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        let len = draft.chars().count();
        let (a, b) = st.cursor.char_range().map_or((len, len), |r| (r.primary.index.0.min(len), r.secondary.index.0.min(len)));
        let (a, b) = (a.min(b), a.max(b));
        let byte = |i: usize| draft.char_indices().nth(i).map_or(draft.len(), |(p, _)| p);
        let span = byte(a)..byte(b);
        draft.replace_range(span, &e);
        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(a + e.chars().count()))));
        st.store(ctx, id);
        self.focus_composer = true;
        self.remember_emoji(e);
    }

    /// Puts the words picked in the message box between two `mark`s (`*bold*`, `_italic_`,
    /// `~strikethrough~`, "```monospace```", `` `code` ``), or takes them off again; with nothing
    /// picked, puts a pair at the cursor to type between.
    fn wrap_draft(&mut self, ctx: &egui::Context, chat: &str, mark: &str) {
        let draft = self.drafts.entry(chat.to_string()).or_default();
        let id = Id::new(("bidi_edit", "composer"));
        let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        let mut chars: Vec<char> = draft.chars().collect();
        let len = chars.len();
        let (a, b) = st.cursor.char_range().map_or((len, len), |r| (r.primary.index.0.min(len), r.secondary.index.0.min(len)));
        let (a, b) = wrap_marks(&mut chars, a.min(b), a.max(b), mark);
        *draft = chars.into_iter().collect();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
        st.store(ctx, id);
    }

    /// Makes the lines of the message box that the cursor or the words picked are on a quote or
    /// list items, or plain lines again (see `format::toggle_lead`).
    fn lead_draft(&mut self, ctx: &egui::Context, chat: &str, lead: crate::format::Lead) {
        let draft = self.drafts.entry(chat.to_string()).or_default();
        let id = Id::new(("bidi_edit", "composer"));
        let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        let len = draft.chars().count();
        let (a, b) = st.cursor.char_range().map_or((len, len), |r| (r.primary.index.0.min(len), r.secondary.index.0.min(len)));
        let (t, a, b) = crate::format::toggle_lead(draft, a, b, lead);
        *draft = t;
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
        st.store(ctx, id);
    }

    /// Whether the words picked in the message box already look the way a button of the format
    /// bar makes them.
    fn format_on(&self, ctx: &egui::Context, chat: &str, f: Fmt) -> bool {
        let Some(draft) = self.drafts.get(chat) else { return false };
        let Some(r) = egui::TextEdit::load_state(ctx, Id::new(("bidi_edit", "composer"))).and_then(|s| s.cursor.char_range()) else { return false };
        let [a, b] = r.sorted_cursors().map(|c| c.index.0);
        match f {
            Fmt::Mark(m) => {
                let chars: Vec<char> = draft.chars().collect();
                b <= chars.len() && marked_with(&chars, a, b, m)
            }
            Fmt::Lead(l) => crate::format::toggle_lead(draft, a, b, l).0.chars().count() < draft.chars().count(),
        }
    }

    /// The bar of formatting buttons above the words picked in the message box (`at`), kept
    /// inside `room`. Returns the button clicked. (Where the bar is stays in the temporary data
    /// under `Id::new("format-bar")`, so the box can keep the keyboard when it's clicked.)
    fn format_bar(&mut self, ctx: &egui::Context, chat: &str, at: Rect, room: Rect) -> Option<Fmt> {
        const B: f32 = 30.0;
        let pal = self.pal;
        let size = vec2(FORMATS.len() as f32 * (B + 2.0) - 2.0 + 9.0 + 8.0, B + 8.0);
        let x = (at.center().x - size.x / 2.0).clamp(room.left(), (room.right() - size.x).max(room.left()));
        let y = (at.top().max(room.top()) - size.y - 6.0).max(4.0);
        let on: Vec<bool> = FORMATS.iter().map(|(f, _)| self.format_on(ctx, chat, *f)).collect();
        let mut hit = None;
        egui::Area::new(Id::new("format-bar")).fixed_pos(pos2(x, y)).order(egui::Order::Foreground).show(ctx, |ui| {
            let (r, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.ctx().data_mut(|d| d.insert_temp(Id::new("format-bar"), r));
            let p = ui.painter();
            p.rect_filled(r.translate(vec2(0.0, 2.0)), 10.0, Color32::from_black_alpha(if pal.dark { 90 } else { 35 }));
            p.rect_filled(r, 10.0, if pal.dark { theme::hex(0x233138) } else { Color32::WHITE });
            let mut bx = r.left() + 4.0;
            for (i, (f, tip)) in FORMATS.iter().enumerate() {
                if matches!(f, Fmt::Lead(_)) && matches!(FORMATS[i - 1].0, Fmt::Mark(_)) {
                    // between the marks and the line starts
                    ui.painter().line_segment([pos2(bx + 3.5, r.top() + 10.0), pos2(bx + 3.5, r.bottom() - 10.0)], Stroke::new(1.0, pal.line));
                    bx += 9.0;
                }
                let br = Rect::from_min_size(pos2(bx, r.top() + 4.0), vec2(B, B));
                let resp = ui.interact(br, Id::new(("format-btn", i)), Sense::click()).on_hover_text(*tip);
                if on[i] {
                    ui.painter().rect_filled(br, 7.0, pal.accent.gamma_multiply(0.25));
                } else if resp.hovered() {
                    ui.painter().rect_filled(br, 7.0, pal.hover);
                }
                format_sign(ui.painter(), *f, br.center(), if on[i] { pal.accent } else { pal.text });
                if resp.clicked() {
                    hit = Some(*f);
                }
                bx += B + 2.0;
            }
        });
        hit
    }

    /// Puts an emoji first in the recent ones (the panels show them on top).
    fn remember_emoji(&mut self, e: String) {
        let r = &mut self.settings.recent_emoji;
        r.retain(|x| *x != e);
        r.insert(0, e);
        r.truncate(24);
        if !self.demo {
            self.settings.save();
        }
    }

    /// The emoji panel: a search box, a tab for the recent ones and each category, and the
    /// emoji (only the rows on screen are drawn). `grid_h` is the height of the emoji part.
    /// Returns the emoji clicked, or the best match when Enter is pressed in the search box.
    fn emoji_panel(&mut self, ui: &mut Ui, w: f32, grid_h: f32, key: &str) -> Option<String> {
        const HEAD: f32 = 28.0;
        const CELL: f32 = 38.0;
        let pal = self.pal;
        let sections = emoji_sections(ui.ctx());
        let mut picked = None;
        // search
        let qr = ui.add(
            egui::TextEdit::singleline(&mut self.emoji_q)
                .id(Id::new(("emoji-q", key)))
                .hint_text(format!("{}   Search emoji", icon::SEARCH))
                .font(font(14.0))
                .desired_width(w)
                .margin(egui::Margin::symmetric(10, 6)),
        );
        let query = self.emoji_q.trim().to_string();
        let enter = qr.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        // the lines of the grid: a heading, or a row of (emoji, name)
        let recent = self.recent_emoji.clone();
        let per = ((w / CELL).floor() as usize).max(1);
        let mut lines: Vec<(Option<&str>, Vec<(&str, &str)>)> = vec![];
        let mut tabs: Vec<(&str, f32)> = vec![]; // (tab, where its heading is)
        let mut y = 0.0;
        if !query.is_empty() {
            let hits = crate::emoji::search(sections, &query, 240);
            if enter {
                picked = hits.first().map(|e| e.as_str().to_string());
            }
            if hits.is_empty() {
                lines.push((Some("No emoji found"), vec![]));
                y += HEAD;
            }
            for row in hits.chunks(per) {
                lines.push((None, row.iter().map(|e| (e.as_str(), e.name())).collect()));
                y += CELL;
            }
        } else {
            if !recent.is_empty() {
                tabs.push((icon::CLOCK, y));
                lines.push((Some("Recent"), vec![]));
                y += HEAD;
                for row in recent.chunks(per) {
                    lines.push((None, row.iter().map(|e| (e.as_str(), emojis::get(e).map_or("", |x| x.name()))).collect()));
                    y += CELL;
                }
            }
            for s in sections {
                tabs.push((s.tab, y));
                lines.push((Some(s.label), vec![]));
                y += HEAD;
                for row in s.list.chunks(per) {
                    lines.push((None, row.iter().map(|e| (e.as_str(), e.name())).collect()));
                    y += CELL;
                }
            }
        }
        let total = y;
        // category tabs; the one being looked at is underlined
        let scroll_key = Id::new(("emoji-scroll", key));
        let at = ui.ctx().data(|d| d.get_temp::<f32>(scroll_key)).unwrap_or(0.0);
        let mut jump = None;
        let (tr, _) = ui.allocate_exact_size(vec2(w, 34.0), Sense::hover());
        if !tabs.is_empty() {
            let tw = (w / tabs.len() as f32).min(40.0);
            let current = tabs.iter().rposition(|(_, ty)| *ty <= at + 1.0).unwrap_or(0);
            for (i, (t, ty)) in tabs.iter().enumerate() {
                let c = Rect::from_min_size(pos2(tr.left() + i as f32 * tw, tr.top()), vec2(tw, 32.0));
                let resp = ui.interact(c, Id::new(("emoji-tab", key, i)), Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(c.shrink(2.0), 6.0, pal.hover);
                }
                let col = if i == current { pal.accent } else { pal.dim };
                ui.painter().text(c.center(), Align2::CENTER_CENTER, *t, font(if *t == icon::CLOCK { 15.0 } else { 18.0 }), col);
                if i == current {
                    ui.painter().rect_filled(Rect::from_min_size(pos2(c.left() + 6.0, c.bottom() - 1.0), vec2(c.width() - 12.0, 3.0)), 1.5, pal.accent);
                }
                if resp.clicked() {
                    jump = Some(*ty);
                }
            }
        } else {
            ui.painter().text(pos2(tr.left() + 6.0, tr.center().y), Align2::LEFT_CENTER, if query.is_empty() { "" } else { "Results" }, font(12.5), pal.dim);
        }
        let mut sa = egui::ScrollArea::vertical().id_salt(("emoji-grid", key, query.is_empty())).max_height(grid_h).auto_shrink([false, false]);
        if let Some(y) = jump {
            sa = sa.vertical_scroll_offset(y);
        }
        let out = sa.show_viewport(ui, |ui, vp| {
            ui.set_height(total);
            ui.set_width(w);
            let origin = ui.max_rect().min;
            let mut y = 0.0;
            for (li, (head, row)) in lines.iter().enumerate() {
                let lh = if head.is_some() { HEAD } else { CELL };
                if y + lh >= vp.min.y && y <= vp.max.y {
                    let r = Rect::from_min_size(origin + vec2(0.0, y), vec2(w, lh));
                    if let Some(t) = head {
                        ui.painter().text(pos2(r.left() + 6.0, r.center().y + 3.0), Align2::LEFT_CENTER, *t, font(12.5), pal.dim);
                    }
                    for (i, (e, name)) in row.iter().enumerate() {
                        let c = Rect::from_min_size(pos2(r.left() + i as f32 * CELL, r.top()), vec2(CELL, CELL));
                        let resp = ui.interact(c, Id::new(("emoji-cell", key, li, i)), Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(c.shrink(1.0), 8.0, pal.hover);
                        }
                        ui.painter().text(c.center(), Align2::CENTER_CENTER, *e, font(24.0), pal.text);
                        let resp = if name.is_empty() { resp } else { resp.on_hover_text(*name) };
                        if resp.clicked() {
                            picked = Some(e.to_string());
                        }
                    }
                }
                y += lh;
            }
        });
        if query.is_empty() {
            ui.ctx().data_mut(|d| d.insert_temp(scroll_key, out.state.offset().y));
        }
        picked
    }

    /// The reactions offered from a message's hover button (or the menu's "+"): the six
    /// quick ones with yours highlighted, and "+" for every emoji.
    fn react_bar_ui(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let Some(bar) = &self.react_bar else { return };
        let (chat, id, at, full) = (bar.chat.clone(), bar.id.clone(), bar.at, bar.full);
        if self.open.as_deref() != Some(chat.as_str()) || self.viewer.is_some() || self.dialog.is_some() {
            self.react_bar = None;
            return;
        }
        let Some(m) = self.store.chats.get(&chat).and_then(|c| c.find(&id).map(|i| &c.messages[i])) else {
            self.react_bar = None;
            return;
        };
        let mine = m.reactions.iter().find(|(w, _)| w == "me").map(|(_, e)| e.clone());
        let pal = self.pal;
        let screen = ctx.content_rect();
        const GRID: f32 = 300.0;
        let size = if full { vec2(352.0, GRID + 92.0) } else { vec2(7.0 * 40.0 + 12.0, 50.0) };
        // above the button (below if there's no room), kept on screen
        let mut pos = pos2(at.center().x - size.x / 2.0, at.top() - size.y - 6.0);
        if pos.y < screen.top() + 8.0 {
            pos.y = at.bottom() + 6.0;
        }
        pos.x = pos.x.clamp(screen.left() + 8.0, (screen.right() - size.x - 8.0).max(screen.left() + 8.0));
        pos.y = pos.y.clamp(screen.top() + 8.0, (screen.bottom() - size.y - 8.0).max(screen.top() + 8.0));
        let bar_rect = Rect::from_min_size(pos, size);
        let (mut close, mut react, mut more) = (false, None, false);
        egui::Area::new(Id::new(("react-bar", full))).fixed_pos(pos).order(egui::Order::Foreground).show(ctx, |ui| {
            crate::motion::tag(ui, crate::motion::Motion::Slide(vec2(0.0, 8.0)), 0);
            let (r, _) = ui.allocate_exact_size(size, Sense::click());
            let round = if full { 12.0 } else { 25.0 };
            ui.painter().rect_filled(r.translate(vec2(0.0, 2.0)), round, Color32::from_black_alpha(if pal.dark { 90 } else { 35 }));
            ui.painter().rect_filled(r, round, if pal.dark { theme::hex(0x233138) } else { Color32::WHITE });
            if full {
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink(8.0)));
                react = self.emoji_panel(&mut child, r.width() - 16.0, GRID, "react");
            } else {
                for (i, e) in QUICK_REACTIONS.iter().enumerate() {
                    let c = Rect::from_center_size(pos2(r.left() + 26.0 + i as f32 * 40.0, r.center().y), vec2(38.0, 38.0));
                    let resp = ui.interact(c, Id::new(("react-quick", i)), Sense::click());
                    if mine.as_deref() == Some(*e) {
                        ui.painter().circle_filled(c.center(), 18.0, pal.selected);
                    }
                    let g = hov(ui, &resp);
                    ui.painter().text(c.center() - vec2(0.0, 3.0 * g), Align2::CENTER_CENTER, *e, font(22.0 + 5.0 * g), pal.text);
                    if resp.clicked() {
                        react = Some(e.to_string());
                    }
                }
                let c = Rect::from_center_size(pos2(r.left() + 26.0 + 6.0 * 40.0, r.center().y), vec2(34.0, 34.0));
                let resp = ui.interact(c, Id::new("react-more"), Sense::click());
                hover_circle(ui, &resp, c.center(), 16.0, pal.hover);
                ui.painter().circle_stroke(c.center(), 15.0, Stroke::new(1.0, pal.line));
                ui.painter().text(c.center(), Align2::CENTER_CENTER, icon::ADD, font(13.0), pal.dim);
                if resp.on_hover_text("More reactions").clicked() {
                    more = true;
                }
            }
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                close = true;
            }
        });
        // a click anywhere else closes it (the button that opened it toggles it itself)
        if ctx.input(|i| i.pointer.any_pressed()) {
            if let Some(p) = ctx.input(|i| i.pointer.interact_pos()) {
                if !bar_rect.expand(4.0).contains(p) && !at.contains(p) {
                    close = true;
                }
            }
        }
        if let Some(e) = react {
            if full {
                self.remember_emoji(e.clone());
            }
            actions.push(Action::React(chat, id, e));
            self.react_bar = None;
        } else if more {
            self.emoji_q.clear();
            self.recent_emoji = self.settings.recent_emoji.clone();
            if let Some(b) = &mut self.react_bar {
                b.full = true;
            }
        } else if close {
            self.react_bar = None;
        }
    }

    /// *Message info*: the message, then when it was delivered and read (and played, for a
    /// voice message), as in WhatsApp. In a group, who has read it and who has only got it.
    fn msg_info_page(&mut self, ui: &mut Ui, body: Rect, chat: &str, id: &str) {
        let pal = self.pal;
        let Some(c) = self.store.chats.get(chat) else { return };
        let Some(m) = c.find(id).map(|i| c.messages[i].clone()) else { return };
        let is_group = c.is_group();
        // played, for a voice message; opened, for a view-once one
        let voice = matches!(m.kind, Kind::Voice) || m.once;
        let (played_l, played_by) = if m.once { ("Opened", "Opened by") } else { ("Played", "Played by") };
        let today = Local::now().date_naive();
        let when = |ts: i64| -> String {
            let Some(t) = Local.timestamp_opt(ts, 0).single() else { return String::new() };
            let at = t.format("%H:%M");
            let d = t.date_naive();
            if d == today {
                format!("Today at {at}")
            } else if d == today.pred_opt().unwrap_or(today) {
                format!("Yesterday at {at}")
            } else if d < today && (today - d).num_days() < 7 {
                format!("{} at {at}", t.format("%A"))
            } else {
                format!("{} at {at}", t.format("%d/%m/%Y"))
            }
        };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
        egui::ScrollArea::vertical().id_salt(("msg-info", chat, id)).auto_shrink([false, false]).show(&mut child, |ui| {
            let w = ui.available_width();
            // the message on the chat's background, like a bubble of yours
            let text = m.preview();
            let g = bidi::galley(ui.painter(), &text, font(14.5), pal.text, (w * 0.75 - 24.0).max(60.0), 6);
            let (tk, tk_col) = tick(m.status, pal);
            let meta = format!("{}  ", fmt_time(m.ts));
            let meta_g = ui.painter().layout_no_wrap(meta, font(11.0), pal.dim);
            let tick_g = ui.painter().layout_no_wrap(tk.to_string(), font(11.0), tk_col);
            let bw = (g.size().x.max(meta_g.size().x + tick_g.size().x) + 20.0).min(w - 48.0);
            let bh = g.size().y + 16.0 + 16.0;
            let (area, _) = ui.allocate_exact_size(vec2(w, bh + 40.0), Sense::hover());
            ui.painter().rect_filled(area, 0.0, pal.chat_bg);
            let b = Rect::from_min_size(pos2(area.right() - 24.0 - bw, area.top() + 20.0), vec2(bw, bh));
            ui.painter().rect_filled(b, 8.0, pal.bubble_out);
            let gh = g.size().y;
            put(ui.painter(), g, b.left() + 10.0, b.top() + 8.0, pal.text);
            let my = b.top() + 8.0 + gh + 2.0;
            let tw = tick_g.size().x;
            ui.painter().galley(pos2(b.right() - 10.0 - tw - meta_g.size().x, my), meta_g, pal.dim);
            ui.painter().galley(pos2(b.right() - 10.0 - tw, my), tick_g, tk_col);
            let row = |ui: &mut Ui, label: &str, marks: &str, col: Color32, value: &str| {
                let (r, _) = ui.allocate_exact_size(vec2(w, 64.0), Sense::hover());
                ui.painter().text(pos2(r.left() + 24.0, r.top() + 14.0), Align2::LEFT_TOP, marks, font(14.0), col);
                ui.painter().text(pos2(r.left() + 56.0, r.top() + 14.0), Align2::LEFT_TOP, label, font(15.0), pal.text);
                ui.painter().text(pos2(r.left() + 56.0, r.top() + 36.0), Align2::LEFT_TOP, value, font(13.5), pal.dim);
                ui.painter().hline((r.left() + 24.0)..=(r.right() - 24.0), r.bottom() - 0.5, Stroke::new(1.0, pal.line));
            };
            ui.add_space(6.0);
            if !is_group {
                // one person: the first time anyone (any of their devices) got, read, played it
                let first = |f: fn(&crate::store::Seen) -> i64| m.seen.iter().map(f).filter(|t| *t > 0).min();
                let (got, read, played) = (first(|s| s.got), first(|s| s.read), first(|s| s.played));
                let known = |t: Option<i64>, reached: bool| match t {
                    Some(t) => when(t),
                    None if reached => "Time not known".to_string(),
                    None => "—".to_string(),
                };
                if voice {
                    row(ui, played_l, "✓✓", pal.tick_read, &known(played, m.status >= Status::Played));
                }
                row(ui, "Read", "✓✓", pal.tick_read, &known(read, m.status >= Status::Read));
                row(ui, "Delivered", "✓✓", pal.dim, &known(got, m.status >= Status::Delivered));
            } else {
                // a list per stage: who played (voice), read, or only got it so far
                let mut sections: Vec<(&str, &str, Color32, Vec<(String, i64)>)> = vec![];
                if voice {
                    sections.push((played_by, "✓✓", pal.tick_read, m.seen.iter().filter(|s| s.played > 0).map(|s| (s.who.clone(), s.played)).collect()));
                }
                let read: Vec<(String, i64)> = m.seen.iter().filter(|s| s.read > 0 && !(voice && s.played > 0)).map(|s| (s.who.clone(), s.read)).collect();
                sections.push(("Read by", "✓✓", pal.tick_read, read));
                sections.push(("Delivered to", "✓✓", pal.dim, m.seen.iter().filter(|s| s.read == 0 && s.got > 0).map(|s| (s.who.clone(), s.got)).collect()));
                for (title, marks, col, mut people) in sections {
                    people.sort_by_key(|(_, t)| -*t);
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        ui.label(egui::RichText::new(marks).font(font(14.0)).color(col));
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new(title).font(font(14.0)).color(pal.dim));
                    });
                    ui.add_space(4.0);
                    if people.is_empty() {
                        ui.horizontal(|ui| {
                            ui.add_space(24.0);
                            ui.label(egui::RichText::new("—").font(font(14.0)).color(pal.dim));
                        });
                    }
                    for (who, t) in people {
                        let name = self.store.person_name(&who);
                        let (r, _) = ui.allocate_exact_size(vec2(w, 60.0), Sense::hover());
                        self.draw_avatar(ui, Rect::from_center_size(pos2(r.left() + 46.0, r.center().y), vec2(40.0, 40.0)), &who, &name);
                        let ng = bidi::galley(ui.painter(), &name, font(15.0), pal.text, w - 100.0, 1);
                        put(ui.painter(), ng, r.left() + 80.0, r.center().y - 19.0, pal.text);
                        ui.painter().text(pos2(r.left() + 80.0, r.center().y + 2.0), Align2::LEFT_TOP, when(t), font(13.0), pal.dim);
                    }
                    ui.add_space(14.0);
                }
                if m.seen.is_empty() && m.status >= Status::Delivered {
                    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 24, top: 0, bottom: 0 }).show(ui, |ui| {
                        ui.set_width(w - 48.0);
                        ui.label(egui::RichText::new("This message was sent before this computer kept track of who read what.").font(font(13.0)).color(pal.dim));
                    });
                }
            }
        });
    }

    /// The list of who reacted to a message, under (or over) its reactions: a tab for all and
    /// one per emoji, then a row per person. Clicking your own row takes your reaction back.
    fn react_list_ui(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let Some(l) = &self.react_list else { return };
        let (chat, id, at, tab) = (l.chat.clone(), l.id.clone(), l.at, l.tab.clone());
        let reactions = match self.store.chats.get(&chat).and_then(|c| c.find(&id).map(|i| &c.messages[i])) {
            Some(m) if self.open.as_deref() == Some(chat.as_str()) && self.viewer.is_none() && self.dialog.is_none() && !m.reactions.is_empty() && !m.revoked => m.reactions.clone(),
            _ => {
                self.react_list = None;
                return;
            }
        };
        // yours first, then in the order they came
        let mut people: Vec<(String, String)> = reactions.iter().filter(|(w, _)| w == "me").chain(reactions.iter().filter(|(w, _)| w != "me")).cloned().collect();
        let mut tabs: Vec<(String, usize)> = vec![];
        for (_, e) in &people {
            match tabs.iter_mut().find(|(x, _)| x == e) {
                Some((_, n)) => *n += 1,
                None => tabs.push((e.clone(), 1)),
            }
        }
        tabs.sort_by(|a, b| b.1.cmp(&a.1));
        let tab = tab.filter(|t| tabs.iter().any(|(e, _)| e == t));
        if let Some(t) = &tab {
            people.retain(|(_, e)| e == t);
        }
        let pal = self.pal;
        let screen = ctx.content_rect();
        const ROW: f32 = 52.0;
        let rows_h = (people.len().min(6) as f32) * ROW;
        let size = vec2(300.0, 46.0 + rows_h + 8.0);
        // under the reactions (over them if there's no room), kept on screen
        let mut pos = pos2(at.center().x - size.x / 2.0, at.bottom() + 6.0);
        if pos.y + size.y > screen.bottom() - 8.0 {
            pos.y = at.top() - size.y - 6.0;
        }
        pos.x = pos.x.clamp(screen.left() + 8.0, (screen.right() - size.x - 8.0).max(screen.left() + 8.0));
        pos.y = pos.y.clamp(screen.top() + 8.0, (screen.bottom() - size.y - 8.0).max(screen.top() + 8.0));
        let rect = Rect::from_min_size(pos, size);
        let (mut close, mut new_tab, mut remove) = (false, None, None);
        egui::Area::new(Id::new("react-list")).fixed_pos(pos).order(egui::Order::Foreground).show(ctx, |ui| {
            crate::motion::tag(ui, crate::motion::Motion::Slide(vec2(0.0, -6.0)), 0);
            let (r, _) = ui.allocate_exact_size(size, Sense::click());
            let p = ui.painter().clone();
            p.rect_filled(r.translate(vec2(0.0, 2.0)), 12.0, Color32::from_black_alpha(if pal.dark { 90 } else { 35 }));
            p.rect_filled(r, 12.0, if pal.dark { theme::hex(0x233138) } else { Color32::WHITE });
            if !pal.dark {
                // (white on white panels needs an edge)
                p.rect_stroke(r, 12.0, Stroke::new(1.0, pal.line), StrokeKind::Inside);
            }
            // tabs: All, then each emoji with its count
            let mut x = r.left() + 10.0;
            let all = format!("All {}", reactions.len());
            let entries: Vec<(Option<String>, String)> = std::iter::once((None, all)).chain(tabs.iter().map(|(e, n)| (Some(e.clone()), format!("{e} {n}")))).collect();
            for (key, label) in entries {
                let g = p.layout_no_wrap(label, font(14.0), pal.text);
                let w = g.size().x + 20.0;
                if x + w > r.right() - 6.0 {
                    break;
                }
                let t = Rect::from_min_size(pos2(x, r.top() + 4.0), vec2(w, 38.0));
                let resp = ui.interact(t, Id::new(("react-tab", key.as_deref().unwrap_or("all"))), Sense::click());
                hover_rect(ui, &resp, t.shrink2(vec2(0.0, 4.0)), 8.0, pal.hover);
                let on = key == tab;
                let col = if on { pal.accent } else { pal.dim };
                p.galley(t.center() - g.size() / 2.0, g, col);
                if on {
                    p.rect_filled(Rect::from_min_max(pos2(t.left() + 4.0, t.bottom() - 3.0), pos2(t.right() - 4.0, t.bottom())), 1.5, pal.accent);
                }
                if resp.clicked() {
                    new_tab = Some(key);
                }
                x += w + 2.0;
            }
            p.hline(r.x_range(), r.top() + 44.0, Stroke::new(1.0, pal.line));
            // a row per person (scrolls past six)
            let list = Rect::from_min_max(pos2(r.left(), r.top() + 46.0), pos2(r.right(), r.bottom() - 4.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
            egui::ScrollArea::vertical().id_salt("react-list-rows").max_height(rows_h).auto_shrink([false, true]).show(&mut child, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (who, e) in &people {
                    let me = who == "me";
                    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), if me { Sense::click() } else { Sense::hover() });
                    if me {
                        hover_rect(ui, &resp, row, 0.0, pal.hover);
                    }
                    let jid = if me { self.store.me.clone() } else { who.clone() };
                    let name = if me { "You".to_string() } else { self.store.person_name(who) };
                    // (your picture's initials come from your own name)
                    let av_name = if me { self.store.my_name.clone() } else { name.clone() };
                    self.draw_avatar(ui, Rect::from_center_size(pos2(row.left() + 32.0, row.center().y), vec2(36.0, 36.0)), &jid, &av_name);
                    let tw = row.width() - 120.0;
                    let ng = bidi::galley(ui.painter(), &name, font(15.0), pal.text, tw, 1);
                    if me {
                        put(ui.painter(), ng, row.left() + 62.0, row.center().y - 19.0, pal.text);
                        ui.painter().text(pos2(row.left() + 62.0, row.center().y + 2.0), Align2::LEFT_TOP, "Click to remove", font(13.0), pal.dim);
                    } else {
                        let h = ng.size().y;
                        put(ui.painter(), ng, row.left() + 62.0, row.center().y - h / 2.0, pal.text);
                    }
                    ui.painter().text(pos2(row.right() - 22.0, row.center().y), Align2::CENTER_CENTER, e, font(20.0), pal.text);
                    if me && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        remove = Some(e.clone());
                    }
                }
            });
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                close = true;
            }
        });
        // a click anywhere else closes it (the reactions that opened it toggle it themselves)
        if ctx.input(|i| i.pointer.any_pressed()) {
            if let Some(p) = ctx.input(|i| i.pointer.interact_pos()) {
                if !rect.expand(4.0).contains(p) && !at.contains(p) {
                    close = true;
                }
            }
        }
        if let Some(e) = remove {
            // reacting again with the same emoji takes it back
            actions.push(Action::React(chat, id, e));
            self.react_list = None;
        } else if close {
            self.react_list = None;
        } else if let (Some(t), Some(l)) = (new_tab, &mut self.react_list) {
            l.tab = t;
        }
    }

    /// Puts an emoji in place of the ":name" being typed.
    fn apply_emoji_code(&mut self, ctx: &egui::Context, chat: &str, e: &str) {
        let Some(draft) = self.drafts.get_mut(chat) else { return };
        let Some(n) = crate::emoji::typed_code(draft).map(str::len) else { return };
        draft.truncate(draft.len() - n - 1);
        draft.push_str(e);
        let end = draft.chars().count();
        let id = Id::new(("bidi_edit", "composer"));
        let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(end))));
        st.store(ctx, id);
        self.emoji_sel = 0;
        self.focus_composer = true;
        self.remember_emoji(e.to_string());
    }

    /// Puts "@Name " in place of the "@…" being typed, and remembers who it is.
    fn apply_mention(&mut self, ctx: &egui::Context, chat: &str, (name, jid): &(String, String)) {
        let Some(draft) = self.drafts.get_mut(chat) else { return };
        let Some(at) = draft.rfind('@') else { return };
        draft.truncate(at);
        let shown = format!("@{name}");
        draft.push_str(&shown);
        draft.push(' ');
        let end = draft.chars().count();
        self.draft_mentions.entry(chat.to_string()).or_default().push((shown, jid.clone()));
        let id = Id::new(("bidi_edit", "composer"));
        let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(end))));
        st.store(ctx, id);
        self.mention_sel = 0;
        self.focus_composer = true;
    }

    /// The draft's picked "@Name"s become "@number", with the JIDs to send along.
    fn resolve_mentions(&mut self, chat: &str, mut text: String) -> (String, Vec<String>) {
        let mut jids = vec![];
        for (shown, jid) in self.draft_mentions.remove(chat).unwrap_or_default() {
            if text.contains(&shown) {
                let user = jid.split(['@', ':']).next().unwrap_or("").to_string();
                text = text.replace(&shown, &format!("@{user}"));
                if !jids.contains(&jid) {
                    jids.push(jid);
                }
            }
        }
        (text, jids)
    }

    /// Remembers a reaction for the chat list (a removed one clears it again).
    fn note_reaction(&mut self, chat: &str, target: &str, who: &str, emoji: &str, live: bool) {
        let Some(c) = self.store.chats.get_mut(chat) else { return };
        if emoji.is_empty() {
            if c.reaction.as_ref().is_some_and(|r| r.target == target && r.who == who) {
                c.reaction = None;
                self.store.dirty = true;
            }
        } else if live {
            c.reaction = Some(crate::store::Reacted { who: who.into(), emoji: emoji.into(), target: target.into(), ts: now() });
            self.store.dirty = true;
        }
    }

    /// "Dana reacted ❤️ to “see you…”" for a chat's latest reaction, while no newer message
    /// came.
    fn reaction_line(&self, chat: &str) -> Option<String> {
        let c = self.store.chats.get(chat)?;
        let r = c.reaction.as_ref()?;
        if c.messages.last().is_some_and(|m| m.ts > r.ts) {
            return None;
        }
        let m = &c.messages[c.find(&r.target)?];
        let mut quote = self.preview(m);
        if let Some((i, _)) = quote.char_indices().nth(60) {
            quote.truncate(i);
            quote.push('…');
        }
        let who = if r.who == "me" {
            "You reacted".to_string()
        } else if c.is_group() {
            format!("{} reacted", self.store.person_name(&r.who).trim_start_matches("~ "))
        } else {
            "Reacted".to_string() // the chat's name already says who
        };
        Some(format!("{who} {} to “{quote}”", r.emoji))
    }

    /// A message in one line, with @mentions as names.
    fn preview(&self, m: &Msg) -> String {
        let p = m.preview();
        if !p.contains('@') {
            return p;
        }
        crate::format::parse(&p, |d| self.mention(d, &m.mentions)).text
    }

    /// "@digits" in a message: the person it names, as (name, JID), if we know them.
    fn mention(&self, digits: &str, mentioned: &[String]) -> Option<(String, String)> {
        let user = |j: &str| j.split(['@', ':']).next().unwrap_or("").to_string();
        let jid = mentioned
            .iter()
            .find(|j| user(j) == digits)
            .cloned()
            .or_else(|| [format!("{digits}@s.whatsapp.net"), format!("{digits}@lid")].into_iter().find(|j| self.store.contacts.contains_key(j) || self.store.lid_pn.contains_key(j) || self.store.is_me(j)))?;
        let name = if self.store.is_me(&self.store.canon(&jid)) && !self.store.my_name.is_empty() { self.store.my_name.clone() } else { self.store.person_name(&jid) };
        Some((name.trim_start_matches("~ ").to_string(), jid))
    }
}

/// Background colours for text statuses (0xAARRGGBB), as on the phone.
const STATUS_COLORS: [u32; 8] = [0xFF54_C265, 0xFF7E_90A3, 0xFFC1_A03F, 0xFF8B_6990, 0xFF57_C9FF, 0xFFE2_6E6E, 0xFF24_3640, 0xFFAD_8773];

/// Animation lengths; `WRS_ANIM_SCALE=10` slows them down to check them frame by frame.
/// A line through an icon: it's off.
fn slash(p: &egui::Painter, c: egui::Pos2, r: f32, col: Color32) {
    p.line_segment([c + vec2(-r, -r), c + vec2(r, r)], Stroke::new(2.0, col));
}

fn anim_secs(secs: f32) -> f32 {
    static SCALE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    secs * *SCALE.get_or_init(|| std::env::var("WRS_ANIM_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0))
}

/// Ease-out: quick to start, gentle to land.
fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// 0 → 1 over `secs` from when `id` is shown (again: it wasn't drawn the pass before),
/// eased. Keeps repainting until done.
fn appear(ctx: &egui::Context, id: Id, secs: f32) -> f32 {
    let t = (shown_for(ctx, id) / anim_secs(secs)).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    ease(t)
}

/// A sound key's file (see `Settings::chat_sounds`); None for the Windows sound or none.
fn sound_file(key: &str) -> Option<PathBuf> {
    match key {
        "" | "windows" | "none" => None,
        _ => match key.strip_prefix("preset:") {
            Some(id) => crate::sounds::path(id),
            None => {
                let p = crate::store::data_dir().join("sounds").join(key);
                p.exists().then_some(p)
            }
        },
    }
}

/// Plays a sound key once (to hear a choice).
fn play_sound_key(key: &str) {
    match (key, sound_file(key)) {
        ("none", _) => {}
        (_, Some(p)) => crate::sys::play_sound(&p),
        _ => crate::sys::play_default_sound(),
    }
}

/// Seconds since `id` was first drawn (counted again from 0 if it wasn't drawn the pass before).
fn shown_for(ctx: &egui::Context, id: Id) -> f32 {
    let now = ctx.input(|i| i.time);
    let pass = ctx.cumulative_pass_nr();
    let start = ctx.data_mut(|d| {
        let e = d.get_temp_mut_or_insert_with(id, || (now, pass));
        if e.1 + 1 < pass {
            *e = (now, pass);
        }
        e.1 = pass;
        e.0
    });
    (now - start) as f32
}

/// Ease-out with a little overshoot, for things that pop in (badges, reactions, buttons).
fn ease_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    let k = 1.9;
    1.0 + (k + 1.0) * t * t * t + k * t * t
}

/// How hovered `resp` is, 0 → 1, fading over a short moment instead of snapping.
/// A message's menu: opens on a right-click anywhere in the bubble, like egui's
/// `container_context_menu`, or when `open` (the hover ⌄ button was clicked).
fn msg_menu(resp: &egui::Response, open: bool, add: impl FnOnce(&mut Ui)) {
    let cmd = if open || resp.container_secondary_clicked() {
        Some(egui::SetOpenCommand::Bool(true))
    } else if resp.container_clicked() {
        Some(egui::SetOpenCommand::Bool(false))
    } else {
        None
    };
    egui::Popup::menu(resp).open_memory(cmd).at_pointer_fixed().show(add);
}

/// Every emoji the fonts can draw, by category (worked out the first time a panel opens).
fn emoji_sections(ctx: &egui::Context) -> &'static [crate::emoji::Section] {
    static S: std::sync::OnceLock<Vec<crate::emoji::Section>> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let f = font(22.0);
        ctx.fonts_mut(|fonts| crate::emoji::sections(|e| e.chars().filter(|c| *c != '\u{fe0f}').all(|c| fonts.has_glyph(&f, c))))
    })
}

fn hov(ui: &Ui, resp: &egui::Response) -> f32 {
    ease(ui.ctx().animate_bool_with_time(resp.id.with("hov"), resp.hovered(), anim_secs(0.12)))
}

/// The round highlight behind an icon button: grows and fades in on hover, darker while pressed.
fn hover_circle(ui: &Ui, resp: &egui::Response, c: egui::Pos2, r: f32, col: Color32) {
    hover_circle_t(ui, resp, c, r, col, hov(ui, resp));
}

fn hover_circle_t(ui: &Ui, resp: &egui::Response, c: egui::Pos2, r: f32, col: Color32, t: f32) {
    let down = ease(ui.ctx().animate_bool_with_time(resp.id.with("down"), resp.is_pointer_button_down_on(), anim_secs(0.08)));
    if t > 0.0 {
        ui.painter().circle_filled(c, r * (0.8 + 0.2 * t) * (1.0 - 0.06 * down), col.gamma_multiply(t * (1.0 + 0.6 * down)));
    }
}

/// A row's hover highlight, fading in and out.
fn hover_rect(ui: &Ui, resp: &egui::Response, r: Rect, radius: f32, col: Color32) {
    let t = hov(ui, resp);
    if t > 0.0 {
        ui.painter().rect_filled(r, radius, col.gamma_multiply(t));
    }
}

/// Where a list row is drawn while the list reorders: (offset from its slot, opacity).
fn row_motion(ctx: &egui::Context, id: Id, index: usize, row_h: f32) -> (f32, f32) {
    let now = ctx.input(|i| i.time);
    let pass = ctx.cumulative_pass_nr();
    // (slot, rows it started away from the slot, fade instead of slide, start, last pass drawn)
    let (from, fade, start) = ctx.data_mut(|d| {
        let e = d.get_temp_mut_or_insert_with(id, || (index, 0.0f32, false, f64::MIN, pass));
        if e.0 != index {
            let p = ((now - e.3) as f32 / anim_secs(0.3)).clamp(0.0, 1.0);
            let cur = if e.2 { 0.0 } else { e.1 * (1.0 - ease(p)) };
            let delta = e.0 as f32 + cur - index as f32;
            if e.4 + 1 >= pass {
                e.2 = delta.abs() > 2.5;
                e.1 = if e.2 { 0.0 } else { delta };
                e.3 = now;
            } else {
                e.3 = f64::MIN;
            }
            e.0 = index;
        }
        e.4 = pass;
        (e.1, e.2, e.3)
    });
    let p = ((now - start) as f32 / anim_secs(if fade { 0.24 } else { 0.3 })).clamp(0.0, 1.0);
    if p >= 1.0 {
        return (0.0, 1.0);
    }
    ctx.request_repaint();
    if fade { (0.0, ease(p)) } else { (from * row_h * (1.0 - ease(p)), 1.0) }
}

/// Puts already-painted shapes `from..to` of `layer` on top of everything painted after them.
fn raise_shapes(ctx: &egui::Context, layer: egui::LayerId, from: egui::layers::ShapeIdx, to: egui::layers::ShapeIdx) {
    ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        let mut moved = vec![];
        for i in from.0..to.0 {
            list.mutate_shape(egui::layers::ShapeIdx(i), |c| moved.push((c.clip_rect, std::mem::replace(&mut c.shape, egui::Shape::Noop))));
        }
        for (clip, shape) in moved {
            list.add(clip, shape);
        }
    });
}

/// Moves already-painted shapes `from..to` of `layer` by `d`, keeping their clip rectangles:
/// slides a whole stretch of the UI without laying it out again.
fn shift_shapes(ctx: &egui::Context, layer: egui::LayerId, from: egui::layers::ShapeIdx, to: egui::layers::ShapeIdx, d: egui::Vec2) {
    ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        for i in from.0..to.0 {
            list.mutate_shape(egui::layers::ShapeIdx(i), |c| c.shape.translate(d));
        }
    });
}

/// 1 normally; when `value` changes on something that was on screen the pass before, dips
/// and bounces back (a pop), for badges and reactions that just changed.
fn pop_on_change(ctx: &egui::Context, id: Id, value: u64) -> f32 {
    let now = ctx.input(|i| i.time);
    let pass = ctx.cumulative_pass_nr();
    let start = ctx.data_mut(|d| {
        let e = d.get_temp_mut_or_insert_with(id, || (value, f64::MIN, pass));
        if e.0 != value {
            e.1 = if e.2 + 1 >= pass { now } else { f64::MIN };
            e.0 = value;
        }
        e.2 = pass;
        e.1
    });
    let t = ((now - start) as f32 / anim_secs(0.32)).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    0.55 + 0.45 * ease_back(t)
}

/// Zooms and drags a picture in the viewer. `base` is where it sits when it fits the window;
/// returns where it's drawn now (and its response, for a right-click menu). The wheel zooms
/// toward the pointer, a drag moves it while it's bigger than the window, and a double-click
/// zooms in there (or back to fit).
fn zoom_pan(ui: &mut Ui, zoom: &mut f32, pan: &mut egui::Vec2, wheel: (f32, f32), base: Rect, screen: Rect) -> (Rect, egui::Response) {
    let cur = Rect::from_center_size(base.center() + *pan, base.size() * *zoom);
    let resp = ui.interact(cur, Id::new("viewer-zoom"), Sense::click_and_drag());
    let out = resp.clone();
    let mut f = wheel.1 * (wheel.0 * 0.005).exp();
    let mut at = ui.ctx().pointer_hover_pos().unwrap_or(base.center());
    if resp.double_clicked() {
        f = if *zoom > 1.001 { 1.0 / *zoom } else { 2.5 };
        at = resp.interact_pointer_pos().unwrap_or(at);
    }
    if (f - 1.0).abs() > 1e-4 {
        let new = (*zoom * f).clamp(1.0, 10.0);
        let k = new / *zoom;
        // the spot under the pointer stays under it
        let c = base.center() + *pan;
        *pan = at - (at - c) * k - base.center();
        *zoom = new;
    }
    if *zoom > 1.001 {
        if resp.dragged() {
            *pan += resp.drag_delta();
        }
        resp.on_hover_cursor(if ui.input(|i| i.pointer.primary_down()) { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
    }
    // no dragging it off screen: an edge can't come further in than the window's edge
    let size = base.size() * *zoom;
    let room = ((size - screen.size()) / 2.0).max(egui::Vec2::ZERO);
    let off = base.center() - screen.center();
    pan.x = (pan.x + off.x).clamp(-room.x, room.x) - off.x;
    pan.y = (pan.y + off.y).clamp(-room.y, room.y) - off.y;
    if *zoom <= 1.001 {
        *pan = egui::Vec2::ZERO;
    }
    (Rect::from_center_size(base.center() + *pan, size), out)
}

/// What a read receipt for a message needs: (id, sender, address it came from).
type ReadRef = (String, String, String);

fn read_ref(m: &Msg) -> ReadRef {
    (m.id.clone(), m.sender.clone(), m.via.clone())
}

/// Receipts for messages being read. Messages saved before their address was kept get one
/// for the phone number and one for the private ID, since either may be the one the phone
/// files the chat under.
fn read_refs(store: &crate::store::Store, chat: &str, msgs: &[&Msg]) -> Vec<ReadRef> {
    let mut out = vec![];
    for m in msgs {
        out.push(read_ref(m));
        if m.via.is_empty() {
            let who = if chat.ends_with("@g.us") { m.sender.as_str() } else { chat };
            if let Some(lid) = store.lid_of(who) {
                out.push((m.id.clone(), m.sender.clone(), lid.to_string()));
            }
        }
    }
    out
}

/// A submenu that stays open when one of its items is clicked, so sounds can be tried one
/// after another. Clicking outside it (or Escape) closes it.
/// "Mute notifications" with WhatsApp's choices (8 hours, 1 week, always), or "Unmute".
fn mute_menu(ui: &mut Ui, chat: &str, muted: bool, actions: &mut Vec<Action>) {
    if muted {
        if mi(ui, icon::BELL, "Unmute notifications").clicked() {
            actions.push(Action::Mute(chat.to_string(), 0));
        }
        return;
    }
    let job = panels::mi_job(ui, icon::MUTE, "Mute notifications");
    ui.menu_button(egui::WidgetText::from(job), |ui| {
        for (label, secs) in MUTE_FOR {
            if mi(ui, icon::CLOCK, label).clicked() {
                actions.push(Action::Mute(chat.to_string(), if secs < 0 { -1 } else { now() + secs }));
            }
        }
    });
}

fn sound_submenu(ui: &mut Ui, label: egui::text::LayoutJob, content: impl FnOnce(&mut Ui)) {
    use egui::containers::menu::{MenuConfig, SubMenuButton};
    SubMenuButton::new(egui::WidgetText::from(label))
        .config(MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside))
        .ui(ui, content);
}

/// A checkbox whose box has an outline: the theme draws widgets without one, which leaves an
/// unticked box nearly invisible on a dialog.
fn check(ui: &mut Ui, on: &mut bool, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.scope(|ui| {
        let dim = ui.visuals().weak_text_color();
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.bg_stroke = Stroke::new(1.5, dim);
        w.hovered.bg_stroke = Stroke::new(1.5, dim);
        ui.checkbox(on, text)
    })
    .inner
}

/// True on the first frame something is shown after not being shown (to focus its first field).
fn just_opened(ctx: &egui::Context, id: Id) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        let last = d.get_temp::<u64>(id);
        d.insert_temp(id, pass);
        last.is_none_or(|l| l + 1 < pass)
    })
}

fn first_url(text: &str) -> Option<String> {
    links::first(text)
}

/// A link's preview card in a message, measured.
struct CardLayout {
    tex: Option<TextureHandle>,
    /// Room for the round or square picture at the side.
    side: f32,
    title: Option<Arc<egui::Galley>>,
    sub: Option<Arc<egui::Galley>>,
    text_h: f32,
    img_h: f32,
    head_h: f32,
    w: f32,
    h: f32,
}

struct LinkCard {
    url: String,
    tex: Option<TextureHandle>,
    /// A wide picture across the top, rather than a square one at the side.
    big: bool,
    title: Option<Arc<egui::Galley>>,
    desc: Option<Arc<egui::Galley>>,
    host: Arc<egui::Galley>,
    img_h: f32,
    w: f32,
    h: f32,
}

/// Texture coordinates of the middle square of a picture.
fn square_uv(t: &TextureHandle) -> Rect {
    crop_uv(t, 1.0)
}

/// Texture coordinates of the middle of a picture cut to the aspect ratio `w / h`.
fn crop_uv(t: &TextureHandle, aspect: f32) -> Rect {
    let [w, h] = t.size().map(|v| v.max(1) as f32);
    let (cw, ch) = if w / h > aspect { (h * aspect / w, 1.0) } else { (1.0, w / aspect / h) };
    Rect::from_center_size(pos2(0.5, 0.5), vec2(cw, ch))
}

/// Short messages made only of emoji are shown large, like WhatsApp does.
fn is_emoji_only(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() || t.chars().count() > 12 {
        return false;
    }
    let mut n = 0;
    for c in t.chars() {
        let u = c as u32;
        let emoji = (0x1F000..=0x1FAFF).contains(&u) || (0x2600..=0x27BF).contains(&u) || (0x2B00..=0x2BFF).contains(&u);
        let joiner = u == 0x200D || (0xFE00..=0xFE0F).contains(&u) || (0x1F3FB..=0x1F3FF).contains(&u) || c == ' ';
        if emoji {
            n += 1;
        } else if !joiner {
            return false;
        }
    }
    (1..=3).contains(&n)
}

impl crate::backend::App for App {
    fn logic(&mut self, ctx: &egui::Context) {
        let pick = self.sound_pick.lock().unwrap().take();
        if let Some((chat, p)) = pick {
            self.set_sound(chat, &p);
        }
        CTX.with(|c| {
            if c.borrow().is_none() {
                *c.borrow_mut() = Some(ctx.clone());
            }
        });
        let mut n = 0;
        while let Ok(m) = self.rx.try_recv() {
            self.handle(ctx, m);
            n += 1;
            if n > 2000 {
                ctx.request_repaint();
                break;
            }
        }
        // muted or unmuted in the tray menu
        let quiet = crate::sys::QUIET_UNTIL.load(std::sync::atomic::Ordering::SeqCst);
        if quiet != self.settings.quiet_until {
            self.settings.quiet_until = quiet;
            self.settings.save();
        }
        // "Mute" picked in a notification
        let mutes = std::mem::take(&mut *crate::sys::TOAST_MUTES.lock().unwrap());
        for (c, time) in mutes {
            let Some((_, label, secs)) = crate::sys::MUTE_TIMES.into_iter().find(|t| t.0 == time) else { continue };
            let Some(ch) = self.store.chats.get(&c) else { continue };
            let name = self.store.chat_name(ch);
            self.run(ctx, Action::Mute(c, if secs < 0 { -1 } else { now() + secs }));
            self.notice(if secs < 0 { format!("{name} is muted") } else { format!("{name} is muted for {label}") });
        }
        // a photo picked for you or a group, ready
        let picked = self.photo_pick.lock().unwrap().take();
        if let Some((target, r)) = picked {
            match (r, &self.conn) {
                (Ok(jpeg), Some(c)) => {
                    c.set_picture(target, Some(jpeg));
                    self.notice("Changing the photo…");
                }
                (Ok(jpeg), None) => self.handle(ctx, Net::Picture { target, result: Ok(Some(jpeg)) }),
                (Err(e), _) => self.notice(e),
            }
        }
        // a reply typed in a notification: sent, and the chat is read (as on the phone)
        let replies = std::mem::take(&mut *crate::sys::TOAST_REPLIES.lock().unwrap());
        for (c, text) in replies {
            if self.store.chats.contains_key(&c) {
                self.send_text_to(c.clone(), text);
                self.mark_chat_read(c);
            }
        }
        // "Mark as read" clicked in a notification: read on the phone too, without opening it
        let reads = std::mem::take(&mut *crate::sys::TOAST_READS.lock().unwrap());
        for c in reads {
            if self.store.chats.contains_key(&c) {
                self.mark_chat_read(c);
            }
        }
        if let Some((t, n)) = self.demo_live {
            if t.elapsed() > Duration::from_millis(700) {
                self.demo_live = Some((Instant::now(), n + 1));
                for e in crate::demo::live_event(n) {
                    self.handle(ctx, e);
                }
                // `--history`: older messages keep arriving above, like a history sync
                if std::env::args().any(|a| a == "--history") {
                    self.handle(ctx, crate::demo::old_event(n));
                }
                // `--jump <text>`: after a few seconds, jump to the message containing it
                if n == 8 {
                    if let Some(q) = std::env::args().skip_while(|a| a != "--jump").nth(1) {
                        let hit = self.open.as_ref().and_then(|c| self.store.chats.get(c)).and_then(|c| c.messages.iter().find(|m| m.text.contains(&q)).map(|m| m.id.clone()));
                        if let Some(mid) = hit {
                            self.run(ctx, Action::JumpTo(mid));
                        }
                    }
                }
            }
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        // `--demo --play`: plays the newest voice message of the open chat once (for testing)
        static PLAYED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if self.demo && std::env::args().any(|a| a == "--play") && !PLAYED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            let hit = self.open.clone().and_then(|c| self.store.chats.get(&c).and_then(|ch| ch.messages.iter().rev().find(|m| m.kind == Kind::Voice)).map(|m| (c.clone(), m.id.clone())));
            if let Some((c, id)) = hit {
                self.run(ctx, Action::Seek(c, id, 0.3));
            }
        }
        // `--demo --missed`: messages that came while offline arrive once (for testing)
        static MISSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if self.demo && std::env::args().any(|a| a == "--missed") && !MISSED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            self.handle(ctx, crate::demo::missed_event());
        }
        // `--demo --show info|new|starred|poll|group|forward`: opens that panel or dialog once (for testing)
        static SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if self.demo && !SHOWN.swap(true, std::sync::atomic::Ordering::Relaxed) {
            let args: Vec<String> = std::env::args().collect();
            for what in args.iter().enumerate().filter(|(_, a)| *a == "--show").filter_map(|(i, _)| args.get(i + 1)) {
                let open = self.open.clone();
                match (what.as_str(), open) {
                    ("info", Some(c)) => self.run(ctx, Action::Info(c)),
                    ("new", _) => self.side = Side::NewChat,
                    ("starred", _) => self.side = Side::Starred,
                    ("calls", _) => self.go_tab(Tab::Calls),
                    ("status", _) => self.go_tab(Tab::Status),
                    ("profile", _) => self.go_tab(Tab::Profile),
                    ("settings", _) => self.go_tab(Tab::Settings),
                    ("newcall", _) => {
                        self.go_tab(Tab::Calls);
                        self.side = Side::NewChat;
                        self.new_call = true;
                    }
                    ("privacy" | "notifications" | "chatsettings" | "help" | "blocked", _) => {
                        self.go_tab(Tab::Settings);
                        let page = match what.as_str() {
                            "privacy" => Page::Privacy,
                            "notifications" => Page::Notifications,
                            "chatsettings" => Page::Chats,
                            "blocked" => Page::Blocked,
                            _ => Page::Help,
                        };
                        if matches!(page, Page::Privacy | Page::Blocked) {
                            self.privacy = None;
                            self.side = Side::Page(Page::Privacy);
                            self.load_privacy();
                        }
                        self.side = Side::Page(page);
                    }
                    ("media", Some(c)) => {
                        self.run(ctx, Action::Info(c));
                        self.info_media = Some(0);
                    }
                    ("group", _) => self.new_group(),
                    ("poll", Some(c)) => self.dialog = Some(Dialog::Poll { chat: c, question: "Where should we eat?".into(), options: vec!["Pizza".into(), "Sushi".into(), String::new()], multi: true }),
                    ("forward", Some(c)) => {
                        if let Some(id) = self.store.chats.get(&c).and_then(|ch| ch.messages.last()).map(|m| m.id.clone()) {
                            self.run(ctx, Action::Forward(c, id));
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(p) = self.player.take_if(|p| p.finished()) {
            // a voice message that played to its end goes on to the next one right after it,
            // as on the phone
            let next = self.store.chats.get(&p.chat).and_then(|c| c.find(&p.id).and_then(|i| c.messages.get(i + 1))).filter(|m| m.kind == Kind::Voice && !m.revoked && m.media.is_some());
            if let Some(id) = next.map(|m| m.id.clone()) {
                self.play(p.chat.clone(), id, 0.0);
            }
        }
        if self.player.as_ref().is_some_and(|p| !p.paused()) || self.recorder.is_some() || !self.audio_loading.is_empty() || self.want_play.is_some() {
            ctx.request_repaint_after(Duration::from_millis(40));
        }
        // Ctrl + / Ctrl − / Ctrl 0 (egui zooms at the end of a frame): kept within bounds and
        // remembered for next time
        let z = ctx.zoom_factor();
        if self.zoom_seen > 0.0 && (z - self.zoom_seen).abs() > 0.001 && std::env::var_os("UI_TEST_ZOOM").is_none() {
            let c = z.clamp(ZOOM_MIN, ZOOM_MAX);
            if c != z {
                ctx.set_zoom_factor(c);
            }
            if (c - self.settings.zoom).abs() > 0.001 {
                self.settings.zoom = c;
                if !self.demo {
                    self.settings.save();
                }
                self.notices.retain(|(n, _)| !n.starts_with("Zoom "));
                self.notice(format!("Zoom {:.0}%", c * 100.0));
            }
        }
        self.zoom_seen = z;
        let focused = ctx.input(|i| i.focused);
        if focused && !self.focused {
            self.focused = true;
            self.mark_open_read();
        }
        self.focused = focused;
        // Show as online only while the window is in front (like WhatsApp Web), so your
        // phone still notifies you and contacts don't see you online all day.
        if focused {
            self.unfocused_since = None;
        } else if self.unfocused_since.is_none() {
            self.unfocused_since = Some(Instant::now());
        }
        let want = self.unfocused_since.is_none_or(|t| t.elapsed() < Duration::from_secs(ONLINE_GRACE));
        if want != self.online {
            self.online = want;
            let watch = if want { self.presence_watch() } else { vec![] };
            if let Some(conn) = &self.conn {
                conn.set_online(want, watch);
            }
        }
        if let Some(t) = self.unfocused_since.filter(|_| self.online) {
            ctx.request_repaint_after(Duration::from_secs(ONLINE_GRACE).saturating_sub(t.elapsed()) + Duration::from_millis(200));
        }
        // Ctrl+V of a photo or of files copied in Explorer, and files dropped on the window
        let paste_key = crate::backend::PASTE_KEY.swap(false, std::sync::atomic::Ordering::Relaxed);
        if self.open.is_some() && self.viewer.is_none() {
            let (text, img, dropped) = ctx.input(|i| {
                let text = i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)));
                let img = i.events.iter().find_map(|e| if let egui::Event::PasteImage(im) = e { Some(im.clone()) } else { None });
                let dropped: Vec<PathBuf> = i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect();
                (text, img, dropped)
            });
            if let Some(im) = img {
                self.stage_async(move || media::stage_image(&im));
            } else if paste_key && !text {
                self.stage_async(|| {
                    let files = arboard::Clipboard::new().ok()?.get().file_list().ok()?;
                    (!files.is_empty()).then(|| media::stage_files(files))
                });
            }
            if !dropped.is_empty() {
                self.stage_async(move || Some(media::stage_files(dropped)));
            }
        }
        let staged: Vec<media::Staged> = std::mem::take(&mut *self.picked.lock().unwrap());
        for s in staged {
            let Some(chat) = self.stage_for.lock().unwrap().take().or_else(|| self.open.clone()) else { continue };
            let tex = s.preview.map(|img| ctx.load_texture("attach-preview", img, TextureOptions::LINEAR));
            match &mut self.attach {
                Some(a) if a.chat == chat => {
                    a.files.extend(s.files);
                    a.doc &= s.doc;
                    if a.tex.is_none() {
                        a.tex = tex;
                    }
                }
                _ => self.attach = Some(Attach { chat, files: s.files, tex, focus: true, once: false, doc: s.doc }),
            }
        }
        if self.last_save.elapsed() > Duration::from_secs(8) && !self.demo {
            self.keep_drafts();
        }
        if self.store.dirty && self.last_save.elapsed() > Duration::from_secs(8) && !self.demo {
            self.store.save();
            self.last_save = Instant::now();
        }
        if self.store.dirty {
            ctx.request_repaint_after(Duration::from_secs(9));
        }
        // window title with the unread count
        let unread = self.store.chats.values().filter(|c| (c.unread > 0 || c.marked_unread) && !c.muted(now()) && !c.archived && !c.hidden).count();
        let title = if unread > 0 { format!("({unread}) {}", crate::sys::TITLE) } else { crate::sys::TITLE.to_string() };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.pal = theme::pal(ctx.global_style().visuals.dark_mode);
        // stickers not drawn last pass scrolled away (or their chat closed): stop them
        let pass = ctx.cumulative_pass_nr();
        let before = self.anim_playing.len();
        self.anim_playing.retain(|_, (.., seen)| *seen + 2 >= pass);
        if self.anim_playing.len() != before {
            self.free_anims();
        }
        // photos off screen for a while give their memory back
        self.previews.retain(|_, (_, seen)| *seen + 120 >= pass);
        // the wheel over a photo zooms it instead of scrolling the chat behind
        // (documents keep it: they scroll)
        if let Some(v) = self.viewer.as_mut().filter(|v| v.doc.is_none()) {
            v.wheel = ctx.input_mut(|i| {
                let d = i.smooth_scroll_delta.y;
                i.smooth_scroll_delta = egui::Vec2::ZERO;
                (d, i.zoom_delta())
            });
        }
        self.menu_open = egui::Popup::is_any_open(&ctx);
        // before the composer, so Enter and Escape go to the preview
        self.attach_ui(&ctx);
        self.snap_ui(&ctx);
        self.poll_places(&ctx);
        self.poll_sticker(&ctx);
        let mut actions = vec![];
        match self.phase {
            Phase::Starting | Phase::Pairing { .. } | Phase::Expired => {
                if matches!(self.phase, Phase::Starting) && !self.store.me.is_empty() {
                    self.phase = Phase::Ready;
                } else {
                    self.pairing_ui(ui);
                    self.notices_ui(&ctx);
                    return;
                }
            }
            Phase::Ready => {}
        }
        // a status showing gets the keys: nothing behind it keeps focus or sees Esc
        if let Some(st) = self.story.as_mut() {
            let reply = Id::new(("bidi_edit", "story-reply"));
            ctx.memory_mut(|m| {
                if let Some(f) = m.focused().filter(|f| *f != reply) {
                    m.surrender_focus(f);
                }
            });
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                // (Esc closes the "Viewed by" list first)
                if st.viewers {
                    st.viewers = false;
                } else {
                    st.esc = true;
                }
            }
        }
        // the photo viewer and a full-screen call get Esc before the panels behind them
        let full_call = self.call.as_ref().is_some_and(|c| c.state != CallState::Incoming && !c.small);
        // (Esc with a right-click menu open closes just the menu)
        let overlay_esc = (self.photo.is_some() || full_call) && !self.menu_open && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        if overlay_esc && self.photo.is_none() {
            // like its ⌄ button: back to the chats, the call stays on
            if let Some(c) = self.call.as_mut().filter(|c| c.ended.is_none()) {
                c.small = true;
            }
        }
        // Ctrl+C on a photo or sticker shown big, or on a profile picture, copies the picture
        // (and not text still selected in the chat behind it)
        let pic = match (&self.photo, &self.viewer) {
            (Some((jid, _)), _) => Some(Action::CopyPhoto(jid.clone())),
            (None, Some(v)) if self.story.is_none() && v.error.is_none() && matches!(v.kind, Kind::Image | Kind::Sticker) => Some(Action::CopyImage(v.chat.clone(), v.id.clone())),
            _ => None,
        };
        if let Some(a) = pic {
            let copy = ctx.input_mut(|i| {
                let n = i.events.len();
                i.events.retain(|e| !matches!(e, egui::Event::Copy));
                i.events.len() < n
            });
            if copy {
                actions.push(a);
            }
        }
        self.pan_ui(&ctx);
        self.shortcuts(&ctx, &mut actions);
        let full = ui.max_rect();
        let side_w = ((full.width() - RAIL_W) * 0.32).clamp(300.0, 460.0);
        let rail = Rect::from_min_size(full.min, vec2(RAIL_W, full.height()));
        let side = Rect::from_min_size(pos2(rail.right(), full.top()), vec2(side_w, full.height()));
        let main = Rect::from_min_max(pos2(side.right() + 1.0, full.top()), full.max);
        {
            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(rail).id_salt("rail"));
            c.set_clip_rect(rail);
            self.rail(&mut c, rail, &mut actions);
        }
        {
            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(side).id_salt("side"));
            c.set_clip_rect(side);
            self.sidebar(&mut c, &mut actions);
        }
        ui.painter().vline(side.right() + 0.5, full.y_range(), Stroke::new(1.0, self.pal.line));
        {
            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(main).id_salt("main"));
            c.set_clip_rect(main);
            self.chat_view(&mut c, &mut actions);
        }
        self.react_bar_ui(&ctx, &mut actions);
        self.react_list_ui(&ctx, &mut actions);
        self.viewer_ui(&ctx);
        self.story_ui(&ctx);
        self.photo_ui(&ctx, &mut actions, overlay_esc);
        self.status_text_ui(&ctx);
        self.call_ui(&ctx);
        self.dialog_ui(&ctx);
        self.keys_ui(&ctx);
        self.notices_ui(&ctx);
        if ctx.input(|i| i.key_pressed(Key::Escape)) && self.select.is_none() && !self.menu_open && self.viewer.is_none() && self.attach.is_none() && self.reply_to.is_none() && self.editing.is_none() && !self.emoji_open && self.recorder.is_none() && self.react_bar.is_none() && self.react_list.is_none() && self.story.is_none() && self.photo.is_none() && self.status_text.is_none() && self.call.as_ref().is_none_or(|c| c.small) {
            if !self.search.is_empty() {
                self.search.clear();
            } else if self.info_open && self.open.is_some() {
                if self.info_media.take().is_none() {
                    self.info_open = false;
                }
            } else if self.tab != Tab::Chats && self.side == Side::Chats {
                self.go_tab(Tab::Chats);
            } else if self.open.is_some() {
                self.open = None;
            }
        }
        DEFERRED.with(|d| actions.extend(d.borrow_mut().drain(..)));
        for a in actions {
            self.run(&ctx, a);
        }
        // typing indicators expire
        ctx.request_repaint_after(Duration::from_secs(5));
    }

    fn on_hide(&mut self) {
        if !self.demo {
            self.keep_drafts();
            self.store.save();
        }
    }

    fn on_exit(&mut self) {
        if !self.demo {
            self.keep_drafts();
            self.store.save();
        }
        if let Some(c) = self.conn.take() {
            c.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picking_messages() {
        let msg = |id: &str, kind: Kind| Msg { id: id.into(), kind, ..Default::default() };
        let list = vec![msg("a", Kind::Text), msg("b", Kind::Text), msg("s", Kind::System), msg("c", Kind::Text), msg("d", Kind::Text)];
        let mut ids = vec!["a".to_string()];
        // a click adds, a second click on the same one drops it
        toggle_pick(&mut ids, None, &list, "c");
        assert_eq!(ids, ["a", "c"]);
        toggle_pick(&mut ids, None, &list, "a");
        assert_eq!(ids, ["c"]);
        // Shift+click from "d" back to "b": everything between, without the system line
        toggle_pick(&mut ids, Some("d"), &list, "b");
        assert_eq!(ids, ["c", "b", "d"]);
        // an anchor that's gone is a plain click
        toggle_pick(&mut ids, Some("gone"), &list, "b");
        assert_eq!(ids, ["c", "d"]);
    }

    #[test]
    fn panning_is_faster_further_out() {
        assert_eq!(pan_speed(8.0), 0.0);
        assert!(pan_speed(60.0) > 100.0 && pan_speed(400.0) > 4.0 * pan_speed(150.0));
        assert_eq!(pan_speed(-120.0), -pan_speed(120.0));
    }

    #[test]
    fn formatting_keys_wrap_and_unwrap() {
        let run = |s: &str, a: usize, b: usize, m: char| {
            let mut c: Vec<char> = s.chars().collect();
            let r = super::wrap_marks(&mut c, a, b, &m.to_string());
            (c.into_iter().collect::<String>(), r)
        };
        let marks = |s: &str, a: usize, b: usize, m: &str| {
            let mut c: Vec<char> = s.chars().collect();
            let r = super::wrap_marks(&mut c, a, b, m);
            (c.into_iter().collect::<String>(), r)
        };
        // a ``` block takes all the lines picked, and comes off again
        assert_eq!(marks("one\ntwo", 0, 7, "```"), ("```one\ntwo```".into(), (3, 10)));
        assert_eq!(marks("```one\ntwo```", 3, 10, "```"), ("one\ntwo".into(), (0, 7)));
        assert_eq!(marks("```one\ntwo```", 0, 13, "```"), ("one\ntwo".into(), (0, 7)));
        assert_eq!(marks("a b", 2, 3, "`"), ("a `b`".into(), (3, 4)));
        assert!(super::marked_with(&"a `b`".chars().collect::<Vec<_>>(), 3, 4, "`"));
        assert!(!super::marked_with(&"a `b`".chars().collect::<Vec<_>>(), 3, 4, "*"));
        // the picked word gets marks and stays picked; the same key takes them off
        assert_eq!(run("say hello now", 4, 9, '*'), ("say *hello* now".into(), (5, 10)));
        assert_eq!(run("say *hello* now", 5, 10, '*'), ("say hello now".into(), (4, 9)));
        assert_eq!(run("say *hello* now", 4, 11, '*'), ("say hello now".into(), (4, 9)));
        // spaces at the ends stay outside the marks
        assert_eq!(run("a  big  b", 1, 8, '_'), ("a  _big_  b".into(), (4, 7)));
        // nothing picked: a pair to type between
        assert_eq!(run("hi ", 3, 3, '~'), ("hi ~~".into(), (4, 4)));
        // each line on its own, empty lines left alone
        assert_eq!(run("one\n\ntwo", 0, 8, '*').0, "*one*\n\n*two*");
        // Hebrew is wrapped by characters, like anything else
        assert_eq!(run("שלום עולם", 5, 9, '*').0, "שלום *עולם*");
    }

    #[test]
    fn emoji_only() {
        assert!(is_emoji_only("😂"));
        assert!(is_emoji_only("👍🏽"));
        assert!(is_emoji_only("❤️ ❤️"));
        assert!(!is_emoji_only("ok 👍"));
        assert!(!is_emoji_only(""));
    }

    #[test]
    fn initials_work() {
        assert_eq!(initials("Dana Levi"), "DL");
        assert_eq!(initials("+972 50"), "");
        assert_eq!(initials("~ yossi"), "Y");
    }

    #[test]
    fn urls() {
        assert_eq!(first_url("see https://x.com/a.").as_deref(), Some("https://x.com/a"));
        assert_eq!(first_url("www.ynet.co.il").as_deref(), Some("https://www.ynet.co.il"));
        assert_eq!(first_url("nothing"), None);
    }
}

#[cfg(test)]
mod search_tests {
    use super::*;

    #[test]
    fn finding_text() {
        assert_eq!(find_text("Dana and dana", "dana"), vec![0..4, 9..13]);
        assert_eq!(find_text("see you\nsoon", "you soon"), vec![4..12]);
        assert_eq!(find_text("שלום שלום", "לום"), vec![1..4, 6..9]);
        assert!(find_text("abc", "").is_empty());
        assert!(find_text("ab", "abc").is_empty());
    }

    #[test]
    fn picker_search() {
        let items: Vec<(String, String)> =
            [("972501112222@s.whatsapp.net", "Jordana"), ("1@g.us", "Team Dana"), ("972503334444@s.whatsapp.net", "דנה לוי")].map(|(a, b)| (a.to_string(), b.to_string())).into();
        assert_eq!(pick_matches(&items, " "), vec![0, 1, 2]);
        // a word that starts with it beats one that only contains it
        assert_eq!(pick_matches(&items, "dana"), vec![1, 0]);
        assert_eq!(pick_matches(&items, "לוי"), vec![2]);
        assert_eq!(pick_matches(&items, "50 333"), vec![2]);
        assert!(pick_matches(&items, "zzz").is_empty());
    }

    #[test]
    fn typed_numbers_become_chat_ids() {
        assert_eq!(number_jid("+972 50-123-4567", "").as_deref(), Some("972501234567@s.whatsapp.net"));
        assert_eq!(number_jid("050-1234567", "972500000000@s.whatsapp.net").as_deref(), Some("972501234567@s.whatsapp.net"));
        assert_eq!(number_jid("0501234567", "15550000000@s.whatsapp.net"), None);
        assert_eq!(number_jid("dana", ""), None);
        assert_eq!(number_jid("123", ""), None);
    }

    #[test]
    fn snippet_shows_the_match() {
        assert_eq!(snippet("short text", "text"), "short text");
        let long = format!("{} needle here", "x".repeat(60));
        let s = snippet(&long, "needle");
        assert!(s.starts_with('…') && s.contains("needle here"), "{s}");
        assert_eq!(snippet("שלום עולם", "עולם"), "שלום עולם");
    }
}
