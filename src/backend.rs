//! Minimal native runner: winit window + egui-winit input + CPU rendering via softbuffer (GDI).
//! Replaces eframe so that no OpenGL/Direct3D driver gets loaded into the process.

use crate::raster::{self, Target, Textures};
use egui::{ViewportBuilder, ViewportId};
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};

pub trait App {
    /// Non-UI work (draining channels, timers). Called before every `ui`.
    fn logic(&mut self, ctx: &egui::Context);
    fn ui(&mut self, ui: &mut egui::Ui);
    fn on_exit(&mut self) {}
    /// The window was closed but the app keeps running in the background.
    fn on_hide(&mut self) {}
}

enum UserEvent {
    Repaint(Duration),
}

struct Gfx {
    window: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    state: egui_winit::State,
    info: egui::ViewportInfo,
}

struct Runner<A: App, F: FnOnce(&egui::Context) -> A> {
    ctx: egui::Context,
    builder: ViewportBuilder,
    make: Option<F>,
    app: Option<A>,
    gfx: Option<Gfx>,
    textures: Textures,
    next_repaint: Option<Instant>,
    clear_color: u32,
    /// The window is hidden (running in the background): frames still run, so messages are
    /// handled and notifications shown, but nothing is drawn.
    hidden: bool,
}

/// Set when Ctrl+V is pressed; the app takes it to paste things egui doesn't (copied files).
pub static PASTE_KEY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static CTRL_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// "Background notifications" is on: closing the window hides it instead of quitting.
pub static KEEP_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How often frames run while hidden and something asks for constant repaints (animations).
const HIDDEN_TICK: Duration = Duration::from_millis(500);

/// `hidden`: start with the window hidden (started with Windows, in the background).
pub fn run<A: App, F: FnOnce(&egui::Context) -> A>(builder: ViewportBuilder, hidden: bool, make: F) -> Result<(), String> {
    let builder = test_placement(builder).with_visible(!hidden);
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .map_err(|e| e.to_string())?;
    let ctx = egui::Context::default();
    let proxy: EventLoopProxy<UserEvent> = event_loop.create_proxy();
    ctx.set_request_repaint_callback(move |info| {
        let _ = proxy.send_event(UserEvent::Repaint(info.delay));
    });
    // egui's own fades are off: motion.rs moves popups, menus and dialogs in and out, and the
    // app animates its own hovers (this also avoids a burst of frames on every mouse move).
    ctx.all_styles_mut(|s| s.animation_time = 0.0);
    // Draw circles as real geometry instead of sampling pre-rasterized discs from the atlas.
    ctx.tessellation_options_mut(|o| o.prerasterized_discs = false);
    let mut runner = Runner {
        ctx,
        builder,
        make: Some(make),
        app: None,
        gfx: None,
        textures: Textures::default(),
        next_repaint: None,
        clear_color: 0,
        hidden,
    };
    event_loop.run_app(&mut runner).map_err(|e| e.to_string())
}

impl<A: App, F: FnOnce(&egui::Context) -> A> Runner<A, F> {
    /// Runs a frame: drawn when the window is visible, just the app's logic when hidden.
    fn wake(&mut self) {
        if self.hidden {
            self.paint();
        } else if let Some(g) = &self.gfx {
            g.window.request_redraw();
        }
    }

    fn schedule(&mut self, delay: Duration) {
        let t = Instant::now() + delay;
        self.next_repaint = Some(self.next_repaint.map_or(t, |n| n.min(t)));
    }

    /// Something else showed the window (another launch, a notification click): draw again.
    fn check_shown(&mut self) {
        let Some(g) = &self.gfx else { return };
        if self.hidden && g.window.is_visible() == Some(true) {
            self.hidden = false;
            g.window.set_visible(true); // keeps winit's idea of the window in step
            g.window.request_redraw();
        }
    }

    /// Takes the tray icon's Open / Quit.
    fn tray_commands(&mut self, el: &ActiveEventLoop) {
        use std::sync::atomic::Ordering;
        if crate::sys::TRAY_QUIT.swap(false, Ordering::SeqCst) {
            self.quit(el);
            return;
        }
        if crate::sys::TRAY_SHOW.swap(false, Ordering::SeqCst) {
            if let Some(g) = &self.gfx {
                self.hidden = false;
                g.window.set_visible(true);
                g.window.set_minimized(false);
                g.window.focus_window();
                g.window.request_redraw();
            }
        }
    }

    fn quit(&mut self, el: &ActiveEventLoop) {
        if let Some(app) = self.app.as_mut() {
            app.on_exit();
        }
        crate::sys::tray_remove();
        el.exit();
    }

    fn paint(&mut self) {
        let (Some(gfx), Some(app)) = (self.gfx.as_mut(), self.app.as_mut()) else { return };
        let window = gfx.window.clone();
        egui_winit::update_viewport_info(&mut gfx.info, &self.ctx, &window, false);
        let mut raw = gfx.state.take_egui_input(&window);
        raw.viewports.insert(ViewportId::ROOT, gfx.info.clone());

        let mut full = self.ctx.run_ui(raw, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
            // menus, popups and dialogs ease in and out
            crate::motion::end_frame(ui.ctx());
        });

        gfx.state.handle_platform_output(&window, full.platform_output);
        let mut repaint_delay = Duration::MAX;
        for (id, out) in full.viewport_output {
            if id != ViewportId::ROOT {
                continue;
            }
            let mut actions = vec![];
            egui_winit::process_viewport_commands(&self.ctx, &mut gfx.info, out.commands, &window, &mut actions);
            repaint_delay = out.repaint_delay;
        }

        for (id, deltas) in &full.textures_delta.set {
            for delta in deltas {
                self.textures.set(*id, delta);
            }
        }

        let t0 = Instant::now();
        let size = window.inner_size();
        let hidden = self.hidden;
        if hidden {
            drop(full.shapes);
        } else if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
            let prims = self.ctx.tessellate(full.shapes, full.pixels_per_point);
            if gfx.surface.resize(w, h).is_ok() {
                if let Ok(mut buf) = gfx.surface.buffer_mut() {
                    let mut target = Target { buf: &mut buf, w: size.width as usize, h: size.height as usize };
                    raster::clear(&mut target, self.clear_color);
                    raster::paint(&mut target, &self.textures, &prims, full.pixels_per_point);
                    let _ = buf.present();
                }
            }
        }

        if std::env::var_os("WA_TRACE").is_some() {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(crate::store::data_dir().join("trace.log")) {
                let _ = writeln!(f, "{}x{} raster+present {:?}", size.width, size.height, t0.elapsed());
            }
        }
        for id in &full.textures_delta.free {
            self.textures.free(*id);
        }
        full.textures_delta.clear();

        if hidden {
            if repaint_delay < Duration::from_secs(3600 * 24) {
                self.schedule(repaint_delay.max(HIDDEN_TICK));
            }
        } else if repaint_delay.is_zero() {
            // Animating: wait for the compositor's next frame, so animations step once per
            // screen refresh (smooth, and no frames drawn that would never be shown).
            #[cfg(windows)]
            unsafe {
                windows_sys::Win32::Graphics::Dwm::DwmFlush();
            }
            window.request_redraw();
        } else if repaint_delay < Duration::from_secs(3600 * 24) {
            self.schedule(repaint_delay);
        }
    }
}

impl<A: App, F: FnOnce(&egui::Context) -> A> ApplicationHandler<UserEvent> for Runner<A, F> {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        let window = match egui_winit::create_window(&self.ctx, el, &self.builder) {
            Ok(w) => Rc::new(w),
            Err(e) => {
                eprintln!("failed to create window: {e}");
                el.exit();
                return;
            }
        };
        let context = softbuffer::Context::new(window.clone()).expect("softbuffer context");
        let surface = softbuffer::Surface::new(&context, window.clone()).expect("softbuffer surface");
        let state = egui_winit::State::new(
            self.ctx.clone(),
            ViewportId::ROOT,
            el,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(8192),
        );
        let mut info = egui::ViewportInfo::default();
        egui_winit::update_viewport_info(&mut info, &self.ctx, &window, true);
        if let Some(make) = self.make.take() {
            self.app = Some(make(&self.ctx));
        }
        let hidden = self.hidden;
        if !hidden {
            window.request_redraw();
        }
        self.gfx = Some(Gfx { window, surface, state, info });
        if hidden {
            self.paint(); // first frame: connects and starts listening for messages
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        self.check_shown();
        let hidden = self.hidden;
        let Some(gfx) = self.gfx.as_mut() else { return };
        match &event {
            WindowEvent::RedrawRequested => {
                if !hidden {
                    self.paint();
                }
                return;
            }
            WindowEvent::CloseRequested => {
                if KEEP_RUNNING.load(std::sync::atomic::Ordering::SeqCst) {
                    gfx.window.set_visible(false);
                    self.hidden = true;
                    if let Some(app) = self.app.as_mut() {
                        app.on_hide();
                    }
                    // one more frame so the app notices it lost focus (and goes offline)
                    self.paint();
                } else {
                    self.quit(el);
                }
                return;
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                gfx.window.request_redraw();
            }
            _ => {}
        }
        if let WindowEvent::ModifiersChanged(m) = &event {
            let s = m.state();
            CTRL_ONLY.store(s.control_key() && !s.shift_key() && !s.alt_key() && !s.super_key(), std::sync::atomic::Ordering::Relaxed);
        }
        if let WindowEvent::KeyboardInput { event: k, .. } = &event {
            use winit::keyboard::{KeyCode, PhysicalKey};
            if k.state.is_pressed() && k.physical_key == PhysicalKey::Code(KeyCode::KeyV) && CTRL_ONLY.load(std::sync::atomic::Ordering::Relaxed) {
                PASTE_KEY.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let resp = gfx.state.on_window_event(&gfx.window, &event);
        if resp.repaint {
            gfx.window.request_redraw();
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, event: UserEvent) {
        let UserEvent::Repaint(delay) = event;
        if self.gfx.is_none() {
            return;
        }
        self.tray_commands(el);
        self.check_shown();
        if delay.is_zero() && !self.hidden {
            self.wake();
        } else if delay < Duration::from_secs(3600 * 24) {
            // while hidden, a burst of wake-ups (messages arriving) becomes one frame
            self.schedule(if self.hidden { delay.max(Duration::from_millis(50)) } else { delay });
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        match self.next_repaint {
            Some(t) if Instant::now() >= t => {
                self.next_repaint = None;
                self.wake();
                match self.next_repaint {
                    Some(t) => el.set_control_flow(ControlFlow::WaitUntil(t)),
                    None => el.set_control_flow(ControlFlow::Wait),
                }
            }
            Some(t) => el.set_control_flow(ControlFlow::WaitUntil(t)),
            None => el.set_control_flow(ControlFlow::Wait),
        }
    }
}

/// For automated testing only: `UI_TEST_POS=x,y` opens the window at that screen point
/// (e.g. on a second monitor) without taking focus, so tests don't get in the way.
fn test_placement(builder: ViewportBuilder) -> ViewportBuilder {
    let Ok(v) = std::env::var("UI_TEST_POS") else { return builder };
    let mut it = v.split(',').filter_map(|n| n.trim().parse::<f32>().ok());
    let builder = match (it.next(), it.next()) {
        (Some(x), Some(y)) => builder.with_position(egui::pos2(x, y)).with_active(false),
        _ => builder,
    };
    // `UI_TEST_SIZE=w,h` fits the window on a small (e.g. portrait) monitor
    let Ok(v) = std::env::var("UI_TEST_SIZE") else { return builder };
    let mut it = v.split(',').filter_map(|n| n.trim().parse::<f32>().ok());
    match (it.next(), it.next()) {
        (Some(w), Some(h)) => builder.with_inner_size([w, h]),
        _ => builder,
    }
}

/// For automated tests: the app with no window at all (`--demo` with `WRS_HEADLESS=<folder>`,
/// see main.rs). Runs `WRS_SCRIPT` (steps below; `@file` reads them from a file) at
/// `UI_TEST_SIZE` (1200,800). `s:name` saves `<folder>/name.png`; text copied or links opened
/// go to `copied.txt` / `opened.txt` in the folder.
pub fn headless<A: App>(make: impl FnOnce(&egui::Context) -> A, dir: &std::path::Path) {
    let ctx = egui::Context::default();
    ctx.all_styles_mut(|s| s.animation_time = 0.0);
    ctx.tessellation_options_mut(|o| o.prerasterized_discs = false);
    let size = std::env::var("UI_TEST_SIZE").ok().and_then(|v| {
        let mut it = v.split(',').filter_map(|n| n.trim().parse::<f32>().ok());
        Some((it.next()?, it.next()?))
    });
    let (w, h) = size.unwrap_or((1200.0, 800.0));
    let mut app = make(&ctx);
    let mut script = Script::from_env();
    let mut textures = Textures::default();
    let start = Instant::now();
    while !script.quit && start.elapsed().as_secs() < 900 {
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h))),
            time: Some(start.elapsed().as_secs_f64()),
            // `WRS_UNFOCUSED=1`: as if another window had the focus (for notifications)
            focused: std::env::var_os("WRS_UNFOCUSED").is_none(),
            ..Default::default()
        };
        script.feed(&mut raw.events);
        raw.dropped_files = script.drop.drain(..).map(|p| std::sync::Arc::new(TestDrop(p)) as std::sync::Arc<dyn egui::DroppedFile + Send + Sync>).collect();
        let mut full = ctx.run_ui(raw, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
            crate::motion::end_frame(ui.ctx());
        });
        for cmd in &full.platform_output.commands {
            match cmd {
                egui::OutputCommand::CopyText(t) => {
                    crate::sys::test_note("copied.txt", t);
                }
                egui::OutputCommand::OpenUrl(u) => {
                    crate::sys::test_note("opened.txt", &u.url);
                }
                _ => {}
            }
        }
        for (id, deltas) in &full.textures_delta.set {
            deltas.iter().for_each(|d| textures.set(*id, d));
        }
        if let Some(name) = script.shot.take() {
            let ppp = full.pixels_per_point;
            let prims = ctx.tessellate(std::mem::take(&mut full.shapes), ppp);
            let (wi, hi) = ((w * ppp) as usize, (h * ppp) as usize);
            let mut buf = vec![0u32; wi * hi];
            let mut target = Target { buf: &mut buf, w: wi, h: hi };
            raster::paint(&mut target, &textures, &prims, ppp);
            let img = image::RgbImage::from_fn(wi as u32, hi as u32, |x, y| {
                let p = buf[y as usize * wi + x as usize];
                image::Rgb([(p >> 16) as u8, (p >> 8) as u8, p as u8])
            });
            if let Err(e) = img.save(dir.join(format!("{name}.png"))) {
                eprintln!("{name}: {e}");
            }
        }
        for id in &full.textures_delta.free {
            textures.free(*id);
        }
        full.textures_delta.clear();
        std::thread::sleep(Duration::from_millis(16));
    }
    app.on_exit();
}

/// A file a test drops on the window (`f:path`).
#[derive(Debug)]
struct TestDrop(std::path::PathBuf);

impl egui::DroppedFile for TestDrop {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

/// A test's steps, `seconds:step` separated by `;` (or lines in a file). Steps: `c:x,y` click,
/// `r:x,y` right click, `2:x,y` double click, `m:x,y` move, `w:dy` wheel (points), `d:x,y` /
/// `u:x,y` press / let go (drags), `k:Key` or `k:ctrl+shift+Key` key press, `t:text` typing,
/// `p:text` paste, `f:path` a file dropped on the window, `s:name` picture, `q` quit. Times
/// count from the start.
#[derive(Default)]
struct Script {
    steps: std::collections::VecDeque<(f64, String)>,
    start: Option<Instant>,
    release: Vec<egui::Event>,
    drop: Vec<std::path::PathBuf>,
    shot: Option<String>,
    quit: bool,
}

impl Script {
    fn from_env() -> Script {
        let v = std::env::var("WRS_SCRIPT").unwrap_or_default();
        let v = match v.strip_prefix('@') {
            Some(path) => std::fs::read_to_string(path).unwrap_or_default(),
            None => v,
        };
        let steps = v
            .split([';', '\n'])
            .filter_map(|s| {
                let (t, step) = s.trim().split_once(':')?;
                Some((t.trim().parse::<f64>().ok()?, step.trim_end_matches('\r').to_string()))
            })
            .collect();
        Script { steps, start: Some(Instant::now()), ..Default::default() }
    }

    fn feed(&mut self, ev: &mut Vec<egui::Event>) {
        use egui::{Event, Modifiers, PointerButton, pos2};
        if !self.release.is_empty() {
            ev.append(&mut self.release);
            return;
        }
        let now = self.start.map_or(0.0, |s| s.elapsed().as_secs_f64());
        let Some((t, _)) = self.steps.front() else {
            self.quit = true;
            return;
        };
        if *t > now {
            return;
        }
        let (_, step) = self.steps.pop_front().unwrap();
        let (kind, arg) = step.split_once(':').unwrap_or((step.as_str(), ""));
        let xy = || {
            let mut it = arg.split(',').filter_map(|n| n.trim().parse::<f32>().ok());
            pos2(it.next().unwrap_or(0.0), it.next().unwrap_or(0.0))
        };
        let button = |pos, button, pressed| Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE };
        match kind {
            "c" | "r" | "2" => {
                let p = xy();
                let b = if kind == "r" { PointerButton::Secondary } else { PointerButton::Primary };
                ev.push(Event::PointerMoved(p));
                ev.push(button(p, b, true));
                if kind == "2" {
                    ev.push(button(p, b, false));
                    ev.push(button(p, b, true));
                }
                self.release.push(button(p, b, false));
            }
            "m" => ev.push(Event::PointerMoved(xy())),
            "d" | "u" => {
                let p = xy();
                ev.push(Event::PointerMoved(p));
                ev.push(button(p, PointerButton::Primary, kind == "d"));
            }
            "w" => ev.push(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, arg.parse().unwrap_or(0.0)),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            }),
            "k" => {
                let (mut mods, mut name) = (Modifiers::NONE, arg);
                while let Some((m, rest)) = name.split_once('+').filter(|x| !x.1.is_empty()) {
                    match m {
                        "ctrl" => (mods.ctrl, mods.command) = (true, true),
                        "shift" => mods.shift = true,
                        "alt" => mods.alt = true,
                        _ => break,
                    }
                    name = rest;
                }
                if mods.command && !mods.shift {
                    match name {
                        "C" => ev.push(Event::Copy),
                        "X" => ev.push(Event::Cut),
                        _ => {}
                    }
                }
                match egui::Key::from_name(name) {
                    Some(key) => {
                        ev.push(Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: mods });
                        self.release.push(Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers: mods });
                    }
                    None => eprintln!("no such key: {name}"),
                }
            }
            "t" => ev.push(Event::Text(arg.to_string())),
            "p" => ev.push(Event::Paste(arg.replace("\\n", "\n"))),
            "f" => self.drop.push(std::path::PathBuf::from(arg)),
            "s" => self.shot = Some(arg.to_string()),
            "q" => self.quit = true,
            _ => eprintln!("unknown step: {step}"),
        }
    }
}
