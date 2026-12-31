//! More to attach from the + menu: a photo from the camera, a place, an event and a sticker
//! made from a picture. (Documents, photos and videos, audio, contacts and polls are in
//! `app.rs`.)

use super::*;
use crate::net::NewEvent;
use crate::place::Place;
use chrono::NaiveDate;

/// The dialog's title, and the Send / Cancel buttons at the bottom right.
fn title(ui: &mut Ui, pal: Pal, t: &str) {
    ui.label(egui::RichText::new(t).font(bold(16.0)).color(pal.text));
    ui.add_space(10.0);
}

/// (send, cancel)
fn buttons(ui: &mut Ui, pal: Pal, send: &str, ok: bool, note: Option<&str>) -> (bool, bool) {
    let (mut s, mut c) = (false, false);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 36.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        s = ui.add_enabled(ok, egui::Button::new(egui::RichText::new(format!("{}  {send}", icon::SEND)).font(bold(14.0)).color(Color32::WHITE)).fill(pal.accent).min_size(vec2(96.0, 34.0)).corner_radius(17.0)).clicked();
        c = ui.add(egui::Button::new(egui::RichText::new("Cancel").font(font(14.0))).frame(false).min_size(vec2(80.0, 34.0))).clicked();
        if let Some(n) = note {
            ui.label(egui::RichText::new(n).font(font(12.5)).color(pal.danger));
        }
    });
    (s, c)
}

fn dim(ui: &mut Ui, pal: Pal, t: &str) {
    ui.label(egui::RichText::new(t).font(font(13.0)).color(pal.dim));
}

// ------------------------------------------------------------------ camera

/// Attach → Camera, while it's open.
pub(super) struct Snap {
    chat: String,
    cam: Result<crate::camera::Camera, String>,
    tex: Option<(u64, TextureHandle)>,
    /// The newest picture, mirrored as it's shown.
    last: Option<egui::ColorImage>,
}

/// The preview is a mirror, as in a call; the photo shows the world the right way round.
fn unmirror(mut img: egui::ColorImage) -> egui::ColorImage {
    let w = img.size()[0].max(1);
    for row in img.pixels_mut().chunks_mut(w) {
        row.reverse();
    }
    img
}

// ------------------------------------------------------------------ location

/// Attach → Location.
pub(super) struct LocDlg {
    chat: String,
    query: String,
    results: Vec<Place>,
    place: Option<Place>,
    /// The place's map, as shown and as the JPEG that goes with it.
    map: Option<(TextureHandle, Vec<u8>)>,
    busy: Option<&'static str>,
    error: Option<String>,
    /// Which answer is wanted: older ones that come late are dropped.
    ask: u32,
    focus: bool,
}

/// Answers from the location workers, each for the `ask` it was started for.
pub(super) enum PlaceMsg {
    Here(u32, Result<Place, String>),
    Found(u32, Result<Vec<Place>, String>),
    Map(u32, Result<(egui::ColorImage, Vec<u8>), String>),
}

const MAP_W: u32 = 440;
const MAP_H: u32 = 190;

// ------------------------------------------------------------------ event

/// Attach → Event.
pub(super) struct EventDlg {
    chat: String,
    name: String,
    description: String,
    day: NaiveDate,
    /// Minutes after midnight.
    start: u32,
    end: Option<(NaiveDate, u32)>,
    place: String,
    focus: bool,
}

fn hhmm(m: u32) -> String {
    format!("{:02}:{:02}", m / 60, m % 60)
}

fn stamp(day: NaiveDate, m: u32) -> Option<i64> {
    Local.from_local_datetime(&day.and_hms_opt(m / 60, m % 60, 0)?).earliest().map(|t| t.timestamp())
}

/// A button with the date that opens a month to pick a day from.
fn date_pick(ui: &mut Ui, pal: Pal, id: &str, day: &mut NaiveDate) {
    let resp = ui.add(egui::Button::new(egui::RichText::new(format!("{}  {}", icon::CALENDAR, day.format("%a, %b %-d, %Y"))).font(font(14.0)).color(pal.text)).min_size(vec2(196.0, 32.0)));
    let month_id = Id::new((id, "month"));
    if !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp)) {
        ui.data_mut(|d| d.insert_temp(month_id, day.with_day(1).unwrap_or(*day)));
    }
    egui::Popup::menu(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        let mut month: NaiveDate = ui.data(|d| d.get_temp(month_id)).unwrap_or(*day);
        let today = Local::now().date_naive();
        ui.horizontal(|ui| {
            if ui.add(egui::Button::new(egui::RichText::new(icon::BACK).font(font(12.0))).frame(false)).on_hover_text("Previous month").clicked() {
                month = month.checked_sub_months(chrono::Months::new(1)).unwrap_or(month);
            }
            ui.add_sized(vec2(150.0, 24.0), egui::Label::new(egui::RichText::new(month.format("%B %Y").to_string()).font(bold(14.0)).color(pal.text)));
            if ui.add(egui::Button::new(egui::RichText::new(icon::FORWARD).font(font(12.0))).frame(false)).on_hover_text("Next month").clicked() {
                month = month.checked_add_months(chrono::Months::new(1)).unwrap_or(month);
            }
        });
        ui.data_mut(|d| d.insert_temp(month_id, month));
        // Sunday first, as in Israel and the US
        egui::Grid::new((id, "days")).spacing(vec2(2.0, 2.0)).show(ui, |ui| {
            for d in ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"] {
                ui.add_sized(vec2(30.0, 20.0), egui::Label::new(egui::RichText::new(d).font(font(12.0)).color(pal.dim)));
            }
            ui.end_row();
            let lead = month.weekday().num_days_from_sunday();
            for _ in 0..lead {
                ui.add_sized(vec2(30.0, 28.0), egui::Label::new(""));
            }
            let mut d = month;
            let mut col = lead;
            while d.month() == month.month() {
                let on = d == *day;
                let past = d < today;
                let t = egui::RichText::new(d.day().to_string()).font(font(13.0)).color(if on { Color32::WHITE } else if past { pal.dim } else { pal.text });
                let mut b = egui::Button::new(t).min_size(vec2(30.0, 28.0)).corner_radius(14.0);
                b = if on { b.fill(pal.accent) } else { b.frame(false) };
                let r = ui.add_enabled(!past, b);
                if d == today && !on {
                    ui.painter().circle_stroke(r.rect.center(), 13.0, Stroke::new(1.0, pal.accent));
                }
                if r.clicked() {
                    *day = d;
                    ui.close();
                }
                col += 1;
                if col % 7 == 0 {
                    ui.end_row();
                }
                d = d.succ_opt().unwrap_or(d);
                if d.day() == 1 {
                    break;
                }
            }
        });
    });
}

/// A list of times, every quarter of an hour.
fn time_pick(ui: &mut Ui, pal: Pal, id: &str, m: &mut u32) {
    let popup = Id::new((id, "open"));
    egui::ComboBox::from_id_salt(id).selected_text(egui::RichText::new(format!("{}  {}", icon::CLOCK, hhmm(*m))).font(font(14.0)).color(pal.text)).width(104.0).height(260.0).show_ui(ui, |ui| {
        let first = just_opened(ui.ctx(), popup);
        for t in (0..24 * 60).step_by(15) {
            let r = ui.selectable_value(m, t, hhmm(t));
            if first && t == *m - *m % 15 {
                r.scroll_to_me(Some(egui::Align::Center));
            }
        }
    });
}

// ------------------------------------------------------------------ sticker

/// A sticker made from a picture: the whole picture fitted in, and the middle cut square.
pub(super) struct Made {
    chat: String,
    result: Result<[(Vec<u8>, egui::ColorImage); 2], String>,
}

/// Attach → New sticker, once the picture is made into one.
pub(super) struct StickerDlg {
    chat: String,
    fill: bool,
    made: [(Vec<u8>, TextureHandle); 2],
}

impl App {
    // -------------------------------------------------------------- camera

    pub(super) fn open_camera(&mut self, chat: &str) {
        let cam = crate::camera::Camera::photo(self.wake.clone());
        self.snap = Some(Snap { chat: chat.to_string(), cam, tex: None, last: None });
    }

    /// Attach → Camera: what the webcam sees, and the button that takes the photo (or Space).
    /// The photo then waits in the usual send preview for a caption, or view once.
    pub(super) fn snap_ui(&mut self, ctx: &egui::Context) {
        let pal = self.pal;
        let Some(s) = self.snap.as_mut() else { return };
        if self.open.as_deref() != Some(s.chat.as_str()) {
            self.snap = None;
            return;
        }
        // nothing else takes the keys meanwhile
        ctx.memory_mut(|m| m.stop_text_input());
        let mut take = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Space) || i.consume_key(egui::Modifiers::NONE, Key::Enter));
        if let Ok(cam) = &s.cam {
            if let Ok(mut p) = cam.preview.lock() {
                let seq = p.seq;
                if s.tex.as_ref().is_none_or(|(n, _)| *n != seq) {
                    if let Some(img) = p.img.take() {
                        match &mut s.tex {
                            Some((n, t)) => {
                                t.set(img.clone(), TextureOptions::LINEAR);
                                *n = seq;
                            }
                            None => s.tex = Some((seq, ctx.load_texture("snap", img.clone(), TextureOptions::LINEAR))),
                        }
                        s.last = Some(img);
                    }
                }
            }
        }
        let tex = s.tex.as_ref().map(|t| t.1.clone());
        let err = s.cam.as_ref().err().cloned();
        let ready = s.last.is_some();
        let mut cancel = false;
        let screen_h = ctx.content_rect().height();
        let close = Self::modal(pal, ctx, "snap", 640.0, |ui| {
            title(ui, pal, "Take photo");
            let w = ui.available_width();
            match &tex {
                Some(t) => {
                    let sz = t.size_vec2();
                    let k = (w / sz.x).min((screen_h - 300.0).max(160.0) / sz.y);
                    ui.vertical_centered(|ui| ui.add(egui::Image::new((t.id(), sz * k)).corner_radius(8.0)));
                }
                None => {
                    let (r, _) = ui.allocate_exact_size(vec2(w, (w * 0.5625).min((screen_h - 300.0).max(160.0))), Sense::hover());
                    ui.painter().rect_filled(r, 8.0, Color32::from_gray(18));
                    ui.painter().text(r.center() - vec2(0.0, 16.0), Align2::CENTER_CENTER, icon::CAMERA, font(30.0), Color32::from_gray(150));
                    let msg = err.clone().unwrap_or_else(|| "Starting the camera…".into());
                    let g = ui.painter().layout(msg, font(13.5), Color32::from_gray(200), r.width() - 60.0);
                    ui.painter().galley(pos2(r.center().x - g.size().x / 2.0, r.center().y + 12.0), g, Color32::WHITE);
                }
            }
            ui.add_space(12.0);
            let (row, _) = ui.allocate_exact_size(vec2(w, 60.0), Sense::hover());
            let c = row.center();
            let resp = ui.interact(Rect::from_center_size(c, vec2(58.0, 58.0)), Id::new("snap-shutter"), Sense::click());
            let g = hov(ui, &resp);
            let p = ui.painter();
            p.circle_filled(c, 28.0, if ready { pal.accent.lerp_to_gamma(Color32::WHITE, g * 0.15) } else { pal.selected });
            p.circle_stroke(c, 23.0, Stroke::new(2.0, Color32::WHITE.gamma_multiply(if ready { 0.9 } else { 0.4 })));
            p.text(c, Align2::CENTER_CENTER, icon::CAMERA, font(19.0), Color32::WHITE);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Take photo (Space)").clicked() {
                take = true;
            }
            let cr = Rect::from_min_size(pos2(row.right() - 80.0, c.y - 17.0), vec2(80.0, 34.0));
            if ui.put(cr, egui::Button::new(egui::RichText::new("Cancel").font(font(14.0))).frame(false)).clicked() {
                cancel = true;
            }
        });
        if take && ready {
            let Some(s) = self.snap.take() else { return };
            if let Some(img) = s.last {
                let img = unmirror(img);
                self.stage_async(move || media::stage_photo(&img));
            }
        } else if close || cancel {
            self.snap = None;
            self.focus_composer = true;
        }
    }

    // -------------------------------------------------------------- location

    pub(super) fn open_location(&mut self, chat: &str) {
        let l = LocDlg { chat: chat.to_string(), query: String::new(), results: vec![], place: None, map: None, busy: None, error: None, ask: 0, focus: true };
        self.dialog = Some(Dialog::Location(Box::new(l)));
    }

    fn place_job(&self, f: impl FnOnce() -> PlaceMsg + Send + 'static) {
        let out = self.place_msgs.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let m = f();
            out.lock().unwrap().push(m);
            wake();
        });
    }

    /// Picks the place: shows it and fetches its map.
    fn pick_place(&self, l: &mut LocDlg, p: Place) {
        l.ask += 1;
        l.map = None;
        l.error = None;
        l.busy = Some("Loading the map…");
        let (ask, q) = (l.ask, p.clone());
        l.place = Some(p);
        self.place_job(move || {
            let r = crate::place::map(&q, MAP_W, MAP_H).map(|img| {
                let small = image::imageops::thumbnail(&img, 300, 130);
                let shown = egui::ColorImage::from_rgb([img.width() as usize, img.height() as usize], img.as_raw());
                (shown, crate::place::thumb(&small))
            });
            PlaceMsg::Map(ask, r)
        });
    }

    /// Answers from the location workers, into the dialog (if it's still open).
    pub(super) fn poll_places(&mut self, ctx: &egui::Context) {
        let msgs: Vec<PlaceMsg> = std::mem::take(&mut *self.place_msgs.lock().unwrap());
        if msgs.is_empty() {
            return;
        }
        let Some(Dialog::Location(mut l)) = self.dialog.take() else { return };
        for m in msgs {
            match m {
                PlaceMsg::Here(a, r) if a == l.ask => match r {
                    Ok(p) => self.pick_place(&mut l, p),
                    Err(e) => {
                        l.busy = None;
                        l.error = Some(e);
                    }
                },
                PlaceMsg::Found(a, r) if a == l.ask => {
                    l.busy = None;
                    match r {
                        Ok(v) if v.is_empty() => l.error = Some("Nothing found. Try other words, or paste a map link.".into()),
                        Ok(v) if v.len() == 1 && v[0].name.is_empty() => self.pick_place(&mut l, v[0].clone()),
                        Ok(v) => l.results = v,
                        Err(e) => l.error = Some(e),
                    }
                }
                PlaceMsg::Map(a, r) if a == l.ask => {
                    l.busy = None;
                    match r {
                        Ok((img, jpg)) => l.map = Some((ctx.load_texture("place-map", img, TextureOptions::LINEAR), jpg)),
                        // the place still goes, without its little map
                        Err(e) => log::warn!("map: {e}"),
                    }
                }
                _ => {}
            }
        }
        self.dialog = Some(Dialog::Location(l));
    }

    /// Attach → Location: where you are, a place you search for, or a map link you paste.
    pub(super) fn location_dialog(&mut self, ctx: &egui::Context, mut l: Box<LocDlg>) -> Option<Box<LocDlg>> {
        let pal = self.pal;
        let (mut search, mut here, mut chosen, mut send, mut cancel) = (false, false, None, false, false);
        let close = Self::modal(pal, ctx, "location", MAP_W as f32, |ui| {
            title(ui, pal, "Send location");
            let (te, _) = bidi::text_edit(ui, &mut l.query, font(14.0), false, "place-query", |t| t.hint_text("Search for a place, or paste a map link").desired_width(f32::INFINITY));
            if l.focus {
                te.request_focus();
                l.focus = false;
            }
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            if te.lost_focus() && enter && !l.query.trim().is_empty() {
                search = true;
            } else if enter && l.place.is_some() {
                // Enter anywhere else sends the place picked
                send = true;
            }
            ui.add_space(6.0);
            // your own location, as at the top of the phone's list
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
            hover_rect(ui, &resp, r, 8.0, pal.hover);
            let c = pos2(r.left() + 22.0, r.center().y);
            ui.painter().circle_filled(c, 16.0, theme::hex(0x1fa855));
            ui.painter().text(c, Align2::CENTER_CENTER, icon::TARGET, font(15.0), Color32::WHITE);
            ui.painter().text(pos2(r.left() + 48.0, r.center().y), Align2::LEFT_CENTER, "Use your current location", font(14.5), pal.text);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Asks Windows where this PC is").clicked() {
                here = true;
            }
            if !l.results.is_empty() {
                egui::ScrollArea::vertical().id_salt("place-results").max_height(196.0).show(ui, |ui| {
                    for (i, p) in l.results.iter().enumerate() {
                        let w = ui.available_width();
                        let (r, resp) = ui.allocate_exact_size(vec2(w, 48.0), Sense::click());
                        let on = l.place.as_ref() == Some(p);
                        if on {
                            ui.painter().rect_filled(r, 8.0, pal.selected);
                        } else {
                            hover_rect(ui, &resp, r, 8.0, pal.hover);
                        }
                        ui.painter().text(pos2(r.left() + 22.0, r.center().y), Align2::CENTER_CENTER, icon::MAP_PIN, font(15.0), pal.dim);
                        let t = bidi::galley(ui.painter(), &p.name, font(14.0), pal.text, w - 60.0, 1);
                        let a = bidi::galley(ui.painter(), &p.address, font(12.5), pal.dim, w - 60.0, 1);
                        ui.painter().galley(pos2(r.left() + 46.0, r.top() + 6.0), t, pal.text);
                        ui.painter().galley(pos2(r.left() + 46.0, r.top() + 26.0), a, pal.dim);
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            chosen = Some(i);
                        }
                    }
                });
            }
            if let Some(e) = &l.error {
                ui.add_space(4.0);
                ui.label(egui::RichText::new(e).font(font(13.0)).color(pal.danger));
            }
            if let Some(p) = l.place.as_mut() {
                ui.add_space(8.0);
                let (r, _) = ui.allocate_exact_size(vec2(MAP_W as f32, MAP_H as f32), Sense::hover());
                match &l.map {
                    Some((t, _)) => {
                        ui.painter().add(egui::epaint::RectShape::filled(r, 8.0, Color32::WHITE).with_texture(t.id(), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))));
                        // OpenStreetMap asks for its name on its maps
                        let g = ui.painter().layout_no_wrap("© OpenStreetMap".into(), font(10.5), Color32::from_gray(40));
                        let at = r.right_bottom() - g.size() - vec2(6.0, 3.0);
                        ui.painter().rect_filled(Rect::from_min_size(at - vec2(3.0, 1.0), g.size() + vec2(6.0, 2.0)), 3.0, Color32::from_white_alpha(190));
                        ui.painter().galley(at, g, Color32::BLACK);
                    }
                    None => {
                        ui.painter().rect_filled(r, 8.0, pal.selected);
                        if let Some(b) = l.busy {
                            ui.painter().text(r.center() + vec2(0.0, 26.0), Align2::CENTER_CENTER, b, font(13.0), pal.dim);
                        }
                    }
                }
                // the place (a ring of how sure Windows is, for where you are)
                let at = r.center();
                ui.painter().circle_filled(at + vec2(0.0, 1.0), 11.0, Color32::from_black_alpha(70));
                ui.painter().circle_filled(at, 10.0, Color32::WHITE);
                ui.painter().circle_filled(at, 7.0, theme::hex(0xea4335));
                ui.add_space(8.0);
                bidi::text_edit(ui, &mut p.name, font(14.0), false, "place-name", |t| t.hint_text("Name (optional)").desired_width(f32::INFINITY));
                let sub = if !p.address.is_empty() {
                    p.address.clone()
                } else if p.accuracy > 0.0 {
                    format!("{}  ·  accurate to {} m", p.coords(), p.accuracy.round())
                } else {
                    p.coords()
                };
                ui.label(bidi::label(ui, &sub, font(12.5), pal.dim, MAP_W as f32, 2));
            } else if let Some(b) = l.busy {
                ui.add_space(4.0);
                dim(ui, pal, b);
            }
            ui.add_space(12.0);
            let (s, c) = buttons(ui, pal, "Send", l.place.is_some(), None);
            send |= s;
            cancel = c;
        });
        if here {
            l.ask += 1;
            l.place = None;
            l.map = None;
            l.error = None;
            l.busy = Some("Finding where you are…");
            let ask = l.ask;
            self.place_job(move || PlaceMsg::Here(ask, crate::place::here()));
        }
        if search {
            let q = l.query.trim().to_string();
            l.ask += 1;
            l.error = None;
            l.results.clear();
            let ask = l.ask;
            if let Some(p) = crate::place::parse(&q) {
                self.pick_place(&mut l, p);
            } else {
                let link = crate::place::is_link(&q);
                l.busy = Some(if link { "Opening the link…" } else { "Searching…" });
                self.place_job(move || PlaceMsg::Found(ask, if link { crate::place::resolve(&q).map(|p| vec![p]) } else { crate::place::search(&q) }));
            }
        }
        if let Some(i) = chosen {
            let p = l.results[i].clone();
            self.pick_place(&mut l, p);
        }
        if send {
            if let Some(p) = l.place.take() {
                let thumb = l.map.take().map(|m| m.1).unwrap_or_default();
                self.send_location(l.chat.clone(), p, thumb);
            }
            self.focus_composer = true;
            return None;
        }
        if close || cancel {
            self.focus_composer = true;
            return None;
        }
        Some(l)
    }

    fn send_location(&mut self, chat: String, p: Place, thumb: Vec<u8>) {
        let msg = crate::net::location_message(&p, thumb);
        let live = !self.demo && self.conn.is_some();
        let id = match self.conn.as_ref().filter(|_| live) {
            Some(c) => match c.new_id() {
                Some(id) => id,
                None => {
                    self.notice("Sending a location needs a connection.");
                    return;
                }
            },
            None => format!("DEMOLOC{}", now()),
        };
        let Some(Item::New(mut m)) = crate::net::convert(&msg, id.clone(), true, String::new(), String::new(), now()) else { return };
        m.status = if live { Status::Pending } else { Status::Delivered };
        self.store.chat(&chat).upsert(m);
        self.store.dirty = true;
        self.stick_bottom = true;
        if live {
            self.pending_sends.insert(id.clone());
            let eph = self.store.chats.get(&chat).map_or(0, |c| c.ephemeral);
            if let Some(c) = &self.conn {
                c.send_raw(chat, id, msg, eph);
            }
        }
    }

    // -------------------------------------------------------------- event

    pub(super) fn open_event(&mut self, chat: &str) {
        // the next full hour
        let now = Local::now() + chrono::Duration::minutes(60);
        let (day, start) = (now.date_naive(), now.hour() * 60);
        let e = EventDlg { chat: chat.to_string(), name: String::new(), description: String::new(), day, start, end: None, place: String::new(), focus: true };
        self.dialog = Some(Dialog::Event(Box::new(e)));
    }

    /// Attach → Event: a name, when, where and what; people answer on their phones.
    pub(super) fn event_dialog(&mut self, ctx: &egui::Context, mut e: Box<EventDlg>) -> Option<Box<EventDlg>> {
        let pal = self.pal;
        let (mut send, mut cancel) = (false, false);
        let start = stamp(e.day, e.start);
        let end = e.end.and_then(|(d, m)| stamp(d, m));
        let problem = if start.is_none_or(|s| s < now() - 60) {
            Some("That time has passed")
        } else if e.end.is_some() && end.is_none_or(|x| Some(x) <= start) {
            Some("The end must be after the start")
        } else {
            None
        };
        let ok = !e.name.trim().is_empty() && problem.is_none();
        let close = Self::modal_at(pal, ctx, "event", 440.0, egui::Order::Foreground, |ui| {
            title(ui, pal, "Create event");
            let (te, _) = bidi::text_edit(ui, &mut e.name, font(15.0), false, "event-name", |t| t.hint_text("Event name").desired_width(f32::INFINITY).char_limit(256));
            if e.focus {
                te.request_focus();
                e.focus = false;
            }
            ui.add_space(6.0);
            bidi::text_edit(ui, &mut e.description, font(14.0), true, "event-desc", |t| t.hint_text("Description (optional)").desired_rows(2).desired_width(f32::INFINITY).char_limit(2048));
            ui.add_space(10.0);
            dim(ui, pal, "Starts");
            ui.horizontal(|ui| {
                let before = e.day;
                date_pick(ui, pal, "event-day", &mut e.day);
                time_pick(ui, pal, "event-start", &mut e.start);
                // the end moves along with the start
                if let Some((d, _)) = e.end.as_mut() {
                    if *d < e.day || (before != e.day && *d == before) {
                        *d = e.day;
                    }
                }
            });
            ui.add_space(6.0);
            let mut has_end = e.end.is_some();
            if check(ui, &mut has_end, "End time").changed() {
                e.end = has_end.then(|| if e.start + 60 < 24 * 60 { (e.day, e.start + 60) } else { (e.day.succ_opt().unwrap_or(e.day), (e.start + 60) % (24 * 60)) });
            }
            if let Some((d, m)) = e.end.as_mut() {
                ui.horizontal(|ui| {
                    date_pick(ui, pal, "event-end-day", d);
                    time_pick(ui, pal, "event-end", m);
                });
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(icon::MAP_PIN).font(font(15.0)).color(pal.dim));
                bidi::text_edit(ui, &mut e.place, font(14.0), false, "event-place", |t| t.hint_text("Location (optional)").desired_width(f32::INFINITY));
            });
            ui.add_space(14.0);
            (send, cancel) = buttons(ui, pal, "Send", ok, problem);
        });
        if send && ok {
            let ev = NewEvent { name: e.name.trim().to_string(), description: e.description.trim().to_string(), start: start.unwrap_or_default(), end, place: e.place.trim().to_string() };
            self.send_event(e.chat.clone(), ev);
            self.focus_composer = true;
            return None;
        }
        if close || cancel {
            self.focus_composer = true;
            return None;
        }
        Some(e)
    }

    fn send_event(&mut self, chat: String, ev: NewEvent) {
        self.stick_bottom = true;
        match self.conn.as_ref().filter(|_| !self.demo) {
            Some(c) => c.create_event(chat, ev),
            None => {
                if let Some(Item::New(mut m)) = crate::net::convert(&ev.message(), format!("DEMOEVT{}", now()), true, String::new(), String::new(), now()) {
                    m.status = Status::Delivered;
                    self.store.chat(&chat).upsert(m);
                    self.store.dirty = true;
                }
            }
        }
    }

    // -------------------------------------------------------------- sticker

    /// Attach → New sticker: pick a picture; it's made into a sticker off the UI thread.
    pub(super) fn new_sticker(&mut self, chat: &str) {
        let owner = crate::sys::own_window();
        let out = self.sticker_made.clone();
        let wake = self.wake.clone();
        let chat = chat.to_string();
        std::thread::spawn(move || {
            let Some(path) = crate::sys::pick_photo(owner) else { return };
            let result = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| Ok([media::make_sticker(&b, false)?, media::make_sticker(&b, true)?]));
            *out.lock().unwrap() = Some(Made { chat, result });
            wake();
        });
    }

    pub(super) fn poll_sticker(&mut self, ctx: &egui::Context) {
        let Some(m) = self.sticker_made.lock().unwrap().take() else { return };
        match m.result {
            Ok([(a, ia), (b, ib)]) => {
                let made = [(a, ctx.load_texture("sticker-fit", ia, TextureOptions::LINEAR)), (b, ctx.load_texture("sticker-fill", ib, TextureOptions::LINEAR))];
                ctx.memory_mut(|m| m.stop_text_input());
                self.dialog = Some(Dialog::Sticker(Box::new(StickerDlg { chat: m.chat, fill: false, made })));
            }
            Err(e) => self.notice(format!("Couldn't make a sticker: {e}")),
        }
    }

    /// The new sticker on a see-through checkerboard: the whole picture, or its middle square.
    pub(super) fn sticker_dialog(&mut self, ctx: &egui::Context, mut s: Box<StickerDlg>) -> Option<Box<StickerDlg>> {
        let pal = self.pal;
        let (mut send, mut cancel) = (false, false);
        let send_key = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
        let close = Self::modal(pal, ctx, "new-sticker", 360.0, |ui| {
            title(ui, pal, "New sticker");
            let w = ui.available_width();
            let side = 256.0;
            let (row, _) = ui.allocate_exact_size(vec2(w, side), Sense::hover());
            let r = Rect::from_center_size(row.center(), vec2(side, side));
            let p = ui.painter();
            let cell = 16.0;
            p.rect_filled(r, 8.0, if pal.dark { Color32::from_gray(58) } else { Color32::from_gray(236) });
            for y in 0..(side / cell) as i32 {
                for x in 0..(side / cell) as i32 {
                    if (x + y) % 2 == 0 {
                        let c = Rect::from_min_size(r.min + vec2(x as f32 * cell, y as f32 * cell), vec2(cell, cell));
                        p.rect_filled(c, 0.0, if pal.dark { Color32::from_gray(70) } else { Color32::from_gray(250) });
                    }
                }
            }
            let t = &s.made[s.fill as usize].1;
            p.image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space((w - 268.0).max(0.0) / 2.0);
                for (fill, label) in [(false, "Whole picture"), (true, "Fill the square")] {
                    let on = s.fill == fill;
                    let b = egui::Button::new(egui::RichText::new(label).font(font(13.5)).color(if on { pal.accent } else { pal.text })).min_size(vec2(130.0, 30.0)).corner_radius(15.0);
                    let b = if on { b.fill(pal.selected).stroke(Stroke::new(1.0, pal.accent)) } else { b };
                    if ui.add(b).clicked() {
                        s.fill = fill;
                    }
                }
            });
            ui.add_space(14.0);
            (send, cancel) = buttons(ui, pal, "Send", true, None);
        });
        if send || send_key {
            let bytes = &s.made[s.fill as usize].0;
            let hash = media::sha256_hex(bytes);
            if let Err(e) = std::fs::write(media::sticker_path(&hash), bytes) {
                self.notice(format!("Couldn't keep the sticker: {e}"));
                return Some(s);
            }
            self.run(ctx, Action::SendSticker(s.chat.clone(), hash));
            self.focus_composer = true;
            return None;
        }
        if close || cancel {
            self.focus_composer = true;
            return None;
        }
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_photo_is_the_mirror_flipped_back() {
        let px = vec![Color32::RED, Color32::GREEN, Color32::BLUE, Color32::WHITE, Color32::BLACK, Color32::YELLOW];
        let img = unmirror(egui::ColorImage::new([3, 2], px));
        assert_eq!(img.pixels(), &[Color32::BLUE, Color32::GREEN, Color32::RED, Color32::YELLOW, Color32::BLACK, Color32::WHITE][..]);
    }

    #[test]
    fn event_times_and_labels() {
        assert_eq!(hhmm(9 * 60 + 5), "09:05");
        let d = NaiveDate::from_ymd_opt(2027, 3, 1).unwrap();
        assert_eq!(stamp(d, 60).unwrap() - stamp(d, 0).unwrap(), 3600);
    }
}
