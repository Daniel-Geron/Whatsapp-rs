//! Small Windows bits: file picker, notifications ("toasts"), single instance.

use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::core::HSTRING;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_RESTORE, SetForegroundWindow, ShowWindow};

pub const TITLE: &str = "WhatsApp-rs";
const AUMID: &str = "whatsapp-rs.Messages";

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

/// Picks one sound file for notifications.
pub fn pick_sound(owner: usize) -> Option<std::path::PathBuf> {
    open_dialog(owner, "Notification sound", "Sounds\0*.wav;*.mp3;*.wma;*.m4a\0All files\0*.*\0\0", false).into_iter().next()
}

fn open_dialog(owner: usize, title: &str, filter: &str, multi: bool) -> Vec<std::path::PathBuf> {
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
    // Windows caches toast icons by path, so a redesigned icon gets a new file name.
    let dir = crate::store::data_dir();
    let _ = std::fs::remove_file(dir.join("icon.png"));
    let icon = dir.join("icon-v2.png");
    let (rgba, w, h) = crate::icon::rgba(128);
    let png = crate::icon::png(&rgba, w, h);
    if std::fs::read(&icon).ok().as_deref() != Some(&png[..]) {
        let _ = std::fs::write(&icon, png);
    }
    let key = format!(r"Software\Classes\AppUserModelId\{AUMID}");
    set(&key, Some("DisplayName"), TITLE);
    set(&key, Some("IconUri"), &icon.to_string_lossy());
    if let Ok(exe) = std::env::current_exe() {
        set(r"Software\Classes\whatsapprs", None, "URL:WhatsApp (Rust)");
        set(r"Software\Classes\whatsapprs", Some("URL Protocol"), "");
        set(r"Software\Classes\whatsapprs\shell\open\command", None, &format!("\"{}\" \"%1\"", exe.display()));
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// Shows a message notification. `tag` groups notifications per chat (a newer one replaces
/// the older one from the same chat).
pub fn notify(title: &str, body: &str, tag: &str, sound: bool) {
    let mut x = String::new();
    x += r#"<toast activationType="protocol" launch="whatsapprs:open">"#;
    x += r#"<visual><binding template="ToastGeneric">"#;
    x += &format!("<text>{}</text>", esc(title));
    x += &format!("<text>{}</text>", esc(body));
    x += "</binding></visual>";
    if !sound {
        x += r#"<audio silent="true"/>"#;
    }
    x += "</toast>";
    let r: windows::core::Result<()> = (|| {
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(x))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        let tag: String = tag.chars().filter(|c| c.is_ascii_alphanumeric()).take(60).collect();
        toast.SetTag(&HSTRING::from(tag))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?.Show(&toast)
    })();
    let _ = r;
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

/// Shows or removes the notification-area icon. Clicking it opens the window; right-click
/// offers Open and Quit. It runs its own little window and message loop on a thread.
pub fn tray(on: bool, wake: std::sync::Arc<dyn Fn() + Send + Sync>) {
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
    for (i, c) in TITLE.encode_utf16().take(d.szTip.len() - 1).enumerate() {
        d.szTip[i] = c;
    }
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
                            _ => {}
                        }
                        tray_wake();
                    }
                    _ => {}
                }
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
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
