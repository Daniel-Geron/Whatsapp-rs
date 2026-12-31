//! Colors, fonts (Windows system fonts) and egui style.

use egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
    Theme,
};
use std::path::PathBuf;
use std::sync::Arc;

/// Segoe Fluent Icons / Segoe MDL2 Assets code points (ship with Windows).
pub mod icon {
    pub const ADD: &str = "\u{E710}";
    pub const DELETE: &str = "\u{E74D}";
    pub const EDIT: &str = "\u{E70F}";
    pub const CLOSE: &str = "\u{E711}";
    pub const PIN: &str = "\u{E718}";
    pub const COPY: &str = "\u{E8C8}";
    pub const SEARCH: &str = "\u{E721}";
    pub const SEND: &str = "\u{E724}";
    pub const EMOJI: &str = "\u{E76E}";
    pub const BACK: &str = "\u{E72B}";
    pub const DOWN: &str = "\u{E70D}";
    pub const UP: &str = "\u{E70E}";
    pub const MUTE: &str = "\u{E74F}";
    pub const BELL: &str = "\u{E767}";
    pub const ARCHIVE: &str = "\u{E7B8}";
    pub const REPLY: &str = "\u{E97A}";
    pub const DOWNLOAD: &str = "\u{E896}";
    pub const DOC: &str = "\u{E8A5}";
    pub const MIC: &str = "\u{E720}";
    pub const PHOTO: &str = "\u{EB9F}";
    pub const VIDEO: &str = "\u{E714}";
    pub const PLAY: &str = "\u{E768}";
    pub const CONTACT: &str = "\u{E77B}";
    pub const STICKER: &str = "\u{E899}";
    pub const CLOCK: &str = "\u{E823}";
    pub const PEOPLE: &str = "\u{E716}";
    pub const OPEN: &str = "\u{E8A7}";
    pub const PAUSE: &str = "\u{E769}";
    pub const STAR: &str = "\u{E734}";
    pub const STAR_FILL: &str = "\u{E735}";
    pub const HEART: &str = "\u{EB51}";
    pub const HEART_FILL: &str = "\u{EB52}";
    pub const CLEAR: &str = "\u{E894}";
    pub const FORWARD: &str = "\u{E72A}";
    pub const BLOCK: &str = "\u{E8F8}";
    pub const EXIT: &str = "\u{E7E8}";
    pub const CHECK: &str = "\u{E73E}";
    pub const INFO: &str = "\u{E946}";
    pub const TIMER: &str = "\u{E916}";
    pub const ADD_PERSON: &str = "\u{E8FA}";
    pub const POLL: &str = "\u{E9D2}";
    pub const RETRY: &str = "\u{E72C}";
    pub const PHONE: &str = "\u{E717}";
    pub const HANGUP: &str = "\u{E778}";
    pub const LOCK: &str = "\u{E72E}";
    pub const CAMERA: &str = "\u{E722}";
    pub const AUDIO: &str = "\u{E8D6}";
    pub const MAP_PIN: &str = "\u{ECAF}";
    pub const CALENDAR: &str = "\u{E787}";
    pub const TARGET: &str = "\u{E81D}";
}

#[derive(Clone, Copy)]
pub struct Pal {
    pub dark: bool,
    /// chat list / side panels
    pub panel: Color32,
    /// headers and the composer bar
    pub header: Color32,
    /// behind the message bubbles
    pub chat_bg: Color32,
    pub bubble_in: Color32,
    pub bubble_out: Color32,
    pub line: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub field: Color32,
    pub tick_read: Color32,
    pub danger: Color32,
    pub quote_bg: Color32,
    pub system: Color32,
}

pub const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub fn pal(dark: bool) -> Pal {
    if dark {
        Pal {
            dark,
            panel: hex(0x111b21),
            header: hex(0x202c33),
            chat_bg: hex(0x0b141a),
            bubble_in: hex(0x202c33),
            bubble_out: hex(0x005c4b),
            line: hex(0x222d34),
            text: hex(0xe9edef),
            dim: hex(0x8696a0),
            accent: hex(0x00a884),
            on_accent: hex(0x111b21),
            hover: hex(0x202c33),
            selected: hex(0x2a3942),
            field: hex(0x202c33),
            tick_read: hex(0x53bdeb),
            danger: hex(0xf15c6d),
            quote_bg: Color32::from_rgba_unmultiplied(0, 0, 0, 70),
            system: hex(0x182229),
        }
    } else {
        Pal {
            dark,
            panel: hex(0xffffff),
            header: hex(0xf0f2f5),
            chat_bg: hex(0xefeae2),
            bubble_in: hex(0xffffff),
            bubble_out: hex(0xd9fdd3),
            line: hex(0xe9edef),
            text: hex(0x111b21),
            dim: hex(0x667781),
            accent: hex(0x00a884),
            on_accent: hex(0xffffff),
            hover: hex(0xf5f6f6),
            selected: hex(0xf0f2f5),
            field: hex(0xf0f2f5),
            tick_read: hex(0x53bdeb),
            danger: hex(0xea0038),
            quote_bg: Color32::from_rgba_unmultiplied(0, 0, 0, 16),
            system: hex(0xffffff),
        }
    }
}

/// Colors WhatsApp uses for sender names in groups.
pub fn name_color(key: &str, dark: bool) -> Color32 {
    const DARK: [u32; 12] = [
        0x53bdeb, 0xfc9775, 0xa5b337, 0xd88deb, 0x06cf9c, 0xffbc38, 0xff72a1, 0x7f66ff, 0x25d366, 0xe26ab6, 0x42c7b8, 0xfa6533,
    ];
    const LIGHT: [u32; 12] = [
        0x1f7aec, 0xc4532d, 0x5e6b14, 0xa62c71, 0x027eb5, 0xb4876e, 0xd42a66, 0x5f66cd, 0x1fa855, 0xa52c71, 0x0c8fa1, 0xc83e0a,
    ];
    let h = key.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    let i = h as usize % 12;
    hex(if dark { DARK[i] } else { LIGHT[i] })
}

/// Avatar background for a chat without a picture.
pub fn avatar_color(key: &str) -> Color32 {
    const C: [u32; 10] = [0x6b7c85, 0x00a884, 0x53bdeb, 0xd88deb, 0xfc9775, 0x7f66ff, 0x42c7b8, 0xe26ab6, 0xa5b337, 0xffbc38];
    let h = key.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    hex(C[h as usize % C.len()])
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

pub fn font(size: f32) -> FontId {
    FontId::proportional(size)
}

fn fonts_dir() -> PathBuf {
    let win = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
    win.join("Fonts")
}

fn read_first(names: &[&str]) -> Option<Vec<u8>> {
    let dir = fonts_dir();
    names.iter().find_map(|n| std::fs::read(dir.join(n)).ok())
}

/// Uses the fonts Windows already has (Segoe UI, Segoe Fluent Icons, Segoe UI Emoji) instead
/// of bundling any.
pub fn setup_fonts(ctx: &egui::Context) {
    ctx.set_fonts(font_definitions());
    // double-clicks as fast or slow as set in Windows (egui's own limit is a hasty 0.3 s)
    let ms = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() };
    ctx.options_mut(|o| o.input_options.max_double_click_delay = f64::from(ms) / 1000.0);
}

pub fn font_definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    let regular = read_first(&["segoeui.ttf", "arial.ttf", "tahoma.ttf"]);
    let semibold = read_first(&["seguisb.ttf", "segoeuib.ttf", "arialbd.ttf"]);
    let icons = read_first(&["SegoeIcons.ttf", "segmdl2.ttf"]);
    let emoji = read_first(&["seguiemj.ttf"]);
    let symbols = read_first(&["seguisym.ttf"]);
    // CJK, Thai, Devanagari… are not in Segoe UI; Arial Unicode-ish fallbacks
    let extra = read_first(&["Nirmala.ttc", "nirmala.ttf"]);

    let mut prop = vec![];
    let mut boldf = vec![];
    if let Some(b) = regular {
        fonts.font_data.insert("ui".into(), Arc::new(FontData::from_owned(b)));
        prop.push("ui".to_string());
    }
    if let Some(b) = semibold {
        fonts.font_data.insert("ui-bold".into(), Arc::new(FontData::from_owned(b)));
        boldf.push("ui-bold".to_string());
    } else {
        boldf.extend(prop.clone());
    }
    for (name, data) in [("icons", icons), ("emoji", emoji), ("symbols", symbols), ("extra", extra)] {
        if let Some(b) = data {
            fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(b)));
            prop.push(name.into());
            boldf.push(name.into());
        }
    }
    fonts.families.insert(FontFamily::Proportional, prop.clone());
    // `code` and ```blocks``` in messages
    let mut mono = vec![];
    if let Some(b) = read_first(&["consola.ttf", "cour.ttf"]) {
        // Consolas sits higher than Segoe UI on a shared line: lower it onto the same
        // baseline (measured by bidi::tests::mono_baseline, which prints the offset)
        let tweak = egui::epaint::text::FontTweak { y_offset_factor: 0.17, ..Default::default() };
        fonts.font_data.insert("mono".into(), Arc::new(FontData::from_owned(b).tweak(tweak)));
        mono.push("mono".to_string());
    }
    mono.extend(prop.iter().cloned());
    fonts.families.insert(FontFamily::Monospace, mono);
    fonts.families.insert(FontFamily::Name("bold".into()), boldf);
    fonts
}

pub fn setup_style(ctx: &egui::Context) {
    for theme in [Theme::Light, Theme::Dark] {
        let p = pal(theme == Theme::Dark);
        ctx.style_mut_of(theme, |s| {
            s.text_styles = [
                (TextStyle::Small, font(11.5)),
                (TextStyle::Body, font(14.5)),
                (TextStyle::Button, font(14.5)),
                (TextStyle::Heading, font(20.0)),
                (TextStyle::Monospace, font(13.0)),
            ]
            .into();
            s.spacing.item_spacing = egui::vec2(8.0, 6.0);
            s.spacing.button_padding = egui::vec2(12.0, 6.0);
            s.spacing.interact_size.y = 30.0;
            s.spacing.scroll = egui::style::ScrollStyle::floating();
            let v = &mut s.visuals;
            v.panel_fill = p.panel;
            v.window_fill = if p.dark { hex(0x233138) } else { hex(0xffffff) };
            v.extreme_bg_color = p.field;
            v.faint_bg_color = p.hover;
            v.hyperlink_color = if p.dark { hex(0x53bdeb) } else { hex(0x027eb5) };
            v.selection.bg_fill = if p.dark { hex(0x0a5a4a) } else { hex(0xb8e6d6) };
            v.selection.stroke = Stroke::new(1.0, p.accent);
            v.text_cursor.stroke = Stroke::new(2.0, p.accent);
            v.window_corner_radius = CornerRadius::same(10);
            v.menu_corner_radius = CornerRadius::same(8);
            v.window_stroke = Stroke::new(1.0, p.line);
            v.popup_shadow = egui::epaint::Shadow { offset: [0, 2], blur: 10, spread: 0, color: Color32::from_black_alpha(60) };
            v.window_shadow = egui::epaint::Shadow { offset: [0, 4], blur: 20, spread: 0, color: Color32::from_black_alpha(80) };
            v.override_text_color = None;
            for w in [
                &mut v.widgets.noninteractive,
                &mut v.widgets.inactive,
                &mut v.widgets.hovered,
                &mut v.widgets.active,
                &mut v.widgets.open,
            ] {
                w.corner_radius = CornerRadius::same(8);
            }
            v.widgets.noninteractive.fg_stroke.color = p.text;
            v.widgets.noninteractive.bg_stroke.color = p.line;
            v.widgets.inactive.fg_stroke.color = p.text;
            v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            v.widgets.inactive.bg_fill = p.hover;
            v.widgets.inactive.bg_stroke = Stroke::NONE;
            v.widgets.hovered.weak_bg_fill = p.hover;
            v.widgets.hovered.bg_fill = p.hover;
            v.widgets.hovered.bg_stroke = Stroke::NONE;
            v.widgets.hovered.fg_stroke.color = p.text;
            v.widgets.active.weak_bg_fill = p.selected;
            v.widgets.active.bg_fill = p.selected;
            v.widgets.active.fg_stroke.color = p.text;
            v.widgets.open.weak_bg_fill = p.hover;
            v.widgets.open.fg_stroke.color = p.text;
        });
    }
}
