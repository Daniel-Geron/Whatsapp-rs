//! Small Windows bits: file picker, notifications ("toasts"), single instance.

use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::core::HSTRING;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_RESTORE, SetForegroundWindow, ShowWindow};

pub const TITLE: &str = "WhatsApp-rs";
const AUMID: &str = "whatsapp-rs.Messages";

/// Set by `--demo` with `WRS_HEADLESS=<folder>`: automated UI tests without a window. Nothing
/// may then reach the PC (dialogs, sounds, notifications, the browser, the microphone); what
/// would have is written to files in that folder instead, for the test to check.
static TEST_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// The window-less test mode is on.
pub fn headless() -> bool {
    TEST_DIR.get().is_some()
}

/// The window-less test mode's folder, if it's on.
pub fn test_dir() -> Option<&'static std::path::Path> {
    TEST_DIR.get().map(|d| d.as_path())
}

/// Turns the window-less test mode on: settings, chats and caches go to a fresh folder inside
/// `dir`, so the real ones are never read or changed. Call first thing, before other threads.
pub fn start_headless(dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    for sub in ["appdata", "local", "home"] {
        let _ = std::fs::remove_dir_all(dir.join(sub));
        let _ = std::fs::create_dir_all(dir.join(sub));
    }
    for f in ["opened.txt", "copied.txt", "copied.png", "notified.txt", "sounds.txt"] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    // SAFETY: called at the start of main, before any other thread exists
    unsafe {
        std::env::set_var("APPDATA", dir.join("appdata"));
        std::env::set_var("LOCALAPPDATA", dir.join("local"));
        std::env::set_var("USERPROFILE", dir.join("home"));
        std::env::set_var("WRS_MUTE", "1");
        std::env::set_var("WRS_TEST_AUDIO", "1");
        std::env::set_var("WRS_TEST_CAMERA", "1");
    }
    let _ = TEST_DIR.set(dir.to_path_buf());
}

/// In the test mode: adds a line to `<folder>/<file>` and says so (the caller then does nothing).
pub fn test_note(file: &str, line: &str) -> bool {
    let Some(dir) = TEST_DIR.get() else { return false };
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(file)) {
        let _ = writeln!(f, "{line}");
    }
    true
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Picks files with the standard Windows "Open" dialog (blocking; call off the UI thread).
/// Our own top-level window (as an integer, so it can cross threads), or 0.
pub fn own_window() -> usize {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible};
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(h, &mut pid);
            if pid == std::process::id() && IsWindowVisible(h) != 0 {
                *(out as *mut usize) = h as usize;
                return 0;
            }
        }
        1
    }
    let mut found = 0usize;
    unsafe {
        EnumWindows(Some(each), &mut found as *mut usize as LPARAM);
    }
    found
}

/// The Open dialog, owned by `owner` (from [`own_window`]) so it opens on top of the app
/// instead of somewhere behind it.
pub fn pick_files(owner: usize) -> Vec<std::path::PathBuf> {
    open_dialog(
        owner,
        "Send files",
        "All files\0*.*\0Photos\0*.png;*.jpg;*.jpeg;*.webp;*.bmp\0Documents\0*.pdf;*.doc;*.docx;*.xls;*.xlsx;*.ppt;*.pptx;*.txt;*.zip\0\0",
        true,
    )
}

/// Picks photos and videos to send.
pub fn pick_media(owner: usize) -> Vec<std::path::PathBuf> {
    open_dialog(
        owner,
        "Send photos and videos",
        "Photos and videos\0*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif;*.mp4;*.mov;*.m4v;*.webm;*.3gp;*.mkv\0All files\0*.*\0\0",
        true,
    )
}

/// Picks music and other audio to send.
pub fn pick_audio(owner: usize) -> Vec<std::path::PathBuf> {
    open_dialog(owner, "Send audio", "Audio\0*.mp3;*.m4a;*.aac;*.ogg;*.opus;*.amr;*.wav;*.flac;*.wma\0All files\0*.*\0\0", true)
}

/// Picks one picture (for a profile or group photo).
pub fn pick_photo(owner: usize) -> Option<std::path::PathBuf> {
    open_dialog(owner, "Choose a photo", "Photos\0*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif\0All files\0*.*\0\0", false).into_iter().next()
}

/// Picks one sound file for notifications.
pub fn pick_sound(owner: usize) -> Option<std::path::PathBuf> {
    open_dialog(owner, "Notification sound", "Sounds\0*.wav;*.mp3;*.wma;*.m4a\0All files\0*.*\0\0", false).into_iter().next()
}

fn open_dialog(owner: usize, title: &str, filter: &str, multi: bool) -> Vec<std::path::PathBuf> {
    if headless() {
        // the files a test "picks": `WRS_PICK=a.jpg|b.mp4`
        test_note("opened.txt", &format!("dialog: {title}"));
        return std::env::var("WRS_PICK").unwrap_or_default().split('|').filter(|p| !p.is_empty()).map(Into::into).collect();
    }
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let mut buf = vec![0u16; 32768];
    let filter: Vec<u16> = filter.encode_utf16().collect();
    let title = wide(title);
    unsafe {
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = owner as _;
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as u32;
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_NOCHANGEDIR | if multi { OFN_ALLOWMULTISELECT } else { 0 };
        if GetOpenFileNameW(&mut ofn) == 0 {
            return vec![];
        }
    }
    // single file: "C:\dir\file.txt\0"; several: "C:\dir\0a.txt\0b.txt\0\0"
    let parts: Vec<String> = buf.split(|&c| c == 0).take_while(|s| !s.is_empty()).map(String::from_utf16_lossy).collect();
    match parts.len() {
        0 => vec![],
        1 => vec![parts[0].clone().into()],
        _ => {
            let dir = std::path::PathBuf::from(&parts[0]);
            parts[1..].iter().map(|f| dir.join(f)).collect()
        }
    }
}

/// Plays a sound file (WAV, MP3, WMA…) once, in the background, through Windows' MCI.
pub fn play_sound(path: &std::path::Path) {
    use windows_sys::Win32::Media::Multimedia::mciSendStringW;
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if test_note("sounds.txt", &path.display().to_string()) {
        return;
    }
    let alias = format!("wsnd{}", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let path = path.display().to_string().replace('"', "");
    std::thread::spawn(move || {
        let send = |cmd: String| unsafe { mciSendStringW(wide(&cmd).as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut()) };
        if send(format!("open \"{path}\" type mpegvideo alias {alias}")) == 0 {
            send(format!("play {alias} wait"));
            send(format!("close {alias}"));
        }
    });
}

/// Plays the Windows notification sound (for the "Play" button when no custom sound is set).
pub fn play_default_sound() {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC};
    if test_note("sounds.txt", "default") {
        return;
    }
    let name = wide("Notification.Default");
    unsafe {
        PlaySoundW(name.as_ptr(), std::ptr::null_mut(), SND_ALIAS | SND_ASYNC);
    }
}

fn set(key: &str, name: Option<&str>, value: &str) {
    let k = wide(key);
    let n = name.map(wide);
    let v = wide(value);
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            k.as_ptr(),
            n.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
            REG_SZ,
            v.as_ptr() as *const _,
            (v.len() * 2) as u32,
        );
    }
}

/// Registers the notification identity (name + icon) and the `whatsapprs:` link that brings
/// the window back when a notification is clicked.
pub fn register_notifications() {
    if headless() {
        return;
    }
    // Windows caches toast icons by path, so a redesigned icon gets a new file name.
    let dir = crate::store::data_dir();
    let _ = std::fs::remove_file(dir.join("icon.png"));
    let icon = dir.join("icon-v2.png");
    let (rgba, w, h) = crate::icon::rgba(128);
    let png = crate::icon::png(&rgba, w, h);
    if std::fs::read(&icon).ok().as_deref() != Some(&png[..]) {
        let _ = std::fs::write(&icon, png);
    }
    // the arrow on a notification's reply box
    let send = dir.join("send-v1.png");
    let png = crate::icon::png(&send_arrow(32), 32, 32);
    if std::fs::read(&send).ok().as_deref() != Some(&png[..]) {
        let _ = std::fs::write(&send, png);
    }
    let _ = SEND_ICON.set(send.to_string_lossy().replace('\\', "/"));
    let key = format!(r"Software\Classes\AppUserModelId\{AUMID}");
    set(&key, Some("DisplayName"), TITLE);
    set(&key, Some("IconUri"), &icon.to_string_lossy());
    if let Ok(exe) = std::env::current_exe() {
        set(r"Software\Classes\whatsapprs", None, "URL:WhatsApp (Rust)");
        set(r"Software\Classes\whatsapprs", Some("URL Protocol"), "");
        set(r"Software\Classes\whatsapprs\shell\open\command", None, &format!("\"{}\" \"%1\"", exe.display()));
    }
}

/// The reply box's send arrow file (forward slashes, for a `file:///` link).
static SEND_ICON: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// A grey paper-plane arrow pointing right, `n`×`n` RGBA, smoothed by 4×4 samples a pixel.
fn send_arrow(n: u32) -> Vec<u8> {
    let k = n as f32 / 32.0;
    let poly = [(4.0, 5.0), (28.0, 16.0), (4.0, 27.0), (8.5, 16.0)].map(|(x, y)| (x * k, y * k));
    let inside = |x: f32, y: f32| {
        let mut odd = false;
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            if (a.1 > y) != (b.1 > y) && x < a.0 + (y - a.1) * (b.0 - a.0) / (b.1 - a.1) {
                odd = !odd;
            }
        }
        odd
    };
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for py in 0..n {
        for px in 0..n {
            let hits = (0..16).filter(|i| inside(px as f32 + (i % 4) as f32 / 4.0 + 0.125, py as f32 + (i / 4) as f32 / 4.0 + 0.125)).count();
            out.extend_from_slice(&[0x86, 0x96, 0xa0, (hits * 255 / 16) as u8]);
        }
    }
    out
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// The choices in a notification's "Mute for" list: id, label, seconds (-1 = always).
pub const MUTE_TIMES: [(&str, &str, i64); 5] =
    [("15m", "15 minutes", 15 * 60), ("1h", "1 hour", 3600), ("8h", "8 hours", 8 * 3600), ("1w", "1 week", 7 * 86400), ("always", "Always", -1)];

/// Mutes picked in notifications: the chat and an id from `MUTE_TIMES`. The UI thread takes
/// them, woken by `TOAST_WAKE`.
pub static TOAST_MUTES: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
/// Chats whose notification's "Mark as read" button was clicked (taken the same way).
pub static TOAST_READS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// Replies typed in a notification's box: the chat and the text (taken the same way).
pub static TOAST_REPLIES: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
pub static TOAST_WAKE: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> = std::sync::OnceLock::new();

/// The newest notification of each chat. Windows only reports button clicks while these live.
static TOASTS: std::sync::Mutex<std::collections::BTreeMap<String, ToastNotification>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// What a click on a notification's Mute button picked, if that's what was clicked.
fn picked_mute(args: &windows::core::Ref<windows::core::IInspectable>) -> Option<String> {
    use windows::Foundation::IPropertyValue;
    use windows::UI::Notifications::ToastActivatedEventArgs;
    use windows::core::Interface;
    let a = args.as_ref()?.cast::<ToastActivatedEventArgs>().ok()?;
    if a.Arguments().ok()? != "mute" {
        return None;
    }
    let v = a.UserInput().ok()?.Lookup(&HSTRING::from("time")).ok()?;
    Some(v.cast::<IPropertyValue>().ok()?.GetString().ok()?.to_string())
}

/// The text typed in a notification's reply box, if its send button was what was clicked.
fn typed_reply(args: &windows::core::Ref<windows::core::IInspectable>) -> Option<String> {
    use windows::Foundation::IPropertyValue;
    use windows::UI::Notifications::ToastActivatedEventArgs;
    use windows::core::Interface;
    let a = args.as_ref()?.cast::<ToastActivatedEventArgs>().ok()?;
    if a.Arguments().ok()? != "reply" {
        return None;
    }
    let v = a.UserInput().ok()?.Lookup(&HSTRING::from("reply")).ok()?;
    let t = v.cast::<IPropertyValue>().ok()?.GetString().ok()?.to_string();
    let t = t.trim().replace("\r\n", "\n").replace('\r', "\n");
    (!t.is_empty()).then_some(t)
}

/// Whether this notification button (by its `arguments`) was the one clicked.
fn clicked(args: &windows::core::Ref<windows::core::IInspectable>, what: &str) -> bool {
    use windows::UI::Notifications::ToastActivatedEventArgs;
    use windows::core::Interface;
    args.as_ref().and_then(|a| a.cast::<ToastActivatedEventArgs>().ok()).and_then(|a| a.Arguments().ok()).is_some_and(|a| a == what)
}

fn toast_xml(title: &str, body: &str, sound: bool) -> String {
    let mut x = String::new();
    x += r#"<toast activationType="protocol" launch="whatsapprs:open">"#;
    x += r#"<visual><binding template="ToastGeneric">"#;
    x += &format!("<text>{}</text>", esc(title));
    x += &format!("<text>{}</text>", esc(body));
    x += "</binding></visual>";
    // a box to answer right there (its send arrow sits in the box), then mute and read
    x += r#"<actions><input id="reply" type="text" placeHolderContent="Type a reply"/>"#;
    x += r#"<input id="time" type="selection" title="Mute this chat for" defaultInput="1h">"#;
    for (id, label, _) in MUTE_TIMES {
        x += &format!(r#"<selection id="{id}" content="{label}"/>"#);
    }
    x += "</input>";
    let img = SEND_ICON.get().map(|p| format!(r#" imageUri="file:///{}""#, esc(p))).unwrap_or_default();
    x += &format!(r#"<action content="Send" arguments="reply" activationType="foreground" hint-inputId="reply"{img}/>"#);
    x += r#"<action content="Mute" arguments="mute" activationType="foreground"/>"#;
    x += r#"<action content="Mark as read" arguments="read" activationType="foreground"/></actions>"#;
    if !sound {
        x += r#"<audio silent="true"/>"#;
    }
    x + "</toast>"
}

/// Shows a message notification, with a box to reply, a list to mute the chat for a while
/// and a button to mark it read. There is one per chat: a newer one replaces the older one.
pub fn notify(title: &str, body: &str, chat: &str, sound: bool) {
    if test_note("notified.txt", &format!("{title}: {body}")) {
        return;
    }
    let x = toast_xml(title, body, sound);
    let r: windows::core::Result<()> = (|| {
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(x))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        let jid = chat.to_string();
        toast.Activated(&TypedEventHandler::new(move |_, args| {
            let picked = if let Some(time) = picked_mute(&args) {
                TOAST_MUTES.lock().unwrap().push((jid.clone(), time));
                true
            } else if let Some(text) = typed_reply(&args) {
                TOAST_REPLIES.lock().unwrap().push((jid.clone(), text));
                true
            } else if clicked(&args, "read") {
                TOAST_READS.lock().unwrap().push(jid.clone());
                true
            } else {
                false
            };
            if let (true, Some(wake)) = (picked, TOAST_WAKE.get()) {
                wake();
            }
            Ok(())
        }))?;
        let tag: String = chat.chars().filter(|c| c.is_ascii_alphanumeric()).take(60).collect();
        toast.SetTag(&HSTRING::from(tag))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?.Show(&toast)?;
        TOASTS.lock().unwrap().insert(chat.to_string(), toast);
        Ok(())
    })();
    if let Err(e) = r {
        log::warn!("notification: {e}");
    }
}

/// Calls answered (true) or declined in their notification, by call id; taken like the mutes.
pub static TOAST_CALLS: std::sync::Mutex<Vec<(String, bool)>> = std::sync::Mutex::new(Vec::new());

/// A call ringing: a notification that stays up, with Answer and Decline. Silent (the app
/// plays the ringtone itself).
pub fn notify_call(title: &str, body: &str, id: &str) {
    if test_note("notified.txt", &format!("call {title}: {body}")) {
        return;
    }
    let mut x = String::new();
    x += r#"<toast scenario="incomingCall" activationType="protocol" launch="whatsapprs:open">"#;
    x += r#"<visual><binding template="ToastGeneric">"#;
    x += &format!("<text>{}</text><text>{}</text>", esc(title), esc(body));
    x += "</binding></visual><actions>";
    x += r#"<action content="Decline" arguments="decline" activationType="foreground"/>"#;
    x += r#"<action content="Answer" arguments="accept" activationType="foreground"/>"#;
    x += r#"</actions><audio silent="true"/></toast>"#;
    let r: windows::core::Result<()> = (|| {
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(x))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        let call = id.to_string();
        toast.Activated(&TypedEventHandler::new(move |_, args| {
            let answer = if clicked(&args, "accept") {
                Some(true)
            } else if clicked(&args, "decline") {
                Some(false)
            } else {
                None
            };
            if let Some(a) = answer {
                TOAST_CALLS.lock().unwrap().push((call.clone(), a));
                if let Some(wake) = TOAST_WAKE.get() {
                    wake();
                }
            }
            Ok(())
        }))?;
        toast.SetTag(&HSTRING::from("call"))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?.Show(&toast)?;
        TOASTS.lock().unwrap().insert("call".to_string(), toast);
        Ok(())
    })();
    if let Err(e) = r {
        log::warn!("call notification: {e}");
    }
}

/// Takes the ringing call's notification away (answered, declined or over).
pub fn hide_call_notification() {
    if let Some(t) = TOASTS.lock().unwrap().remove("call") {
        if let Ok(n) = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID)) {
            let _ = n.Hide(&t);
        }
    }
}

/// The open window; its title may start with an unread count, "(3) WhatsApp-rs".
fn find_main_window() -> windows_sys::Win32::Foundation::HWND {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowTextW};
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
        let mut buf = [0u16; 256];
        unsafe {
            let n = GetClassNameW(h, buf.as_mut_ptr(), 256);
            if String::from_utf16_lossy(&buf[..n.max(0) as usize]) != "Window Class" {
                return 1;
            }
            let n = GetWindowTextW(h, buf.as_mut_ptr(), 256);
            let t = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            if t == TITLE || (t.starts_with('(') && t.ends_with(&format!(") {TITLE}"))) {
                *(out as *mut HWND) = h;
                return 0;
            }
        }
        1
    }
    let mut found: HWND = std::ptr::null_mut();
    unsafe {
        EnumWindows(Some(each), &mut found as *mut HWND as LPARAM);
    }
    found
}

/// Single-instance guard. Returns false if another copy is already running (and, with
/// `show`, brings its window to the front, even if it was hidden in the background).
pub fn claim_main_instance(show: bool) -> bool {
    unsafe {
        let name = wide("whatsapp-rs-main-window");
        // the handle is deliberately never closed: it lives as long as the process
        let _ = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if GetLastError() == windows_sys::Win32::Foundation::ERROR_ALREADY_EXISTS {
            let h = find_main_window();
            if show && !h.is_null() {
                ShowWindow(h, SW_RESTORE);
                SetForegroundWindow(h);
            }
            return false;
        }
        true
    }
}

/// A file's thumbnail as Explorer shows it (for a video, a frame from it): width, height and
/// top-down BGRA pixels, at least `size` on its longer side when Windows has one that big.
/// Call it on a thread of its own: it sets up a single-threaded COM apartment.
pub fn shell_thumbnail(path: &std::path::Path, size: i32) -> Option<(u32, u32, Vec<u8>)> {
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits, GetObjectW, HGDIOBJ};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_THUMBNAILONLY};
    unsafe {
        let inited = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let r = (|| {
            let p = windows::core::HSTRING::from(path.as_os_str());
            let f: IShellItemImageFactory = SHCreateItemFromParsingName(&p, None).ok()?;
            let bmp = f.GetImage(SIZE { cx: size, cy: size }, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK).ok()?;
            let mut info = BITMAP::default();
            GetObjectW(HGDIOBJ(bmp.0), std::mem::size_of::<BITMAP>() as i32, Some(&mut info as *mut BITMAP as *mut _));
            let (w, h) = (info.bmWidth, info.bmHeight.abs());
            let mut bi = BITMAPINFO::default();
            bi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let mut px = vec![0u8; (w.max(0) * h * 4) as usize];
            let dc = CreateCompatibleDC(None);
            let n = GetDIBits(dc, bmp, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
            let _ = DeleteDC(dc);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            (n > 0 && w > 0 && h > 0).then_some((w as u32, h as u32, px))
        })();
        if inited {
            CoUninitialize();
        }
        r
    }
}

// ------------------------------------------------------------------ running in the background

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Starts the app hidden (`--background`) when you sign in to Windows, or stops doing so.
pub fn set_autostart(on: bool) {
    if headless() {
        return;
    }
    use windows_sys::Win32::System::Registry::RegDeleteKeyValueW;
    if on {
        if let Ok(exe) = std::env::current_exe() {
            set(RUN_KEY, Some(TITLE), &format!("\"{}\" --background", exe.display()));
        }
    } else {
        let (k, n) = (wide(RUN_KEY), wide(TITLE));
        unsafe {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr());
        }
    }
}

/// Set by the tray icon: show the window again / quit the app. The UI thread takes them.
pub static TRAY_SHOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static TRAY_QUIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The tray icon's hidden window (0 = no icon), and what wakes the UI thread.
static TRAY_HWND: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static TRAY_WAKE: std::sync::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>> = std::sync::Mutex::new(None);

const WM_TRAY: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 1;
const CMD_OPEN: usize = 1;
const CMD_QUIT: usize = 2;
const CMD_UNMUTE: usize = 3;
/// The first of `QUIET_TIMES`; the rest follow.
const CMD_QUIET: usize = 10;

/// The tray menu's ways to mute all notifications: label and seconds (-1 = until unmuted).
const QUIET_TIMES: [(&str, i64); 5] =
    [("Mute for 30 minutes", 30 * 60), ("Mute for 1 hour", 3600), ("Mute for 3 hours", 3 * 3600), ("Mute for 8 hours", 8 * 3600), ("Mute until I unmute", -1)];

/// All notifications are muted until then (unix seconds; -1 = until unmuted, 0 = not muted).
/// Set by the tray menu and by `set_quiet`; the UI thread keeps it in the settings.
pub static QUIET_UNTIL: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// Tells the tray icon's window that `QUIET_UNTIL` changed.
const WM_QUIET: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 2;

/// Mutes all notifications until then, or unmutes them (0).
pub fn set_quiet(until: i64) {
    use std::sync::atomic::Ordering;
    QUIET_UNTIL.store(until, Ordering::SeqCst);
    let hwnd = TRAY_HWND.load(Ordering::SeqCst);
    if hwnd > 1 {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(hwnd as _, WM_QUIET, 0, 0);
        }
    }
}

/// "muted" or "muted until 14:30" while all notifications are muted.
pub fn quiet_label() -> Option<String> {
    quiet_text(QUIET_UNTIL.load(std::sync::atomic::Ordering::SeqCst), chrono::Local::now())
}

fn quiet_text(until: i64, now: chrono::DateTime<chrono::Local>) -> Option<String> {
    use chrono::TimeZone;
    if until == -1 {
        return Some("muted".into());
    }
    if until <= now.timestamp() {
        return None;
    }
    let t = chrono::Local.timestamp_opt(until, 0).single()?;
    Some(format!("muted until {}", t.format("%H:%M")))
}

/// The tray icon's tooltip says whether notifications are muted, also once the time is up.
unsafe fn tray_tip(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::UI::Shell::{NIF_TIP, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};
    unsafe {
        let mut d: NOTIFYICONDATAW = std::mem::zeroed();
        d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = hwnd;
        d.uID = 1;
        d.uFlags = NIF_TIP;
        fill_tip(&mut d);
        Shell_NotifyIconW(NIM_MODIFY, &d);
        KillTimer(hwnd, 1);
        let left = QUIET_UNTIL.load(std::sync::atomic::Ordering::SeqCst) - chrono::Local::now().timestamp();
        if left > 0 {
            // at most an hour at a time: the PC may sleep in between
            SetTimer(hwnd, 1, (left.min(3600) as u32 + 1) * 1000, None);
        }
    }
}

fn fill_tip(d: &mut windows_sys::Win32::UI::Shell::NOTIFYICONDATAW) {
    let tip = match quiet_label() {
        Some(q) => format!("{TITLE} ({q})"),
        None => TITLE.to_string(),
    };
    for (i, c) in tip.encode_utf16().take(d.szTip.len() - 1).enumerate() {
        d.szTip[i] = c;
    }
}

/// Shows or removes the notification-area icon. Clicking it opens the window; right-click
/// offers Open, muting all notifications for a while, and Quit. It runs its own little window and message loop on a thread.
pub fn tray(on: bool, wake: std::sync::Arc<dyn Fn() + Send + Sync>) {
    if headless() {
        return;
    }
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    *TRAY_WAKE.lock().unwrap() = Some(wake);
    let hwnd = TRAY_HWND.load(Ordering::SeqCst);
    if on && hwnd == 0 {
        TRAY_HWND.store(1, Ordering::SeqCst); // starting
        let _ = std::thread::Builder::new().name("tray".into()).spawn(tray_thread);
    } else if !on && hwnd > 1 {
        unsafe {
            PostMessageW(hwnd as _, WM_CLOSE, 0, 0);
        }
    }
}

/// Removes the tray icon right away (before the process exits, so no stale icon is left).
pub fn tray_remove() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_CLOSE};
    let hwnd = TRAY_HWND.load(std::sync::atomic::Ordering::SeqCst);
    if hwnd > 1 {
        unsafe {
            SendMessageW(hwnd as _, WM_CLOSE, 0, 0);
        }
    }
}

fn tray_wake() {
    if let Some(w) = TRAY_WAKE.lock().unwrap().as_ref() {
        w();
    }
}

fn tray_icon_data(hwnd: windows_sys::Win32::Foundation::HWND) -> windows_sys::Win32::UI::Shell::NOTIFYICONDATAW {
    use windows_sys::Win32::UI::Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NOTIFYICONDATAW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconFromResourceEx, GetSystemMetrics, LR_DEFAULTCOLOR, SM_CXSMICON};
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
    let (rgba, w, h) = crate::icon::rgba(size as usize);
    let png = crate::icon::png(&rgba, w, h);
    let icon = unsafe { CreateIconFromResourceEx(png.as_ptr(), png.len() as u32, 1, 0x0003_0000, size, size, LR_DEFAULTCOLOR) };
    let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    d.hWnd = hwnd;
    d.uID = 1;
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = WM_TRAY;
    d.hIcon = icon;
    fill_tip(&mut d);
    d
}

static TASKBAR_CREATED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

unsafe extern "system" fn tray_proc(hwnd: windows_sys::Win32::Foundation::HWND, msg: u32, wp: usize, lp: isize) -> isize {
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::Shell::{NIM_ADD, NIM_DELETE, Shell_NotifyIconW};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        if msg == TASKBAR_CREATED.load(Ordering::Relaxed) && msg != 0 {
            // Explorer restarted: put the icon back
            let d = tray_icon_data(hwnd);
            Shell_NotifyIconW(NIM_ADD, &d);
            return 0;
        }
        match msg {
            WM_TRAY => {
                match (lp & 0xffff) as u32 {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        TRAY_SHOW.store(true, Ordering::SeqCst);
                        tray_wake();
                    }
                    WM_RBUTTONUP | WM_CONTEXTMENU => {
                        let menu = CreatePopupMenu();
                        let open = wide("Open WhatsApp-rs");
                        let quit = wide("Quit");
                        AppendMenuW(menu, MF_STRING, CMD_OPEN, open.as_ptr());
                        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                        if let Some(q) = quiet_label() {
                            AppendMenuW(menu, MF_STRING, CMD_UNMUTE, wide(&format!("Unmute notifications ({q})")).as_ptr());
                        }
                        for (i, (label, _)) in QUIET_TIMES.iter().enumerate() {
                            AppendMenuW(menu, MF_STRING, CMD_QUIET + i, wide(label).as_ptr());
                        }
                        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                        AppendMenuW(menu, MF_STRING, CMD_QUIT, quit.as_ptr());
                        SetMenuDefaultItem(menu, CMD_OPEN as u32, 0);
                        let mut pt = POINT { x: 0, y: 0 };
                        GetCursorPos(&mut pt);
                        // needed so the menu closes when you click elsewhere
                        SetForegroundWindow(hwnd);
                        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, std::ptr::null());
                        DestroyMenu(menu);
                        match cmd as usize {
                            CMD_OPEN => TRAY_SHOW.store(true, Ordering::SeqCst),
                            CMD_QUIT => TRAY_QUIT.store(true, Ordering::SeqCst),
                            CMD_UNMUTE => set_quiet(0),
                            c if c >= CMD_QUIET && c - CMD_QUIET < QUIET_TIMES.len() => {
                                let secs = QUIET_TIMES[c - CMD_QUIET].1;
                                set_quiet(if secs < 0 { -1 } else { chrono::Local::now().timestamp() + secs });
                            }
                            _ => {}
                        }
                        tray_wake();
                    }
                    _ => {}
                }
                0
            }
            WM_QUIET | WM_TIMER => {
                tray_tip(hwnd);
                0
            }
            WM_CLOSE => {
                let d = tray_icon_data(hwnd);
                Shell_NotifyIconW(NIM_DELETE, &d);
                DestroyIcon(d.hIcon);
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                TRAY_HWND.store(0, Ordering::SeqCst);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn tray_thread() {
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{NIM_ADD, Shell_NotifyIconW};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        let class = wide("whatsapp-rs-tray");
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(tray_proc);
        wc.hInstance = inst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let tc = wide("TaskbarCreated");
        TASKBAR_CREATED.store(RegisterWindowMessageW(tc.as_ptr()), Ordering::Relaxed);
        let hwnd = CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), inst, std::ptr::null());
        if hwnd.is_null() {
            TRAY_HWND.store(0, Ordering::SeqCst);
            return;
        }
        TRAY_HWND.store(hwnd as usize, Ordering::SeqCst);
        let d = tray_icon_data(hwnd);
        Shell_NotifyIconW(NIM_ADD, &d);
        tray_tip(hwnd);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_time_shows_until_it_is_over() {
        use chrono::TimeZone;
        let now = chrono::Local.with_ymd_and_hms(2026, 1, 5, 23, 45, 0).unwrap();
        assert_eq!(quiet_text(0, now), None);
        assert_eq!(quiet_text(now.timestamp(), now), None);
        assert_eq!(quiet_text(now.timestamp() + 1800, now).as_deref(), Some("muted until 00:15"));
        assert_eq!(quiet_text(-1, now).as_deref(), Some("muted"));
    }

    #[test]
    fn toast_is_valid_xml() {
        let doc = XmlDocument::new().unwrap();
        doc.LoadXml(&HSTRING::from(toast_xml("A & B <x>", "it's \"fine\"", false))).unwrap();
        assert_eq!(doc.GetElementsByTagName(&HSTRING::from("selection")).unwrap().Length().unwrap(), 5);
        // Send (beside the reply box), Mute and Mark as read
        assert_eq!(doc.GetElementsByTagName(&HSTRING::from("action")).unwrap().Length().unwrap(), 3);
        assert_eq!(doc.GetElementsByTagName(&HSTRING::from("input")).unwrap().Length().unwrap(), 2);
    }

    #[test]
    fn send_arrow_is_drawn() {
        let px = super::send_arrow(32);
        assert_eq!(px.len(), 32 * 32 * 4);
        let alpha = |x: usize, y: usize| px[(y * 32 + x) * 4 + 3];
        // solid in the middle of the arrow, clear outside it and in its notch
        assert_eq!(alpha(14, 16), 255);
        assert_eq!(alpha(30, 4), 0);
        assert_eq!(alpha(5, 16), 0);
    }
}
