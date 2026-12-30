//! The rail on the far left (Chats, Calls, Status … Settings, your photo) and the panels it
//! opens besides the chat list: Calls, Settings with its pages, and your profile.

use super::*;
use crate::store::{CallRec, CallResult};

/// Width of the rail.
pub(super) const RAIL_W: f32 = 64.0;

/// What the rail shows next to it.
#[derive(PartialEq, Eq, Clone, Copy, Hash, Debug)]
pub(super) enum Tab {
    Chats,
    Calls,
    Status,
    Settings,
    Profile,
}

/// A page of Settings (slides in over it).
#[derive(PartialEq, Eq, Clone, Copy, Hash, Debug)]
pub(super) enum Page {
    Notifications,
    Chats,
    Privacy,
    Blocked,
    Help,
}

impl Page {
    pub(super) fn title(self) -> &'static str {
        match self {
            Page::Notifications => "Notifications",
            Page::Chats => "Chats",
            Page::Privacy => "Privacy",
            Page::Blocked => "Blocked contacts",
            Page::Help => "Help",
        }
    }
}

/// "Everyone", "My contacts"… for a privacy value.
fn privacy_label(v: &str) -> &'static str {
    match v {
        "all" => "Everyone",
        "contacts" => "My contacts",
        "contact_blacklist" => "My contacts except…",
        "none" => "Nobody",
        "match_last_seen" => "Same as last seen",
        _ => "–",
    }
}

/// A menu item with an icon in front, like WhatsApp's menus.
pub(super) fn mi(ui: &mut Ui, ic: &str, text: &str) -> egui::Response {
    mi_col(ui, ic, text, None)
}

/// The text of a menu item with an icon (for submenu buttons).
pub(super) fn mi_job(ui: &Ui, ic: &str, text: &str) -> egui::text::LayoutJob {
    let pal = theme::pal(ui.visuals().dark_mode);
    item_job(ui, ic, 15.0, pal.dim, text, pal.text)
}

/// An icon, then text (a name in Hebrew is put in reading order, see `bidi`).
fn item_job(ui: &Ui, ic: &str, ic_size: f32, ic_col: Color32, text: &str, col: Color32) -> egui::text::LayoutJob {
    let f = |size: f32, color: Color32| egui::TextFormat { font_id: font(size), color, valign: egui::Align::Center, ..Default::default() };
    let mut job = egui::text::LayoutJob::default();
    job.append(ic, 0.0, f(ic_size, ic_col));
    if !bidi::has_rtl(text) {
        job.append(text, 14.0, f(14.5, col));
        return job;
    }
    let t = bidi::job(ui.painter(), text, f(14.5, col), 320.0, 1);
    let off = job.text.len();
    job.text.push_str(&t.text);
    for (i, mut sec) in t.sections.into_iter().enumerate() {
        sec.byte_range = sec.byte_range.start + off..sec.byte_range.end + off;
        if i == 0 {
            sec.leading_space = 14.0;
        }
        job.sections.push(sec);
    }
    job
}

pub(super) fn mi_col(ui: &mut Ui, ic: &str, text: &str, col: Option<Color32>) -> egui::Response {
    let pal = theme::pal(ui.visuals().dark_mode);
    let job = item_job(ui, ic, 15.0, col.unwrap_or(pal.dim), text, col.unwrap_or(pal.text));
    ui.add(egui::Button::new(job).min_size(vec2(200.0, 34.0)))
}

/// A choice in a menu, with a WhatsApp-style round button (a ring, filled when chosen).
pub(super) fn radio(ui: &mut Ui, on: bool, text: impl AsRef<str>) -> egui::Response {
    let pal = theme::pal(ui.visuals().dark_mode);
    let mut job = egui::text::LayoutJob::default();
    job.append(text.as_ref(), 26.0, egui::TextFormat { font_id: font(14.5), color: pal.text, valign: egui::Align::Center, ..Default::default() });
    let resp = ui.add(egui::Button::new(job).min_size(vec2(200.0, 34.0)));
    let c = pos2(resp.rect.left() + 18.0, resp.rect.center().y);
    let t = ease(ui.ctx().animate_bool_with_time(resp.id.with("on"), on, anim_secs(0.12)));
    ui.painter().circle_stroke(c, 8.0, Stroke::new(2.0, lerp_col(pal.dim, pal.accent, t)));
    if t > 0.0 {
        ui.painter().circle_filled(c, 4.5 * t, pal.accent);
    }
    resp
}

/// A menu item with a coloured icon (the attach menu).
pub(super) fn mi_tint(ui: &mut Ui, ic: &str, tint: Color32, text: &str) -> egui::Response {
    let pal = theme::pal(ui.visuals().dark_mode);
    let job = item_job(ui, ic, 18.0, tint, text, pal.text);
    ui.add(egui::Button::new(job).min_size(vec2(200.0, 40.0)))
}

/// The small diagonal arrow of a call: ↗ for one you made, ↙ for one you got.
pub(super) fn call_arrow(p: &egui::Painter, c: egui::Pos2, out: bool, col: Color32) {
    let (a, b) = (c + vec2(-4.5, 4.5), c + vec2(4.5, -4.5));
    let (tail, tip) = if out { (a, b) } else { (b, a) };
    let st = Stroke::new(1.8, col);
    p.line_segment([tail, tip], st);
    let back = (tail - tip).normalized() * 5.5;
    let side = vec2(-back.y, back.x);
    p.line_segment([tip, tip + (back + side) * 0.7071], st);
    p.line_segment([tip, tip + (back - side) * 0.7071], st);
}

/// WhatsApp's "forwarded" arrow, its left edge at `l` and centred on `cy`: an arrowhead
/// pointing right with a tail curving down to the left, and a second arrowhead for
/// "forwarded many times".
pub(super) fn forward_arrow(p: &egui::Painter, l: f32, cy: f32, many: bool, col: Color32) {
    let head = |x: f32| {
        let pts = vec![pos2(x + 5.0, cy - 1.5), pos2(x, cy - 6.0), pos2(x, cy + 3.0)];
        p.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
    };
    let tail = [pos2(l + 8.0, cy - 1.5), pos2(l + 1.5, cy - 1.5), pos2(l + 1.5, cy + 5.0)];
    p.add(egui::epaint::QuadraticBezierShape::from_points_stroke(tail, false, Color32::TRANSPARENT, Stroke::new(1.9, col)));
    head(l + 7.5);
    if many {
        head(l + 13.0);
    }
}

/// Lays `add` out `left` points in from the left, `w` wide (wrapped text keeps the indent).
pub(super) fn indented(ui: &mut Ui, left: f32, w: f32, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.add_space(left);
        ui.vertical(|ui| {
            ui.set_width(w.max(40.0));
            add(ui);
        });
    });
}

/// An on/off switch.
pub(super) fn switch(ui: &Ui, r: Rect, on: bool, id: Id, pal: Pal) {
    let t = ease(ui.ctx().animate_bool_with_time(id, on, anim_secs(0.14)));
    let track = Rect::from_center_size(r.center(), vec2(38.0, 22.0));
    let off_col = if pal.dark { theme::hex(0x37404a) } else { theme::hex(0xc4c9cc) };
    let col = lerp_col(off_col, pal.accent, t);
    ui.painter().rect_filled(track, 11.0, col);
    let x = egui::lerp(track.left() + 11.0..=track.right() - 11.0, t);
    ui.painter().circle_filled(pos2(x, track.center().y), 8.0, Color32::WHITE);
}

fn lerp_col(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// A row of Settings: icon, title, a line under it; the whole row is clickable.
fn settings_row(ui: &mut Ui, pal: Pal, ic: &str, title: &str, sub: &str, col: Color32) -> egui::Response {
    let h = if sub.is_empty() { 56.0 } else { 70.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    let inner = r.shrink2(vec2(8.0, 2.0));
    hover_rect(ui, &resp, inner, 8.0, pal.hover);
    let ic_col = if col == pal.text { pal.dim } else { col };
    ui.painter().text(pos2(r.left() + 38.0, r.center().y), Align2::CENTER_CENTER, ic, font(19.0), ic_col);
    let x = r.left() + 76.0;
    let w = (r.right() - 20.0 - x).max(20.0);
    let p = ui.painter();
    if sub.is_empty() {
        let g = bidi::galley(p, title, font(16.0), col, w, 1);
        let y = r.center().y - g.size().y / 2.0;
        put(p, g, x, y, col);
    } else {
        put(p, bidi::galley(p, title, font(16.0), col, w, 1), x, r.top() + 13.0, col);
        put(p, bidi::galley(p, sub, font(13.5), pal.dim, w, 1), x, r.top() + 38.0, pal.dim);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A row with a switch on the right; flips `on` when clicked. True when it changed.
fn switch_row(ui: &mut Ui, pal: Pal, title: &str, sub: &str, on: &mut bool) -> bool {
    let sub_lines = if sub.is_empty() { 0.0 } else { 1.0 + (sub.len() as f32 / 52.0).floor() };
    let h = 40.0 + sub_lines * 19.0;
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    let inner = r.shrink2(vec2(8.0, 2.0));
    hover_rect(ui, &resp, inner, 8.0, pal.hover);
    let x = r.left() + 28.0;
    let w = (r.right() - 90.0 - x).max(20.0);
    let p = ui.painter();
    put(p, bidi::galley(p, title, font(15.5), pal.text, w, 1), x, r.top() + 10.0, pal.text);
    if !sub.is_empty() {
        put(p, bidi::galley(p, sub, font(13.0), pal.dim, w, 4), x, r.top() + 33.0, pal.dim);
    }
    switch(ui, Rect::from_center_size(pos2(r.right() - 48.0, r.top() + 20.0), vec2(40.0, 24.0)), *on, resp.id.with("sw"), pal);
    let clicked = resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
    if clicked {
        *on = !*on;
    }
    clicked
}

/// A green section title inside a Settings page.
fn section_title(ui: &mut Ui, pal: Pal, t: &str) {
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.add_space(28.0);
        ui.label(egui::RichText::new(t).font(font(14.0)).color(pal.accent));
    });
    ui.add_space(4.0);
}

/// A row that shows a choice (title, current value under it) and opens a menu of choices.
fn choice_row(ui: &mut Ui, pal: Pal, title: &str, value: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::click());
    let inner = r.shrink2(vec2(8.0, 2.0));
    hover_rect(ui, &resp, inner, 8.0, pal.hover);
    let p = ui.painter();
    p.text(pos2(r.left() + 28.0, r.top() + 20.0), Align2::LEFT_CENTER, title, font(15.5), pal.text);
    p.text(pos2(r.left() + 28.0, r.top() + 42.0), Align2::LEFT_CENTER, value, font(13.5), pal.dim);
    p.text(pos2(r.right() - 30.0, r.center().y), Align2::CENTER_CENTER, icon::DOWN, font(12.0), pal.dim);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A call record from a "📞 Voice call · 2:31"-style line in a chat (from before the Calls
/// tab existed).
pub(super) fn call_from_line(m: &Msg, peer: &str) -> Option<CallRec> {
    let id = m.id.strip_prefix("CALL-")?;
    let t = &m.text;
    let result = if t.contains("Missed") {
        CallResult::Missed
    } else if t.contains("Declined") {
        CallResult::Declined
    } else if t.contains("No answer") {
        CallResult::NoAnswer
    } else if t.contains("Couldn't connect") {
        CallResult::Failed
    } else if t.contains("another device") {
        CallResult::Elsewhere
    } else {
        CallResult::Connected
    };
    // "1:02:03" / "2:31" after the dot
    let secs = t.rsplit_once("· ").map_or(0, |(_, d)| d.split(':').try_fold(0i64, |acc, x| x.trim().parse::<i64>().ok().map(|v| acc * 60 + v)).unwrap_or(0));
    // a made-up id (the time) isn't the call's
    let id = if id.chars().all(|c| c.is_ascii_digit()) { String::new() } else { id.to_string() };
    Some(CallRec { id, peer: peer.to_string(), from_me: m.from_me, video: t.starts_with('🎥'), result, secs, ts: m.ts })
}

impl App {
    /// The rail: Chats, Calls and Status at the top; Starred, Archived, Settings and your
    /// photo at the bottom.
    pub(super) fn rail(&mut self, ui: &mut Ui, r: Rect, actions: &mut Vec<Action>) {
        let pal = self.pal;
        ui.painter().rect_filled(r, 0.0, pal.header);
        ui.painter().vline(r.right() - 0.5, r.y_range(), Stroke::new(1.0, pal.line));
        let sel_bg = if pal.dark { Color32::from_white_alpha(26) } else { Color32::from_black_alpha(20) };
        let unread = self
            .store
            .chats
            .values()
            .filter(|c| (c.unread > 0 || c.marked_unread) && !c.archived && !c.hidden && c.id != STATUS && !c.id.ends_with("@newsletter") && !c.id.ends_with("@broadcast"))
            .count();
        let missed = self.store.missed_calls();
        let unseen = self.status_people().iter().any(|p| !p.who.is_empty() && p.seen.iter().any(|s| !s));
        let x = r.center().x;
        let starred = self.side == Side::Starred;
        let button = |ui: &mut Ui, y: f32, key: &str, on: bool, tip: &str| -> (egui::Response, egui::Pos2) {
            let c = pos2(x, y);
            let b = Rect::from_center_size(c, vec2(44.0, 44.0));
            let resp = ui.interact(b, Id::new(("rail", key)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let t = ease(ui.ctx().animate_bool_with_time(resp.id.with("sel"), on, anim_secs(0.15)));
            if t > 0.0 {
                ui.painter().circle_filled(c, 21.0 * (0.7 + 0.3 * t), sel_bg.gamma_multiply(t));
            }
            if !on {
                hover_circle(ui, &resp, c, 21.0, pal.hover.gamma_multiply(if pal.dark { 1.6 } else { 0.9 }));
            }
            (resp.on_hover_text(tip), c)
        };
        let badge = |ui: &Ui, c: egui::Pos2, n: usize| {
            let g = ui.painter().layout_no_wrap(if n > 99 { "99+".into() } else { n.to_string() }, bold(11.0), pal.on_accent);
            let br = Rect::from_center_size(c + vec2(11.0, -11.0), vec2((g.size().x + 9.0).max(19.0), 19.0));
            ui.painter().rect_filled(br.expand(2.0), 11.5, pal.header);
            ui.painter().rect_filled(br, 9.5, theme::hex(0x25d366));
            ui.painter().galley(br.center() - g.size() / 2.0, g, pal.on_accent);
        };
        let col = |on: bool| if on { pal.text } else { pal.dim };
        // top
        let mut y = r.top() + 34.0;
        let on = self.tab == Tab::Chats && !self.archived_view && !starred;
        let (resp, c) = button(ui, y, "chats", on, "Chats");
        ui.painter().text(c, Align2::CENTER_CENTER, "\u{E8BD}", font(20.0), col(on));
        if unread > 0 {
            badge(ui, c, unread);
        }
        if resp.clicked() {
            self.go_tab(Tab::Chats);
        }
        y += 54.0;
        let on = self.tab == Tab::Calls && !starred;
        let (resp, c) = button(ui, y, "calls", on, "Calls");
        ui.painter().text(c, Align2::CENTER_CENTER, icon::PHONE, font(19.0), col(on));
        if missed > 0 {
            badge(ui, c, missed);
        }
        if resp.clicked() {
            self.go_tab(Tab::Calls);
        }
        y += 54.0;
        let on = self.tab == Tab::Status && !starred;
        let (resp, c) = button(ui, y, "status", on, "Status");
        status_icon(ui.painter(), c, 9.5, col(on));
        if unseen {
            ui.painter().circle_filled(c + vec2(10.0, -10.0), 6.0, pal.header);
            ui.painter().circle_filled(c + vec2(10.0, -10.0), 4.5, theme::hex(0x25d366));
        }
        if resp.clicked() {
            self.go_tab(Tab::Status);
        }
        // bottom, upwards
        let mut y = r.bottom() - 34.0;
        let on = self.tab == Tab::Profile && !starred;
        let (resp, c) = button(ui, y, "profile", on, "Profile");
        let me = self.store.me.clone();
        let my_name = if self.store.my_name.is_empty() { "You".to_string() } else { self.store.my_name.clone() };
        self.draw_avatar(ui, Rect::from_center_size(c, vec2(30.0, 30.0)), &me, &my_name);
        if resp.clicked() {
            self.go_tab(Tab::Profile);
        }
        y -= 54.0;
        let on = self.tab == Tab::Settings && !starred;
        let (resp, c) = button(ui, y, "settings", on, "Settings");
        ui.painter().text(c, Align2::CENTER_CENTER, "\u{E713}", font(19.0), col(on));
        if resp.clicked() {
            self.go_tab(Tab::Settings);
        }
        y -= 34.0;
        ui.painter().hline(x - 16.0..=x + 16.0, y, Stroke::new(1.0, pal.line));
        y -= 34.0;
        let on = self.tab == Tab::Chats && self.archived_view && !starred;
        let (resp, c) = button(ui, y, "archived", on, "Archived chats");
        ui.painter().text(c, Align2::CENTER_CENTER, icon::ARCHIVE, font(18.0), col(on));
        if resp.clicked() {
            self.go_tab(Tab::Chats);
            self.archived_view = true;
        }
        y -= 54.0;
        let (resp, c) = button(ui, y, "starred", starred, "Starred messages");
        ui.painter().text(c, Align2::CENTER_CENTER, icon::STAR, font(18.0), col(starred));
        if resp.clicked() {
            self.side = if starred { Side::Chats } else { Side::Starred };
            self.starred_chat = None;
        }
        let _ = actions;
    }

    /// Switches what's next to the rail (closing whatever slid in over it).
    pub(super) fn go_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.side = Side::Chats;
        self.archived_view = false;
        self.hidden_view = false;
        self.profile_edit = None;
        match tab {
            Tab::Calls if self.store.missed_calls() > 0 => {
                self.store.calls_seen = now();
                self.store.dirty = true;
            }
            Tab::Profile => {
                let me = self.store.me.clone();
                if let (Some(conn), false) = (&self.conn, me.is_empty()) {
                    conn.chat_info(me);
                }
            }
            _ => {}
        }
    }

    /// A panel's header: its title, with a back arrow when `back`; true when that was clicked.
    pub(super) fn panel_head(&self, ui: &mut Ui, rect: Rect, title: &str, back: bool) -> bool {
        let pal = self.pal;
        let head = Rect::from_min_size(rect.min, vec2(rect.width(), 64.0));
        if !back {
            ui.painter().text(pos2(head.left() + 20.0, head.center().y), Align2::LEFT_CENTER, title, bold(22.0), pal.text);
            return false;
        }
        let b = Rect::from_center_size(pos2(head.left() + 30.0, head.center().y), vec2(36.0, 36.0));
        let r = ui.interact(b, Id::new(("panel-back", title)), Sense::click());
        hover_circle(ui, &r, b.center(), 18.0, pal.hover);
        ui.painter().text(b.center(), Align2::CENTER_CENTER, icon::BACK, font(16.0), pal.text);
        ui.painter().text(pos2(head.left() + 60.0, head.center().y), Align2::LEFT_CENTER, title, bold(19.0), pal.text);
        r.clicked()
    }

    /// What the rail has picked, under anything sliding in over it.
    pub(super) fn tab_ui(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let rect = ui.max_rect();
        let t = appear(ui.ctx(), Id::new(("tab-in", self.tab)), 0.16);
        if t < 1.0 {
            ui.multiply_opacity(t);
        }
        let below = Rect::from_min_max(pos2(rect.left(), rect.top() + 64.0), rect.max);
        match self.tab {
            Tab::Chats => self.chat_list(ui, actions),
            Tab::Calls => self.calls_tab(ui, actions),
            Tab::Status => {
                self.panel_head(ui, rect, "Status", false);
                self.status_list(ui, below);
            }
            Tab::Settings => self.settings_home(ui, actions),
            Tab::Profile => {
                self.panel_head(ui, rect, "Profile", false);
                self.profile_panel(ui, below, actions);
            }
        }
    }

    /// What the right side shows on the Calls, Status, Settings and Profile tabs while no chat
    /// is open (like WhatsApp: a big icon and a line about the tab). False on Chats.
    pub(super) fn tab_landing(&self, ui: &mut Ui) -> bool {
        let pal = self.pal;
        let (title, sub) = match self.tab {
            Tab::Chats => return false,
            Tab::Calls => ("Calls", "Make voice and video calls to your contacts. Your personal calls are end-to-end encrypted."),
            Tab::Status => ("Share status updates", "Share photos, videos and text that disappear after 24 hours."),
            Tab::Settings => ("Settings", "Privacy, chats, notifications and more."),
            Tab::Profile => ("Profile", "Your name, photo and about, as your contacts see them."),
        };
        let r = ui.max_rect();
        let p = ui.painter().with_clip_rect(r);
        p.rect_filled(r, 0.0, if pal.dark { theme::hex(0x222e35) } else { theme::hex(0xf0f2f5) });
        let t = appear(ui.ctx(), Id::new(("tab-landing", self.tab)), 0.3);
        let c = r.center() - vec2(0.0, 60.0 - 10.0 * (1.0 - t));
        let ring = if pal.dark { theme::hex(0x364147) } else { theme::hex(0xdfe5e7) };
        p.circle_filled(c, 64.0, ring.gamma_multiply(t));
        let ic = pal.dim.gamma_multiply(t);
        match self.tab {
            Tab::Calls => {
                p.text(c, Align2::CENTER_CENTER, icon::PHONE, font(50.0), ic);
            }
            Tab::Status => status_icon(&p, c, 26.0, ic),
            Tab::Settings => {
                p.text(c, Align2::CENTER_CENTER, "\u{E713}", font(50.0), ic);
            }
            _ => {
                p.text(c, Align2::CENTER_CENTER, "\u{E77B}", font(50.0), ic);
            }
        }
        p.text(c + vec2(0.0, 104.0), Align2::CENTER_CENTER, title, font(28.0), pal.text.gamma_multiply(t));
        let mut job = egui::text::LayoutJob::simple(sub.into(), font(14.5), pal.dim.gamma_multiply(t), 440.0_f32.min(r.width() - 60.0).max(60.0));
        job.halign = egui::Align::Center;
        p.galley(pos2(c.x, c.y + 132.0), p.layout_job(job), pal.dim);
        p.text(pos2(r.center().x, r.bottom() - 36.0), Align2::CENTER_CENTER, "\u{1F512} End-to-end encrypted", font(13.0), pal.dim.gamma_multiply(t));
        true
    }

    // ------------------------------------------------------------------ calls

    /// The call history, newest first; calls in a row with the same person and outcome
    /// on the same day are one row with a count, like WhatsApp.
    pub(super) fn call_rows(&self) -> Vec<(CallRec, usize)> {
        let mut out: Vec<(CallRec, usize)> = vec![];
        for c in self.store.calls.iter().rev() {
            let missed = c.result == CallResult::Missed;
            if let Some((last, n)) = out.last_mut() {
                if last.peer == c.peer && (last.result == CallResult::Missed) == missed && last.from_me == c.from_me && day_of(last.ts) == day_of(c.ts) {
                    *n += 1;
                    continue;
                }
            }
            out.push((c.clone(), 1));
        }
        out
    }

    fn calls_tab(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let rect = ui.max_rect();
        self.panel_head(ui, rect, "Calls", false);
        if self.store.missed_calls() > 0 {
            self.store.calls_seen = now();
            self.store.dirty = true;
        }
        // new call: the contacts, each with call buttons
        let nb = Rect::from_center_size(pos2(rect.right() - 30.0, rect.top() + 32.0), vec2(38.0, 38.0));
        let nr = ui.interact(nb, Id::new("new-call"), Sense::click());
        hover_circle(ui, &nr, nb.center(), 19.0, pal.hover);
        ui.painter().text(nb.center() + vec2(-2.0, 1.0), Align2::CENTER_CENTER, icon::PHONE, font(17.0), pal.text);
        ui.painter().text(nb.center() + vec2(8.0, -7.0), Align2::CENTER_CENTER, icon::ADD, font(9.0), pal.text);
        if nr.on_hover_text("New call").clicked() {
            self.side = Side::NewChat;
            self.new_call = true;
            self.contact_q.clear();
        }
        let list = Rect::from_min_max(pos2(rect.left(), rect.top() + 64.0), rect.max);
        let rows = self.call_rows();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
        if rows.is_empty() {
            let c = pos2(list.center().x, list.top() + 90.0);
            child.painter().circle_filled(c, 34.0, pal.hover);
            child.painter().text(c, Align2::CENTER_CENTER, icon::PHONE, font(28.0), pal.dim);
            child.painter().text(c + vec2(0.0, 62.0), Align2::CENTER_CENTER, "No calls yet", bold(16.0), pal.text);
            let g = child.painter().layout(
                "Calls you make or get, here or on your phone, show up here.".into(),
                font(14.0),
                pal.dim,
                (list.width() - 60.0).max(50.0),
            );
            let gx = c.x - g.size().x / 2.0;
            child.painter().galley(pos2(gx, c.y + 80.0), g, pal.dim);
            return;
        }
        let today = Local::now().date_naive();
        egui::ScrollArea::vertical().id_salt("calls").auto_shrink([false, false]).show(&mut child, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label(egui::RichText::new("Recent").font(font(14.5)).color(pal.accent));
            });
            ui.add_space(2.0);
            for (i, (c, n)) in rows.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::click());
                if !ui.is_rect_visible(r) {
                    continue;
                }
                let inner = r.shrink2(vec2(8.0, 0.0));
                hover_rect(ui, &resp, inner, 8.0, pal.hover);
                let is_group = c.peer.ends_with("@g.us");
                let name = match self.store.chats.get(&c.peer) {
                    Some(ch) if is_group => self.store.chat_name(ch),
                    _ => self.store.person_name(&c.peer).trim_start_matches("~ ").to_string(),
                };
                let av = Rect::from_center_size(pos2(inner.left() + 33.0, r.center().y), vec2(49.0, 49.0));
                self.draw_avatar(ui, av, &c.peer, &name);
                let missed = c.result == CallResult::Missed;
                let p = ui.painter();
                let x0 = av.right() + 14.0;
                let w = (inner.right() - 60.0 - x0).max(10.0);
                let title = if *n > 1 { format!("{name} ({n})") } else { name.clone() };
                let ncol = if missed { pal.danger } else { pal.text };
                put(p, bidi::galley(p, &title, font(16.5), ncol, w, 1), x0, r.top() + 13.0, ncol);
                // ↗ out, ↙ in; red when missed
                let acol = match (c.from_me, missed || c.result == CallResult::Declined && !c.from_me) {
                    (true, _) => if c.result == CallResult::Connected { pal.accent } else { pal.dim },
                    (false, true) => pal.danger,
                    (false, false) => pal.accent,
                };
                call_arrow(p, pos2(x0 + 6.0, r.top() + 48.0), c.from_me, acol);
                let when = {
                    let d = Local.timestamp_opt(c.ts, 0).single().map(|t| t.date_naive()).unwrap_or(today);
                    if d == today {
                        fmt_time(c.ts)
                    } else {
                        fmt_list_time(c.ts) + &format!(", {}", fmt_time(c.ts))
                    }
                };
                let sub = format!("{} · {when}", c.label());
                put(p, bidi::galley(p, &sub, font(13.5), pal.dim, w - 18.0, 1), x0 + 18.0, r.top() + 38.0, pal.dim);
                // call back (not groups: group calls aren't made here)
                let cb = Rect::from_center_size(pos2(inner.right() - 26.0, r.center().y), vec2(40.0, 40.0));
                if !is_group {
                    let br = ui.interact(cb, Id::new(("call-back", i)), Sense::click());
                    hover_circle(ui, &br, cb.center(), 20.0, pal.selected);
                    ui.painter().text(cb.center(), Align2::CENTER_CENTER, if c.video { icon::VIDEO } else { icon::PHONE }, font(18.0), pal.dim);
                    if br.on_hover_text(if c.video { "Video call" } else { "Voice call" }).clicked() {
                        actions.push(Action::Call(c.peer.clone(), c.video));
                        continue;
                    }
                }
                let peer = c.peer.clone();
                if resp.clicked() {
                    actions.push(Action::Open(peer.clone()));
                }
                let menu_resp = resp;
                menu_resp.context_menu(|ui| {
                    if mi(ui, "\u{E8BD}", "Message").clicked() {
                        actions.push(Action::Open(peer.clone()));
                    }
                    if !is_group {
                        if mi(ui, icon::PHONE, "Voice call").clicked() {
                            actions.push(Action::Call(peer.clone(), false));
                        }
                        if mi(ui, icon::VIDEO, "Video call").clicked() {
                            actions.push(Action::Call(peer.clone(), true));
                        }
                    }
                });
            }
            ui.add_space(10.0);
        });
    }

    /// A contact in "New call": photo, name, and voice / video call buttons.
    pub(super) fn call_person_row(&mut self, ui: &mut Ui, jid: &str, name: &str, sub: &str, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::hover());
        if !ui.is_rect_visible(r) {
            return;
        }
        let inner = r.shrink2(vec2(8.0, 0.0));
        hover_rect(ui, &resp, inner, 8.0, pal.hover);
        let av = Rect::from_center_size(pos2(inner.left() + 33.0, r.center().y), vec2(49.0, 49.0));
        self.draw_avatar(ui, av, jid, name);
        let p = ui.painter();
        let x0 = av.right() + 14.0;
        let w = (inner.right() - 110.0 - x0).max(10.0);
        put(p, bidi::galley(p, name, font(16.5), pal.text, w, 1), x0, r.top() + 13.0, pal.text);
        put(p, bidi::galley(p, sub, font(14.0), pal.dim, w, 1), x0, r.top() + 38.0, pal.dim);
        for (i, (glyph, tip, video)) in [(icon::VIDEO, "Video call", true), (icon::PHONE, "Voice call", false)].into_iter().enumerate() {
            let b = Rect::from_center_size(pos2(inner.right() - 26.0 - i as f32 * 46.0, r.center().y), vec2(40.0, 40.0));
            let br = ui.interact(b, Id::new(("new-call-btn", jid, i)), Sense::click());
            hover_circle(ui, &br, b.center(), 20.0, pal.selected);
            ui.painter().text(b.center(), Align2::CENTER_CENTER, glyph, font(18.0), pal.accent);
            if br.on_hover_text(tip).clicked() {
                actions.push(Action::Call(jid.to_string(), video));
                self.side = Side::Chats;
                self.new_call = false;
            }
        }
    }

    // ------------------------------------------------------------------ settings

    fn settings_home(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let rect = ui.max_rect();
        self.panel_head(ui, rect, "Settings", false);
        let body = Rect::from_min_max(pos2(rect.left(), rect.top() + 64.0), rect.max);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
        let mut go: Option<Page> = None;
        egui::ScrollArea::vertical().id_salt("settings").auto_shrink([false, false]).show(&mut child, |ui| {
            let w = ui.available_width();
            // you: photo, name, about → Profile
            let (r, resp) = ui.allocate_exact_size(vec2(w, 100.0), Sense::click());
            hover_rect(ui, &resp, r.shrink2(vec2(8.0, 4.0)), 8.0, pal.hover);
            let me = self.store.me.clone();
            let name = if self.store.my_name.is_empty() { "You".to_string() } else { self.store.my_name.clone() };
            let av = Rect::from_center_size(pos2(r.left() + 56.0, r.center().y), vec2(70.0, 70.0));
            self.draw_avatar(ui, av, &me, &name);
            let about = self.my_about();
            let p = ui.painter();
            let x = av.right() + 18.0;
            let tw = (r.right() - 20.0 - x).max(20.0);
            put(p, bidi::galley(p, &name, font(18.0), pal.text, tw, 1), x, r.top() + 26.0, pal.text);
            put(p, bidi::galley(p, if about.is_empty() { "Your profile" } else { &about }, font(14.0), pal.dim, tw, 1), x, r.top() + 54.0, pal.dim);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.go_tab(Tab::Profile);
            }
            ui.add_space(4.0);
            let (lr, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
            ui.painter().hline(lr.left() + 20.0..=lr.right() - 20.0, lr.top(), Stroke::new(1.0, pal.line));
            ui.add_space(6.0);
            for (ic, title, sub, page) in [
                ("\u{E72E}", "Privacy", "Last seen, read receipts, blocked contacts", Some(Page::Privacy)),
                ("\u{E8BD}", "Chats", "Theme, text size, Enter is send, online dots", Some(Page::Chats)),
                ("\u{EA8F}", "Notifications", "Messages, previews, sounds", Some(Page::Notifications)),
                ("\u{E765}", "Keyboard shortcuts", "Quick actions", None),
                ("\u{E9CE}", "Help", "Version, report a problem", Some(Page::Help)),
            ] {
                if settings_row(ui, pal, ic, title, sub, pal.text).clicked() {
                    match page {
                        Some(p) => go = Some(p),
                        None => self.keys_open = true,
                    }
                }
            }
            ui.add_space(6.0);
            let (lr, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
            ui.painter().hline(lr.left() + 20.0..=lr.right() - 20.0, lr.top(), Stroke::new(1.0, pal.line));
            ui.add_space(6.0);
            if settings_row(ui, pal, icon::EXIT, "Log out", "", pal.danger).clicked() {
                self.dialog = Some(Dialog::Logout);
            }
            ui.add_space(20.0);
        });
        if let Some(p) = go {
            self.side = Side::Page(p);
            if p == Page::Privacy {
                self.load_privacy();
            }
        }
        let _ = actions;
    }

    /// Asks for your privacy settings and blocked contacts (made up in the demo).
    pub(super) fn load_privacy(&mut self) {
        match &self.conn {
            Some(conn) => conn.privacy(),
            None if self.privacy.is_none() => {
                self.privacy = Some(
                    [("last", "contacts"), ("online", "all"), ("profile", "contacts"), ("status", "all"), ("readreceipts", "all"), ("groupadd", "all")]
                        .iter()
                        .map(|(a, b)| (a.to_string(), b.to_string()))
                        .collect(),
                );
                self.blocked = Some(vec!["972509999999@s.whatsapp.net".into()]);
            }
            None => {}
        }
    }

    /// Your about text, as last fetched.
    pub(super) fn my_about(&self) -> String {
        if self.demo && !self.infos.contains_key(&self.store.me) {
            return "Hey there! I am using WhatsApp.".into();
        }
        self.infos.get(&self.store.me).map(|i| i.about.clone()).unwrap_or_default()
    }

    /// A page of Settings, under its header.
    pub(super) fn settings_page(&mut self, ui: &mut Ui, area: Rect, page: Page, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
        let mut changed = false;
        egui::ScrollArea::vertical().id_salt(("settings-page", page)).auto_shrink([false, false]).show(&mut child, |ui| {
            ui.add_space(6.0);
            match page {
                Page::Notifications => changed = self.notifications_page(ui),
                Page::Chats => changed = self.chats_page(ui),
                Page::Privacy => self.privacy_page(ui),
                Page::Blocked => self.blocked_page(ui, actions),
                Page::Help => self.help_page(ui),
            }
            ui.add_space(24.0);
        });
        if changed {
            self.settings.apply(ui.ctx());
            if !self.demo {
                self.settings.save();
            }
        }
        let _ = pal;
    }

    fn notifications_page(&mut self, ui: &mut Ui) -> bool {
        let pal = self.pal;
        let mut changed = false;
        if let Some(q) = crate::sys::quiet_label() {
            ui.horizontal(|ui| {
                ui.add_space(28.0);
                ui.label(egui::RichText::new(format!("{} Notifications are muted {q}", icon::MUTE)).font(font(14.0)).color(pal.text));
                if ui.button("Unmute").clicked() {
                    crate::sys::set_quiet(0);
                }
            });
            ui.add_space(6.0);
        }
        changed |= switch_row(ui, pal, "Message notifications", "Show notifications for new messages", &mut self.settings.notifications);
        changed |= switch_row(ui, pal, "Show previews", "Show the message text in new message alerts", &mut self.settings.previews);
        changed |= switch_row(ui, pal, "Reaction notifications", "Show notifications when someone reacts to your messages", &mut self.settings.reaction_alerts);
        if switch_row(
            ui,
            pal,
            "Background notifications",
            "Keep WhatsApp-rs in the tray after you close the window, and start it with Windows, so notifications still come",
            &mut self.settings.background,
        ) {
            self.settings.apply_background(ui.ctx(), !self.demo);
            changed = true;
        }
        section_title(ui, pal, "Sound");
        let mut choices: Vec<(String, String)> = vec![(String::new(), "Windows sound".into())];
        choices.extend(crate::sounds::PRESETS.iter().map(|(id, n)| (format!("preset:{id}"), n.to_string())));
        if self.own_sound().is_some() {
            let c = &self.settings.custom;
            choices.push((c.clone(), c.split_once('-').map_or(c.as_str(), |(_, n)| n).to_string()));
        }
        for (key, label) in choices {
            let on = self.settings.sound == key;
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
            hover_rect(ui, &resp, r.shrink2(vec2(8.0, 1.0)), 8.0, pal.hover);
            let c = pos2(r.left() + 38.0, r.center().y);
            ui.painter().circle_stroke(c, 9.0, Stroke::new(2.0, if on { pal.accent } else { pal.dim }));
            if on {
                ui.painter().circle_filled(c, 5.0, pal.accent);
            }
            ui.painter().text(pos2(r.left() + 64.0, r.center().y), Align2::LEFT_CENTER, &label, font(15.0), pal.text);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Click to hear it").clicked() {
                self.settings.sound = key;
                changed = true;
                match self.custom_sound() {
                    Some(p) => crate::sys::play_sound(&p),
                    None => crate::sys::play_default_sound(),
                }
            }
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(28.0);
            if ui.button(format!("{}  Your own sound…", icon::ADD)).on_hover_text("Pick a .wav or .mp3 to play for new messages").clicked() {
                self.pick_sound(ui.ctx(), None);
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(28.0);
            ui.add(egui::Label::new(egui::RichText::new("A chat can have its own sound: right-click it in the list → Notification sound.").font(font(13.0)).color(pal.dim)).wrap());
        });
        changed
    }

    fn chats_page(&mut self, ui: &mut Ui) -> bool {
        let pal = self.pal;
        let mut changed = false;
        section_title(ui, pal, "Display");
        let theme_now = match self.settings.theme.as_str() {
            "light" => "Light",
            "dark" => "Dark",
            _ => "System default",
        };
        let tr = choice_row(ui, pal, "Theme", theme_now);
        egui::Popup::menu(&tr).show(|ui| {
            ui.set_min_width(220.0);
            for (k, label) in [("system", "System default"), ("light", "Light"), ("dark", "Dark")] {
                let on = self.settings.theme == k || (k == "system" && self.settings.theme.is_empty());
                if radio(ui, on, label).clicked() {
                    self.settings.theme = k.to_string();
                    changed = true;
                    ui.close();
                }
            }
        });
        // text size (Ctrl + / Ctrl −)
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::hover());
        ui.painter().text(pos2(r.left() + 28.0, r.top() + 20.0), Align2::LEFT_CENTER, "Zoom", font(15.5), pal.text);
        ui.painter().text(pos2(r.left() + 28.0, r.top() + 42.0), Align2::LEFT_CENTER, "Ctrl + and Ctrl − anywhere", font(13.5), pal.dim);
        let z = ui.ctx().zoom_factor();
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(r.right() - 150.0, r.top() + 14.0), pos2(r.right() - 16.0, r.bottom() - 14.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        if c.add_enabled(z > ZOOM_MIN + 0.01, egui::Button::new(egui::RichText::new("\u{E738}").font(font(12.0))).min_size(vec2(28.0, 28.0))).on_hover_text("Smaller (Ctrl −)").clicked() {
            egui::gui_zoom::zoom_out(ui.ctx());
        }
        if c.add(egui::Button::new(egui::RichText::new(format!("{:.0}%", z * 100.0)).font(font(13.5))).frame(false).min_size(vec2(54.0, 28.0))).on_hover_text("Back to 100% (Ctrl 0)").clicked() {
            ui.ctx().set_zoom_factor(1.0);
        }
        if c.add_enabled(z < ZOOM_MAX - 0.01, egui::Button::new(egui::RichText::new(icon::ADD).font(font(12.0))).min_size(vec2(28.0, 28.0))).on_hover_text("Larger (Ctrl +)").clicked() {
            egui::gui_zoom::zoom_in(ui.ctx());
        }
        section_title(ui, pal, "Chat settings");
        changed |= switch_row(ui, pal, "Enter is send", "Enter sends your message (Shift+Enter: a new line). Off: Enter adds a line and Ctrl+Enter sends", &mut self.settings.enter_sends);
        changed |= switch_row(ui, pal, "Online dots", "Green dots in the chat list on people who are online. Open chats still say online at the top", &mut self.settings.online_dots);
        // voice messages and videos
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::hover());
        ui.painter().text(pos2(r.left() + 28.0, r.top() + 18.0), Align2::LEFT_CENTER, "Voice messages and videos", font(15.5), pal.text);
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(r.left() + 22.0, r.top() + 32.0), pos2(r.right() - 16.0, r.bottom()))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        changed |= self.volume_slider(&mut c);
        section_title(ui, pal, "Chats");
        let hidden = self.store.chats.values().filter(|c| c.hidden).count();
        if settings_row(ui, pal, "\u{ED1A}", &format!("Hidden chats ({hidden})"), "Chats you hid from the list; they never notify you", pal.text).clicked() {
            self.go_tab(Tab::Chats);
            self.hidden_view = true;
        }
        let archived = self.store.chats.values().filter(|c| c.archived && !c.hidden).count();
        if settings_row(ui, pal, icon::ARCHIVE, &format!("Archived chats ({archived})"), "", pal.text).clicked() {
            self.go_tab(Tab::Chats);
            self.archived_view = true;
        }
        changed
    }

    /// The volume of voice messages and videos: mute button, slider, percent. True when changed.
    pub(super) fn volume_slider(&mut self, ui: &mut Ui) -> bool {
        let pal = self.pal;
        let mut changed = false;
        let v = &mut self.settings.media_volume;
        let ic = if *v <= 0.0 { "\u{E74F}" } else if *v < 0.5 { "\u{E993}" } else { "\u{E767}" };
        // the speaker mutes / unmutes
        if ui.add(egui::Button::new(egui::RichText::new(ic).font(font(15.0)).color(pal.dim)).frame(false)).on_hover_text(if *v <= 0.0 { "Unmute" } else { "Mute" }).clicked() {
            // unmuting goes back to the level you had
            let key = Id::new("volume-before-mute");
            if *v <= 0.0 {
                *v = ui.ctx().data(|d| d.get_temp::<f32>(key)).filter(|b| *b > 0.0).unwrap_or(1.0);
            } else {
                let before = *v;
                ui.ctx().data_mut(|d| d.insert_temp(key, before));
                *v = 0.0;
            }
            changed = true;
        }
        // a green filled track and a round knob
        let (rect, r) = ui.allocate_exact_size(vec2((ui.available_width() - 60.0).clamp(80.0, 220.0), 18.0), Sense::click_and_drag());
        let (x0, x1) = (rect.left() + 7.0, rect.right() - 7.0);
        if r.dragged() || r.clicked() || r.is_pointer_button_down_on() {
            if let Some(p) = r.interact_pointer_pos() {
                *v = ((p.x - x0) / (x1 - x0)).clamp(0.0, 1.0);
            }
        }
        let y = rect.center().y;
        let kx = x0 + (x1 - x0) * *v;
        let p = ui.painter();
        p.rect_filled(Rect::from_min_max(pos2(x0, y - 2.0), pos2(x1, y + 2.0)), 2.0, pal.line);
        p.rect_filled(Rect::from_min_max(pos2(x0, y - 2.0), pos2(kx, y + 2.0)), 2.0, pal.accent);
        let grow = hov(ui, &r);
        p.circle_filled(pos2(kx, y), 6.0 + 1.5 * grow, pal.accent);
        let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
        crate::audio::set_media_volume(*v);
        ui.label(egui::RichText::new(format!("{:.0}%", *v * 100.0)).font(font(12.5)).color(pal.dim));
        // saved when you let go, not on every step of a drag
        if r.drag_stopped() || r.clicked() {
            changed = true;
        }
        changed
    }

    fn privacy_page(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let Some(list) = self.privacy.clone() else {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.add(egui::Spinner::new().size(22.0).color(pal.accent));
                ui.label(egui::RichText::new("Loading your privacy settings…").font(font(14.0)).color(pal.dim));
            });
            return;
        };
        let get = |k: &str| list.iter().find(|(c, _)| c == k).map(|(_, v)| v.clone()).unwrap_or_default();
        let mut set: Option<(String, String)> = None;
        section_title(ui, pal, "Who can see my personal info");
        let ls = get("last");
        let online = get("online");
        let ls_label = if online == "all" || online.is_empty() { privacy_label(&ls).to_string() } else { format!("{}, online: same as last seen", privacy_label(&ls)) };
        let r = choice_row(ui, pal, "Last seen and online", &ls_label);
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(260.0);
            ui.label(egui::RichText::new("Who can see my last seen").font(font(12.5)).color(pal.dim));
            for v in ["all", "contacts", "none"] {
                if radio(ui, ls == v, privacy_label(v)).clicked() {
                    set = Some(("last".into(), v.into()));
                    ui.close();
                }
            }
            ui.separator();
            ui.label(egui::RichText::new("Who can see when I'm online").font(font(12.5)).color(pal.dim));
            for v in ["all", "match_last_seen"] {
                if radio(ui, online == v, privacy_label(v)).clicked() {
                    set = Some(("online".into(), v.into()));
                    ui.close();
                }
            }
            ui.separator();
            ui.add(egui::Label::new(egui::RichText::new("If you don't share your last seen and online, you won't see other people's either.").font(font(12.0)).color(pal.dim)).wrap());
        });
        // WhatsApp's rule, said where it matters: hiding yours hides everyone's from you
        if ls == "none" {
            let t = if online == "all" {
                "Your last seen is hidden, so you won't see when others were last seen."
            } else {
                "Your last seen and online are hidden, so you won't see when others are online or were last seen."
            };
            ui.add(egui::Label::new(egui::RichText::new(t).font(font(12.5)).color(pal.dim)).wrap());
            ui.add_space(6.0);
        }
        for (key, title) in [("profile", "Profile photo"), ("status", "About")] {
            let cur = get(key);
            let r = choice_row(ui, pal, title, privacy_label(&cur));
            egui::Popup::menu(&r).show(|ui| {
                ui.set_min_width(220.0);
                for v in ["all", "contacts", "none"] {
                    if radio(ui, cur == v, privacy_label(v)).clicked() {
                        set = Some((key.into(), v.into()));
                        ui.close();
                    }
                }
            });
        }
        // status privacy is changed on the phone; shown here so you know who sees a post
        let audience = match &self.conn {
            Some(c) => c.status_audience().unwrap_or_else(|| "Not known yet".into()),
            None => "My contacts".into(),
        };
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::hover());
        let p = ui.painter();
        p.text(pos2(r.left() + 28.0, r.top() + 20.0), Align2::LEFT_CENTER, "Status", font(15.5), pal.text);
        p.text(pos2(r.left() + 28.0, r.top() + 42.0), Align2::LEFT_CENTER, &audience, font(13.5), pal.dim);
        p.text(pos2(r.right() - 30.0, r.center().y), Align2::CENTER_CENTER, "\u{E8A7}", font(13.0), pal.dim);
        resp.on_hover_text("Change who sees your status on your phone: Updates → ⋮ → Status privacy");
        let mut rr = get("readreceipts") != "none";
        if switch_row(ui, pal, "Read receipts", "If turned off, you won't send or receive read receipts. Read receipts are always sent for group chats.", &mut rr) {
            set = Some(("readreceipts".into(), if rr { "all" } else { "none" }.into()));
        }
        section_title(ui, pal, "Groups");
        let cur = get("groupadd");
        let r = choice_row(ui, pal, "Who can add me to groups", privacy_label(&cur));
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(220.0);
            for v in ["all", "contacts"] {
                if radio(ui, cur == v, privacy_label(v)).clicked() {
                    set = Some(("groupadd".into(), v.into()));
                    ui.close();
                }
            }
        });
        ui.add_space(8.0);
        let n = self.blocked.as_ref().map(|b| b.len());
        let sub = match n {
            None => "…".to_string(),
            Some(0) => "None".to_string(),
            Some(n) => n.to_string(),
        };
        if settings_row(ui, pal, icon::BLOCK, "Blocked contacts", &sub, pal.text).clicked() {
            self.side = Side::Page(Page::Blocked);
        }
        if let Some((k, v)) = set {
            if let Some(p) = self.privacy.as_mut() {
                match p.iter_mut().find(|(c, _)| *c == k) {
                    Some(e) => e.1 = v.clone(),
                    None => p.push((k.clone(), v.clone())),
                }
            }
            match &self.conn {
                Some(conn) => conn.set_privacy(k, v),
                None => self.notice("Demo mode: only changed here."),
            }
        }
    }

    fn blocked_page(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let pal = self.pal;
        if settings_row(ui, pal, icon::ADD_PERSON, "Add blocked contact", "", pal.accent).clicked() {
            let have = self.blocked.clone().unwrap_or_default();
            let items = self.contact_list("").into_iter().filter(|(j, _)| !have.contains(j)).collect();
            self.dialog = Some(Dialog::Pick(Picker::new(Pick::Block, items, 0)));
        }
        let Some(list) = self.blocked.clone() else {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| ui.add(egui::Spinner::new().size(22.0).color(pal.accent)));
            return;
        };
        if list.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| ui.label(egui::RichText::new("No blocked contacts").font(font(14.0)).color(pal.dim)));
        }
        for jid in list {
            let jid = self.store.canon(&jid);
            let name = self.store.person_name(&jid).trim_start_matches("~ ").to_string();
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::click());
            hover_rect(ui, &resp, r.shrink2(vec2(8.0, 0.0)), 8.0, pal.hover);
            let av = Rect::from_center_size(pos2(r.left() + 42.0, r.center().y), vec2(44.0, 44.0));
            self.draw_avatar(ui, av, &jid, &name);
            let p = ui.painter();
            let x = av.right() + 14.0;
            let w = (r.right() - 60.0 - x).max(20.0);
            put(p, bidi::galley(p, &name, font(15.5), pal.text, w, 1), x, r.top() + 12.0, pal.text);
            p.text(pos2(x, r.top() + 44.0), Align2::LEFT_CENTER, crate::store::pretty_number(&jid), font(13.0), pal.dim);
            let xb = Rect::from_center_size(pos2(r.right() - 30.0, r.center().y), vec2(34.0, 34.0));
            let xr = ui.interact(xb, Id::new(("unblock", &jid)), Sense::click());
            hover_circle(ui, &xr, xb.center(), 17.0, pal.selected);
            ui.painter().text(xb.center(), Align2::CENTER_CENTER, icon::CLOSE, font(12.0), pal.dim);
            if xr.on_hover_text(format!("Unblock {name}")).clicked() || resp.clicked() {
                actions.push(Action::Act(jid.clone(), ChatAct::Block(false)));
                if let Some(b) = self.blocked.as_mut() {
                    b.retain(|x| self.store.canon(x) != jid);
                }
                self.notice(format!("{name} unblocked"));
            }
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(28.0);
            ui.add(egui::Label::new(egui::RichText::new("Blocked contacts can't call you or send you messages. Click one to unblock it.").font(font(13.0)).color(pal.dim)).wrap());
        });
    }

    fn help_page(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        ui.add_space(20.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::hover());
        {
            let ctx = ui.ctx().clone();
            let px = (88.0 * ctx.pixels_per_point()).ceil() as usize;
            let key = Id::new("help-icon");
            let tex = match ctx.data(|d| d.get_temp::<(usize, egui::TextureHandle)>(key)) {
                Some((n, t)) if n == px => t,
                _ => {
                    let (rgba, w, h) = crate::icon::draw(px, true);
                    let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                    let t = ctx.load_texture("help-icon", img, TextureOptions::LINEAR);
                    ctx.data_mut(|d| d.insert_temp(key, (px, t.clone())));
                    t
                }
            };
            ui.painter().image(tex.id(), Rect::from_center_size(r.center(), vec2(88.0, 88.0)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        ui.add_space(10.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new("WhatsApp-rs").font(bold(20.0)).color(pal.text));
            ui.label(egui::RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).font(font(14.0)).color(pal.dim));
        });
        ui.add_space(14.0);
        let w = ui.available_width() - 56.0;
        indented(ui, 28.0, w, |ui| {
            ui.add(egui::Label::new(egui::RichText::new("A native WhatsApp client for Windows, written in Rust: no browser engine inside. It is unofficial, and not made by or affiliated with WhatsApp or Meta.").font(font(14.0)).color(pal.dim)).wrap());
        });
        ui.add_space(14.0);
        for (ic, title, url) in [
            ("\u{E71B}", "Website and source code", "https://github.com/Daniel-Geron/Whatsapp-rs"),
            ("\u{E7BA}", "Report a problem", "https://github.com/Daniel-Geron/Whatsapp-rs/issues"),
            ("\u{E8A5}", "Licence", "https://github.com/Daniel-Geron/Whatsapp-rs/blob/main/LICENSE"),
        ] {
            if settings_row(ui, pal, ic, title, "", pal.text).on_hover_text(url).clicked() {
                crate::links::open(url);
            }
        }
    }

    // ------------------------------------------------------------------ profile

    /// A field of your profile (name or about) with a pencil; editing it in place.
    pub(super) fn profile_field(&mut self, ui: &mut Ui, about: bool, label: &str, value: &str, w: f32) {
        let pal = self.pal;
        ui.horizontal(|ui| {
            ui.add_space(28.0);
            ui.label(egui::RichText::new(label).font(font(13.5)).color(pal.accent));
        });
        ui.add_space(8.0);
        let editing = self.profile_edit.as_ref().is_some_and(|(a, _)| *a == about);
        let max = if about { 139 } else { 25 };
        if editing {
            let mut save = false;
            let mut cancel = false;
            ui.horizontal(|ui| {
                ui.add_space(28.0);
                let (_, text) = self.profile_edit.as_mut().unwrap();
                let (r, _) = bidi::text_edit(ui, text, font(16.0), false, if about { "edit-about" } else { "edit-name" }, |t| t.desired_width(w - 120.0).char_limit(max));
                if just_opened(ui.ctx(), Id::new(("profile-edit", about))) {
                    r.request_focus();
                }
                let left = max - text.chars().count();
                ui.label(egui::RichText::new(left.to_string()).font(font(12.5)).color(pal.dim));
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
            let (_, text) = self.profile_edit.clone().unwrap();
            let text = text.trim().to_string();
            if save && (about || !text.is_empty()) {
                self.profile_edit = None;
                if text != value {
                    if about {
                        let me = self.store.me.clone();
                        self.infos.entry(me).or_default().about = text.clone();
                    } else {
                        self.store.my_name = text.clone();
                        self.store.dirty = true;
                    }
                    match &self.conn {
                        Some(conn) => conn.set_profile(about, text),
                        None => self.notice("Demo mode: only changed here."),
                    }
                }
            } else if cancel {
                self.profile_edit = None;
            }
        } else {
            let (r, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
            let p = ui.painter();
            let g = bidi::galley(p, if value.is_empty() { "–" } else { value }, font(16.0), pal.text, w - 100.0, 3);
            put(p, g, r.left() + 28.0, r.top() + 4.0, pal.text);
            let pb = Rect::from_center_size(pos2(r.right() - 36.0, r.center().y), vec2(32.0, 32.0));
            let pr = ui.interact(pb, Id::new(("profile-pencil", about)), Sense::click());
            hover_circle(ui, &pr, pb.center(), 16.0, pal.hover);
            ui.painter().text(pb.center(), Align2::CENTER_CENTER, icon::EDIT, font(15.0), pal.dim);
            if pr.on_hover_text(if about { "Edit your about" } else { "Edit your name" }).clicked() || resp.double_clicked() {
                self.profile_edit = Some((about, value.to_string()));
            }
        }
        ui.add_space(22.0);
    }

    // ------------------------------------------------------------------ media, links and docs

    /// The info panel's "Media, links and docs": a grid of photos and videos, the documents,
    /// and the links, each a tab.
    pub(super) fn info_media_page(&mut self, ui: &mut Ui, body: Rect, chat: &str, actions: &mut Vec<Action>) {
        let pal = self.pal;
        let tab = self.info_media.unwrap_or(0);
        // tabs
        let tabs = Rect::from_min_size(body.min, vec2(body.width(), 46.0));
        let tw = tabs.width() / 3.0;
        for (i, label) in ["Media", "Docs", "Links"].into_iter().enumerate() {
            let r = Rect::from_min_size(pos2(tabs.left() + tw * i as f32, tabs.top()), vec2(tw, 46.0));
            let resp = ui.interact(r, Id::new(("media-tab", i)), Sense::click());
            hover_rect(ui, &resp, r, 0.0, pal.hover);
            let on = tab as usize == i;
            ui.painter().text(r.center(), Align2::CENTER_CENTER, label, if on { bold(14.5) } else { font(14.5) }, if on { pal.accent } else { pal.dim });
            if on {
                ui.painter().rect_filled(Rect::from_min_max(pos2(r.left() + 16.0, r.bottom() - 3.0), pos2(r.right() - 16.0, r.bottom())), 1.5, pal.accent);
            }
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.info_media = Some(i as u8);
            }
        }
        ui.painter().hline(tabs.x_range(), tabs.bottom(), Stroke::new(1.0, pal.line));
        let list = Rect::from_min_max(pos2(body.left(), tabs.bottom() + 1.0), body.max);
        let Some(c) = self.store.chats.get(chat) else { return };
        let msgs: Vec<Msg> = c
            .messages
            .iter()
            .rev()
            .filter(|m| !m.revoked)
            .filter(|m| match tab {
                0 => matches!(m.kind, Kind::Image | Kind::Video | Kind::Gif),
                1 => m.kind == Kind::Document,
                _ => first_url(&m.text).is_some(),
            })
            .cloned()
            .collect();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
        if msgs.is_empty() {
            let t = ["No media", "No documents", "No links"][tab as usize % 3];
            child.painter().text(pos2(list.center().x, list.top() + 60.0), Align2::CENTER_CENTER, t, font(14.5), pal.dim);
            return;
        }
        let chat_s = chat.to_string();
        egui::ScrollArea::vertical().id_salt(("info-media", chat, tab)).auto_shrink([false, false]).show(&mut child, |ui| {
            let w = ui.available_width();
            match tab {
                0 => {
                    // a grid, newest first, with a month heading when it changes
                    let cols = ((w - 24.0) / 110.0).floor().max(3.0) as usize;
                    let side = (w - 24.0 - (cols - 1) as f32 * 4.0) / cols as f32;
                    let mut month = String::new();
                    let mut i = 0;
                    while i < msgs.len() {
                        let m_month = Local.timestamp_opt(msgs[i].ts, 0).single().map(|t| t.format("%B %Y").to_string()).unwrap_or_default();
                        if m_month != month {
                            month = m_month;
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.add_space(14.0);
                                ui.label(egui::RichText::new(&month).font(font(13.5)).color(pal.dim));
                            });
                            ui.add_space(4.0);
                        }
                        let (row, _) = ui.allocate_exact_size(vec2(w, side), Sense::hover());
                        let mut k = 0;
                        while k < cols && i < msgs.len() {
                            let m = &msgs[i];
                            let this_month = Local.timestamp_opt(m.ts, 0).single().map(|t| t.format("%B %Y").to_string()).unwrap_or_default();
                            if this_month != month {
                                break;
                            }
                            let tr = Rect::from_min_size(pos2(row.left() + 12.0 + k as f32 * (side + 4.0), row.top()), vec2(side, side));
                            if ui.is_rect_visible(tr) {
                                ui.painter().rect_filled(tr, 4.0, pal.hover);
                                let thumb = m.media.as_ref().map(|md| md.thumb.clone()).unwrap_or_default();
                                if let Some(t) = (!thumb.is_empty()).then(|| self.thumb(&format!("{chat}/{}", m.id), &thumb)).flatten() {
                                    ui.painter().image(t.id(), tr, square_uv(&t), Color32::WHITE);
                                }
                                if m.kind != Kind::Image {
                                    let secs = m.media.as_ref().map_or(0, |md| md.seconds);
                                    let label = if m.kind == Kind::Gif { "GIF".to_string() } else { format!("{} {}", icon::VIDEO, dur(secs)) };
                                    let g = ui.painter().layout_no_wrap(label, font(11.5), Color32::WHITE);
                                    let br = Rect::from_min_size(pos2(tr.left() + 5.0, tr.bottom() - g.size().y - 8.0), g.size() + vec2(8.0, 4.0));
                                    ui.painter().rect_filled(br, 4.0, Color32::from_black_alpha(140));
                                    ui.painter().galley(br.min + vec2(4.0, 2.0), g, Color32::WHITE);
                                }
                            }
                            let resp = ui.interact(tr, Id::new(("media-cell", &m.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                            if resp.hovered() {
                                ui.painter().rect_filled(tr, 4.0, Color32::from_white_alpha(18));
                            }
                            if resp.clicked() {
                                actions.push(Action::View(chat_s.clone(), m.id.clone()));
                            }
                            k += 1;
                            i += 1;
                        }
                        ui.add_space(4.0);
                    }
                }
                1 => {
                    for m in &msgs {
                        let Some(md) = m.media.as_ref() else { continue };
                        let (r, resp) = ui.allocate_exact_size(vec2(w, 64.0), Sense::click());
                        if !ui.is_rect_visible(r) {
                            continue;
                        }
                        hover_rect(ui, &resp, r.shrink2(vec2(8.0, 2.0)), 8.0, pal.hover);
                        let p = ui.painter();
                        p.text(pos2(r.left() + 36.0, r.center().y), Align2::CENTER_CENTER, icon::DOC, font(22.0), pal.dim);
                        let x = r.left() + 64.0;
                        let tw = (r.right() - 20.0 - x).max(20.0);
                        let name = if md.file_name.is_empty() { "Document".to_string() } else { md.file_name.clone() };
                        put(p, bidi::galley(p, &name, font(15.0), pal.text, tw, 1), x, r.top() + 12.0, pal.text);
                        let ext = std::path::Path::new(&md.file_name).extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_default();
                        let sub = format!("{}{} · {}", if ext.is_empty() { String::new() } else { format!("{ext} · ") }, media::human_size(md.size), fmt_list_time(m.ts));
                        p.text(pos2(x, r.top() + 44.0), Align2::LEFT_CENTER, sub, font(13.0), pal.dim);
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            match md.local.clone() {
                                Some(path) if media::is_risky(&path) => actions.push(Action::OpenFile(path)),
                                None if media::is_risky(std::path::Path::new(&md.file_name)) => actions.push(Action::Download(chat_s.clone(), m.id.clone(), false)),
                                _ => actions.push(Action::View(chat_s.clone(), m.id.clone())),
                            }
                        }
                    }
                }
                _ => {
                    for m in &msgs {
                        let Some(url) = first_url(&m.text) else { continue };
                        let (r, resp) = ui.allocate_exact_size(vec2(w, 70.0), Sense::click());
                        if !ui.is_rect_visible(r) {
                            continue;
                        }
                        hover_rect(ui, &resp, r.shrink2(vec2(8.0, 2.0)), 8.0, pal.hover);
                        let p = ui.painter();
                        let ib = Rect::from_center_size(pos2(r.left() + 36.0, r.center().y), vec2(40.0, 40.0));
                        p.rect_filled(ib, 8.0, pal.hover);
                        p.text(ib.center(), Align2::CENTER_CENTER, "\u{E71B}", font(18.0), pal.dim);
                        let x = r.left() + 68.0;
                        let tw = (r.right() - 20.0 - x).max(20.0);
                        let title = m.link.as_ref().map(|l| l.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| links::domain(&url));
                        put(p, bidi::galley(p, &title, font(15.0), pal.text, tw, 1), x, r.top() + 10.0, pal.text);
                        let lc = ui.visuals().hyperlink_color;
                        put(p, bidi::galley(p, &url, font(13.0), lc, tw, 1), x, r.top() + 31.0, lc);
                        p.text(pos2(x, r.top() + 56.0), Align2::LEFT_CENTER, fmt_list_time(m.ts), font(12.0), pal.dim);
                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(&url);
                        if resp.clicked() {
                            crate::links::open(&url);
                        }
                        let (mid, cs) = (m.id.clone(), chat_s.clone());
                        resp.context_menu(|ui| {
                            if mi(ui, icon::OPEN, "Open link").clicked() {
                                crate::links::open(&url);
                            }
                            if mi(ui, icon::COPY, "Copy link").clicked() {
                                ui.ctx().copy_text(url.clone());
                            }
                            if mi(ui, "\u{E8AD}", "Show in chat").clicked() {
                                actions.push(Action::JumpTo(mid.clone()));
                            }
                            let _ = &cs;
                        });
                    }
                }
            }
            ui.add_space(16.0);
        });
    }
}
