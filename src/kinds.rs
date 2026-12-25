//! The less common kinds of WhatsApp messages: contacts, locations, invitations, what
//! businesses send (buttons, lists, products, orders), payments, calls and so on.
//!
//! Each becomes text plus [`Card`]s: boxes with a picture, a title and buttons. Everything in
//! them is chosen by the sender, so links are only ever opened if they're web links
//! (`links::open` checks) and nothing is done without a click.

use crate::store::{Card, CardAct, CardButton, Kind};
use waproto::whatsapp as wa;
use whatsapp_rust::protobuf::MessageField;
use whatsapp_rust::waproto;

/// A message of one of these kinds.
#[derive(Default)]
pub struct Extra {
    pub kind: Kind,
    pub text: String,
    pub cards: Vec<Card>,
    /// The card says it all: the text is only for previews and searching.
    pub text_in_card: bool,
    /// A photo, video or document at the top, as an ordinary message.
    pub header: Option<wa::Message>,
    /// What to send when this is forwarded, if not just the text.
    pub raw: Option<wa::Message>,
    pub ctx: Option<wa::ContextInfo>,
}

fn some(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// The parts that aren't empty, joined.
fn join(parts: &[Option<&str>], sep: &str) -> String {
    parts.iter().flatten().map(|s| s.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(sep)
}

/// "12.50 ILS" from an amount in thousandths.
fn money(amount1000: i64, currency: &str) -> String {
    let v = amount1000 as f64 / 1000.0;
    let n = if amount1000 % 1000 == 0 { format!("{v:.0}") } else { format!("{v:.2}") };
    format!("{n} {currency}").trim().to_string()
}

fn money_of(m: &wa::Money) -> String {
    let offset = f64::from(m.offset.unwrap_or(1000).max(1));
    money((m.value.unwrap_or(0) as f64 * 1000.0 / offset).round() as i64, m.currency_code.as_deref().unwrap_or(""))
}

pub(crate) fn length(secs: i64) -> String {
    if secs >= 3600 { format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60) } else { format!("{}:{:02}", secs / 60, secs % 60) }
}

fn button(label: &str, act: CardAct) -> CardButton {
    CardButton { label: label.trim().replace('\n', " "), act }
}

/// A link button. One that only copies a login code (how WhatsApp sends those) copies it.
fn url_button(label: &str, url: &str) -> CardButton {
    if url.contains("whatsapp.com/otp/") {
        if let Some(code) = url.split(['?', '&']).find_map(|p| p.strip_prefix("code=")) {
            return button(label, CardAct::Copy(code.trim_start_matches("otp").to_string()));
        }
    }
    button(label, CardAct::Open(url.to_string()))
}

fn image(i: &wa::message::ImageMessage) -> wa::Message {
    let mut m = wa::Message::default();
    m.image_message = MessageField::some(i.clone());
    m
}
fn video(v: &wa::message::VideoMessage) -> wa::Message {
    let mut m = wa::Message::default();
    m.video_message = MessageField::some(v.clone());
    m
}
fn document(d: &wa::message::DocumentMessage) -> wa::Message {
    let mut m = wa::Message::default();
    m.document_message = MessageField::some(d.clone());
    m
}

/// Reads a message of one of these kinds; None for any other.
pub fn read(m: &wa::Message) -> Option<Extra> {
    let text = |t: String| Extra { text: t, ..Default::default() };
    // photos and videos taken and sent right away
    if let Some(i) = m.instant_image_message.as_option() {
        return Some(Extra { text: i.caption.clone().unwrap_or_default(), header: Some(image(i)), ctx: i.context_info.as_option().cloned(), ..Default::default() });
    }
    if let Some(v) = m.instant_video_message.as_option() {
        return Some(Extra { text: v.caption.clone().unwrap_or_default(), header: Some(video(v)), ctx: v.context_info.as_option().cloned(), ..Default::default() });
    }
    if let Some(l) = m.location_message.as_option() {
        let title = some(&l.name).unwrap_or(if l.is_live.unwrap_or(false) { "Live location" } else { "" });
        return Some(location(l, title, l.context_info.as_option().cloned()));
    }
    if let Some(l) = m.live_location_message.as_option() {
        // (forwarded as the place it was at)
        let mut at = wa::message::LocationMessage::default();
        at.degrees_latitude = l.degrees_latitude;
        at.degrees_longitude = l.degrees_longitude;
        at.jpeg_thumbnail = l.jpeg_thumbnail.clone();
        let mut x = location(&at, "Live location", l.context_info.as_option().cloned());
        if let Some(c) = some(&l.caption) {
            x.text = format!("Live location: {c}");
            x.cards[0].sub = c.to_string();
        }
        return Some(x);
    }
    if let Some(c) = m.contact_message.as_option() {
        let card = contact(c);
        return Some(Extra {
            kind: Kind::Contact,
            text: card.title.clone(),
            cards: vec![card],
            text_in_card: true,
            raw: Some(only_contacts(m)),
            ctx: c.context_info.as_option().cloned(),
            ..Default::default()
        });
    }
    if let Some(a) = m.contacts_array_message.as_option() {
        let cards: Vec<Card> = a.contacts.iter().take(50).map(contact).collect();
        let names = cards.iter().map(|c| c.title.as_str()).collect::<Vec<_>>().join(", ");
        return Some(Extra {
            kind: Kind::Contact,
            text: if names.is_empty() { some(&a.display_name).unwrap_or("Contacts").to_string() } else { names },
            text_in_card: !cards.is_empty(),
            cards,
            raw: Some(only_contacts(m)),
            ctx: a.context_info.as_option().cloned(),
            ..Default::default()
        });
    }
    if let Some(g) = m.group_invite_message.as_option() {
        let name = some(&g.group_name).unwrap_or("a group").to_string();
        let expires = g.invite_expiration.unwrap_or(0);
        let mut card = Card { title: name.clone(), sub: "Group invitation".into(), thumb: g.jpeg_thumbnail.clone().unwrap_or_default(), person: g.jpeg_thumbnail.is_none(), jid: g.group_jid.clone().unwrap_or_default(), ..Default::default() };
        if let (Some(group), Some(code)) = (some(&g.group_jid), some(&g.invite_code)) {
            card.buttons.push(button("Join group", CardAct::Join { group: group.into(), code: code.into(), expires }));
        }
        return Some(Extra {
            text: join(&[Some(&format!("👥 Invitation to join \"{name}\"")), some(&g.caption)], "\n"),
            text_in_card: some(&g.caption).is_none(),
            cards: vec![card],
            ctx: g.context_info.as_option().cloned(),
            ..Default::default()
        });
    }
    if let Some(b) = m.buttons_message.as_option() {
        use wa::message::buttons_message::Header as H;
        let mut x = Extra { ctx: b.context_info.as_option().cloned(), ..Default::default() };
        let mut title = None;
        match &b.header {
            Some(H::Text(t)) => title = Some(t.as_str()),
            Some(H::ImageMessage(i)) => x.header = Some(image(i)),
            Some(H::VideoMessage(v)) => x.header = Some(video(v)),
            Some(H::DocumentMessage(d)) => x.header = Some(document(d)),
            _ => {}
        }
        x.text = body(title, b.content_text.as_deref(), b.footer_text.as_deref());
        let buttons = b.buttons.iter().filter_map(|b| Some(button(some(&b.button_text.as_option()?.display_text)?, CardAct::Reply))).collect();
        return Some(with_buttons(x, buttons));
    }
    if let Some(t) = m.template_message.as_option() {
        return Some(template(t));
    }
    if let Some(h) = m.highly_structured_message.as_option() {
        if let Some(t) = h.hydrated_hsm.as_option() {
            return Some(template(t));
        }
        return Some(text(h.params.join("\n")));
    }
    if let Some(i) = m.interactive_message.as_option() {
        return Some(interactive(i));
    }
    if let Some(l) = m.list_message.as_option() {
        let x = Extra { text: body(l.title.as_deref(), l.description.as_deref(), l.footer_text.as_deref()), ctx: l.context_info.as_option().cloned(), ..Default::default() };
        let rows = l.sections.iter().flat_map(|s| &s.rows).filter_map(|r| Some(button(some(&r.title)?, CardAct::Reply))).collect();
        return Some(with_buttons(x, rows));
    }
    // what someone picked from such a list or buttons
    if let Some(r) = m.buttons_response_message.as_option() {
        use wa::message::buttons_response_message::Response as R;
        let t = match &r.response {
            Some(R::SelectedDisplayText(t)) if !t.trim().is_empty() => t.clone(),
            _ => r.selected_button_id.clone().unwrap_or_default(),
        };
        return Some(Extra { text: t, ctx: r.context_info.as_option().cloned(), ..Default::default() });
    }
    if let Some(r) = m.template_button_reply_message.as_option() {
        let t = some(&r.selected_display_text).or(some(&r.selected_id)).unwrap_or_default().to_string();
        return Some(Extra { text: t, ctx: r.context_info.as_option().cloned(), ..Default::default() });
    }
    if let Some(r) = m.list_response_message.as_option() {
        return Some(Extra { text: join(&[some(&r.title), some(&r.description)], "\n"), ctx: r.context_info.as_option().cloned(), ..Default::default() });
    }
    if let Some(r) = m.interactive_response_message.as_option() {
        let t = r.body.as_option().and_then(|b| some(&b.text)).unwrap_or("Sent a filled-in form").to_string();
        return Some(Extra { text: t, ctx: r.context_info.as_option().cloned(), ..Default::default() });
    }
    if let Some(p) = m.product_message.as_option() {
        let mut x = Extra { text: join(&[some(&p.body), some(&p.footer)], "\n\n"), ctx: p.context_info.as_option().cloned(), ..Default::default() };
        if let Some(s) = p.product.as_option() {
            let cur = s.currency_code.as_deref().unwrap_or("");
            let price = s.sale_price_amount1000.filter(|a| *a > 0).or(s.price_amount1000).filter(|a| *a > 0).map(|a| money(a, cur));
            let mut c = Card { title: some(&s.title).unwrap_or("Product").into(), sub: join(&[price.as_deref(), some(&s.description)], "\n"), ..Default::default() };
            if let Some(u) = some(&s.url) {
                c.buttons.push(button("View", CardAct::Open(u.into())));
            }
            if x.text.is_empty() {
                x.text = format!("🛍 {}", c.title);
                x.text_in_card = true;
            }
            x.header = s.product_image.as_option().map(image);
            x.cards.push(c);
        } else if let Some(c) = p.catalog.as_option() {
            x.text = join(&[Some("🛍 Catalog"), some(&c.title), some(&c.description), Some(&x.text)], "\n");
            x.header = c.catalog_image.as_option().map(image);
        }
        return Some(x);
    }
    if let Some(o) = m.order_message.as_option() {
        let n = o.item_count.unwrap_or(0);
        let items = if n == 1 { "1 item".to_string() } else { format!("{n} items") };
        let total = o.total_amount1000.filter(|a| *a > 0).map(|a| money(a, o.total_currency_code.as_deref().unwrap_or("")));
        let card = Card {
            title: some(&o.order_title).unwrap_or("Order").into(),
            sub: join(&[Some(&items).filter(|_| n > 0).map(|s| s.as_str()), total.as_deref()], " · "),
            thumb: o.thumbnail.clone().unwrap_or_default(),
            ..Default::default()
        };
        return Some(Extra { text: join(&[Some("🛒 Order"), some(&o.message)], "\n"), cards: vec![card], ctx: o.context_info.as_option().cloned(), ..Default::default() });
    }
    if let Some(i) = m.invoice_message.as_option() {
        return Some(text(join(&[Some("🧾 Invoice"), some(&i.note)], "\n")));
    }
    if let Some(p) = m.send_payment_message.as_option() {
        return Some(text(join(&[Some("💸 Payment"), note(&p.note_message).as_deref()], "\n")));
    }
    if let Some(p) = m.request_payment_message.as_option() {
        let amount = p.amount.as_option().map(money_of).or(p.amount1000.map(|a| money(a as i64, p.currency_code_iso4217.as_deref().unwrap_or(""))));
        return Some(text(join(&[Some(&format!("💸 Payment request: {}", amount.unwrap_or_default())), note(&p.note_message).as_deref()], "\n")));
    }
    if let Some(p) = m.split_payment_message.as_option() {
        let amount = p.total_amount.as_option().map(money_of).unwrap_or_default();
        return Some(Extra { text: join(&[Some(&format!("💸 Split payment: {amount}")), some(&p.description)], "\n"), ctx: p.context_info.as_option().cloned(), ..Default::default() });
    }
    if let Some(p) = m.payment_reminder_message.as_option() {
        let amount = p.amount.as_option().map(money_of).unwrap_or_default();
        return Some(text(join(&[Some(&format!("💸 Payment reminder: {amount}")), some(&p.description)], "\n")));
    }
    for (set, t) in [
        (m.decline_payment_request_message.is_set(), "💸 Declined the payment request"),
        (m.cancel_payment_request_message.is_set(), "💸 Canceled the payment request"),
        (m.payment_invite_message.is_set(), "💸 Invitation to use WhatsApp payments"),
        (m.payment_details_message.is_set(), "💸 Payment details"),
        (m.request_location_message.is_set(), "📍 Asked for your location"),
    ] {
        if set {
            return Some(text(t.into()));
        }
    }
    if let Some(e) = m.event_invite_message.as_option() {
        let name = some(&e.event_title).unwrap_or("an event");
        let when = e.start_time.filter(|s| *s > 0).map(crate::net::local_time);
        let mut card = Card {
            title: name.into(),
            sub: join(&[Some("Canceled").filter(|_| e.is_canceled.unwrap_or(false)), when.as_deref(), some(&e.location_name)], "\n"),
            thumb: e.jpeg_thumbnail.clone().unwrap_or_default(),
            ..Default::default()
        };
        if let Some(u) = some(&e.call_link) {
            card.buttons.push(button("Join call", CardAct::Open(u.into())));
        }
        return Some(Extra {
            text: join(&[Some(&format!("📅 Invitation to {name}")), some(&e.caption)], "\n"),
            cards: vec![card],
            ctx: e.context_info.as_option().cloned(),
            ..Default::default()
        });
    }
    for (name, thumb, caption, ctx) in [
        m.newsletter_admin_invite_message.as_option().map(|n| (&n.newsletter_name, &n.jpeg_thumbnail, &n.caption, &n.context_info)),
        m.newsletter_follower_invite_message_v2.as_option().map(|n| (&n.newsletter_name, &n.jpeg_thumbnail, &n.caption, &n.context_info)),
    ]
    .into_iter()
    .flatten()
    {
        let what = if m.newsletter_admin_invite_message.is_set() { "Invitation to be a channel admin" } else { "Channel" };
        let card = Card { title: some(name).unwrap_or("Channel").into(), sub: what.into(), thumb: thumb.clone().unwrap_or_default(), ..Default::default() };
        let head = format!("📢 {what}: {}", card.title);
        return Some(Extra {
            text_in_card: some(caption).is_none(),
            text: some(caption).map_or(head, str::to_string),
            cards: vec![card],
            ctx: ctx.as_option().cloned(),
            ..Default::default()
        });
    }
    if let Some(s) = m.sticker_pack_message.as_option() {
        let n = s.stickers.len();
        let count = if n > 0 { format!("Sticker pack · {n} stickers") } else { "Sticker pack".into() };
        let card = Card { title: some(&s.name).unwrap_or("Stickers").into(), sub: join(&[Some(&count), some(&s.publisher)], "\n"), ..Default::default() };
        return Some(Extra {
            text_in_card: some(&s.caption).is_none(),
            text: some(&s.caption).map_or_else(|| format!("🏷 Sticker pack: {}", card.title), str::to_string),
            cards: vec![card],
            ctx: s.context_info.as_option().cloned(),
            ..Default::default()
        });
    }
    if let Some(s) = m.music_message.as_option() {
        let song = s.embedded_music.as_option();
        let mut card = Card {
            title: song.and_then(|s| some(&s.title)).unwrap_or("Song").into(),
            sub: song.and_then(|s| some(&s.author)).unwrap_or("Music").into(),
            ..Default::default()
        };
        if let Some(u) = some(&s.song_uri) {
            card.buttons.push(button("Listen", CardAct::Open(u.into())));
        }
        return Some(Extra { text: format!("🎵 {} – {}", card.title, card.sub), text_in_card: true, cards: vec![card], ctx: s.context_info.as_option().cloned(), ..Default::default() });
    }
    if let Some(r) = m.rich_response_message.as_option() {
        let mut parts = vec![];
        for s in &r.submessages {
            if let Some(t) = some(&s.message_text) {
                parts.push(t.to_string());
            }
            if let Some(c) = s.code_metadata.as_option() {
                let code: String = c.code_blocks.iter().filter_map(|b| b.code_content.as_deref()).collect();
                parts.push(format!("```{}```", code.trim_end()));
            }
            if let Some(t) = s.table_metadata.as_option() {
                parts.extend(t.rows.iter().map(|r| r.items.join("  |  ")));
            }
        }
        return Some(Extra { text: parts.join("\n\n"), ctx: r.context_info.as_option().cloned(), ..Default::default() });
    }
    if let Some(p) = m.poll_result_snapshot_message.as_option().or(m.poll_result_snapshot_message_v3.as_option()) {
        let mut t = format!("📊 Poll results: {}", p.name.as_deref().unwrap_or(""));
        for v in &p.poll_votes {
            t.push_str(&format!("\n{} – {}", v.option_name.as_deref().unwrap_or(""), v.option_vote_count.unwrap_or(0)));
        }
        return Some(Extra { text: t, ctx: p.context_info.as_option().cloned(), ..Default::default() });
    }
    for (t, what) in [
        m.question_response_message.as_option().map(|q| (&q.text, "Answer")),
        m.status_question_answer_message.as_option().map(|q| (&q.text, "Answer to a status question")),
        m.status_quoted_message.as_option().map(|q| (&q.text, "From a status")),
    ]
    .into_iter()
    .flatten()
    {
        return Some(text(join(&[Some(&format!("💬 {what}")), some(t)], "\n")));
    }
    if m.conditional_reveal_message.is_set() {
        return Some(Extra { kind: Kind::Other, ..text("🕓 A scheduled message. It shows here once it's sent.".into()) });
    }
    if let Some(b) = m.bcall_message.as_option() {
        return Some(text(join(&[Some("📞 Group call"), some(&b.caption)], "\n")));
    }
    if let Some(c) = m.call_log_messsage.as_option() {
        use wa::message::call_log_message::{CallOutcome as O, CallType as T};
        let what = match (c.call_type, c.is_video.unwrap_or(false)) {
            (Some(T::VOICE_CHAT), _) => "voice chat",
            (_, true) => "video call",
            _ => "voice call",
        };
        let icon = if c.is_video.unwrap_or(false) { "🎥" } else { "📞" };
        let mut t = match c.call_outcome {
            Some(O::MISSED | O::SILENCED_BY_DND | O::SILENCED_UNKNOWN_CALLER) => format!("{icon} Missed {what}"),
            Some(O::REJECTED) => format!("{icon} Declined {what}"),
            Some(O::FAILED) => format!("{icon} Failed {what}"),
            Some(O::ONGOING) => format!("{icon} Ongoing {what}"),
            Some(O::ACCEPTED_ELSEWHERE) => format!("{icon} Answered on another device"),
            _ => format!("{icon} {}{}", what[..1].to_uppercase(), &what[1..]),
        };
        if let Some(s) = c.duration_secs.filter(|s| *s > 0) {
            t.push_str(&format!(" · {}", length(s)));
        }
        return Some(Extra { kind: Kind::System, ..text(t) });
    }
    if m.scheduled_call_edit_message.is_set() {
        return Some(Extra { kind: Kind::System, ..text("📞 Canceled the scheduled call".into()) });
    }
    None
}

/// The text of a payment's note.
fn note(m: &MessageField<wa::Message>) -> Option<String> {
    let m = m.as_option()?;
    m.conversation.clone().or_else(|| m.extended_text_message.as_option()?.text.clone())
}

/// Title in bold, the text, then the small print.
fn body(title: Option<&str>, text: Option<&str>, footer: Option<&str>) -> String {
    // (bold only works within a line)
    let title = title.map(str::trim).filter(|t| !t.is_empty()).map(|t| if t.contains(['\n', '*']) { t.to_string() } else { format!("*{t}*") });
    join(&[title.as_deref(), text, footer], "\n\n")
}

/// Puts buttons under the text (at most 12: a menu can have many).
fn with_buttons(mut x: Extra, mut buttons: Vec<CardButton>) -> Extra {
    buttons.truncate(12);
    if !buttons.is_empty() {
        x.cards.push(Card { buttons, ..Default::default() });
    }
    x
}

fn location(l: &wa::message::LocationMessage, title: &str, ctx: Option<wa::ContextInfo>) -> Extra {
    let (lat, lon) = (l.degrees_latitude.unwrap_or(0.0), l.degrees_longitude.unwrap_or(0.0));
    let at = format!("{lat:.5}, {lon:.5}");
    let card = Card {
        title: if title.is_empty() { "Location".into() } else { title.into() },
        sub: join(&[some(&l.address).or(Some(&at)), some(&l.comment)], "\n"),
        thumb: l.jpeg_thumbnail.clone().unwrap_or_default(),
        map: true,
        buttons: vec![button("Open in Google Maps", CardAct::Open(format!("https://www.google.com/maps/search/?api=1&query={lat},{lon}")))],
        ..Default::default()
    };
    let mut raw = wa::Message::default();
    raw.location_message = MessageField::some(l.clone());
    Extra {
        kind: Kind::Location,
        text: join(&[Some(title), some(&l.address)], ", "),
        cards: vec![card],
        text_in_card: true,
        raw: Some(raw),
        ctx,
        ..Default::default()
    }
}

fn template(t: &wa::message::TemplateMessage) -> Extra {
    use wa::message::template_message::{hydrated_four_row_template::Title, Format};
    let ctx = t.context_info.as_option().cloned();
    let h = match (&t.format, t.hydrated_template.as_option()) {
        (_, Some(h)) => h,
        (Some(Format::HydratedFourRowTemplate(h)), _) => h,
        (Some(Format::InteractiveMessageTemplate(i)), _) => return Extra { ctx, ..interactive(i) },
        _ => return Extra { ctx, ..Default::default() },
    };
    let mut x = Extra { ctx, ..Default::default() };
    let mut title = None;
    match &h.title {
        Some(Title::HydratedTitleText(t)) => title = Some(t.as_str()),
        Some(Title::ImageMessage(i)) => x.header = Some(image(i)),
        Some(Title::VideoMessage(v)) => x.header = Some(video(v)),
        Some(Title::DocumentMessage(d)) => x.header = Some(document(d)),
        _ => {}
    }
    x.text = body(title, h.hydrated_content_text.as_deref(), h.hydrated_footer_text.as_deref());
    use wa::hydrated_template_button::HydratedButton as B;
    let buttons = h
        .hydrated_buttons
        .iter()
        .filter_map(|b| match &b.hydrated_button {
            Some(B::QuickReplyButton(q)) => Some(button(some(&q.display_text)?, CardAct::Reply)),
            Some(B::UrlButton(u)) => Some(url_button(some(&u.display_text)?, some(&u.url)?)),
            Some(B::CallButton(c)) => Some(button(&format!("{} ({})", some(&c.display_text)?, some(&c.phone_number)?), CardAct::Copy(c.phone_number.clone()?))),
            _ => None,
        })
        .collect();
    with_buttons(x, buttons)
}

fn interactive(i: &wa::message::InteractiveMessage) -> Extra {
    use wa::message::interactive_message::{header::Media, InteractiveMessage as Sort};
    let mut x = Extra { ctx: i.context_info.as_option().cloned(), ..Default::default() };
    let mut title = None;
    if let Some(h) = i.header.as_option() {
        title = some(&h.title).or(some(&h.subtitle));
        match &h.media {
            Some(Media::ImageMessage(i)) => x.header = Some(image(i)),
            Some(Media::VideoMessage(v)) => x.header = Some(video(v)),
            Some(Media::DocumentMessage(d)) => x.header = Some(document(d)),
            _ => {}
        }
    }
    x.text = body(title, i.body.as_option().and_then(|b| b.text.as_deref()), i.footer.as_option().and_then(|f| f.text.as_deref()));
    match &i.interactive_message {
        Some(Sort::NativeFlowMessage(f)) => {
            let buttons = flow_buttons(f);
            x = with_buttons(x, buttons);
        }
        Some(Sort::CarouselMessage(c)) => {
            for card in c.cards.iter().take(10) {
                let inner = interactive(card);
                let h = card.header.as_option();
                let thumb = match h.and_then(|h| h.media.as_ref()) {
                    Some(Media::ImageMessage(i)) => i.jpeg_thumbnail.clone(),
                    Some(Media::VideoMessage(v)) => v.jpeg_thumbnail.clone(),
                    _ => None,
                };
                x.cards.push(Card {
                    title: h.and_then(|h| some(&h.title)).unwrap_or_default().into(),
                    sub: card.body.as_option().and_then(|b| some(&b.text)).unwrap_or_default().into(),
                    thumb: thumb.unwrap_or_default(),
                    buttons: inner.cards.into_iter().flat_map(|c| c.buttons).collect(),
                    ..Default::default()
                });
            }
        }
        _ => {}
    }
    x
}

/// Buttons whose details come as JSON.
fn flow_buttons(f: &wa::message::interactive_message::NativeFlowMessage) -> Vec<CardButton> {
    let mut v = vec![];
    for b in &f.buttons {
        let Ok(p) = serde_json::from_str::<serde_json::Value>(b.button_params_json.as_deref().unwrap_or("{}")) else { continue };
        let s = |k: &str| p.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
        let label = s("display_text").or(s("title"));
        match b.name.as_deref().unwrap_or("") {
            "cta_url" => {
                if let (Some(l), Some(u)) = (label, s("url")) {
                    v.push(url_button(l, u));
                }
            }
            "cta_copy" => {
                if let Some(c) = s("copy_code") {
                    v.push(button(label.unwrap_or("Copy"), CardAct::Copy(c.into())));
                }
            }
            "cta_call" => {
                if let (Some(l), Some(n)) = (label, s("phone_number").or(s("id"))) {
                    v.push(button(&format!("{l} ({n})"), CardAct::Copy(n.into())));
                }
            }
            "single_select" => {
                let rows = p.get("sections").and_then(|s| s.as_array()).into_iter().flatten().filter_map(|s| s.get("rows")?.as_array()).flatten();
                v.extend(rows.filter_map(|r| r.get("title")?.as_str()).map(|t| button(t, CardAct::Reply)));
            }
            "quick_reply" => v.extend(label.map(|l| button(l, CardAct::Reply))),
            _ => {}
        }
    }
    v
}

/// A shared contact, from its vCard.
fn contact(c: &wa::message::ContactMessage) -> Card {
    let v = parse_vcard(c.vcard.as_deref().unwrap_or(""));
    let name = some(&c.display_name).map(str::to_string).or(v.name).unwrap_or_else(|| "Contact".into());
    let mut lines: Vec<String> = v.phones.iter().take(4).map(|(n, _)| n.clone()).collect();
    lines.extend(v.org);
    lines.extend(v.email);
    let mut card = Card { title: name, sub: lines.join("\n"), person: true, ..Default::default() };
    if let Some((_, Some(wa))) = v.phones.iter().find(|(_, w)| w.is_some()) {
        card.jid = format!("{wa}@s.whatsapp.net");
        card.buttons.push(button("Message", CardAct::Chat(card.jid.clone())));
    }
    if let Some((n, _)) = v.phones.first() {
        card.buttons.push(button("Copy number", CardAct::Copy(n.clone())));
    }
    card
}

#[derive(Default)]
struct VCard {
    name: Option<String>,
    /// (number as written, its WhatsApp number in digits)
    phones: Vec<(String, Option<String>)>,
    org: Option<String>,
    email: Option<String>,
}

fn parse_vcard(text: &str) -> VCard {
    let mut v = VCard::default();
    // long lines go on in the next one, after a space
    let text = text.replace("\r\n", "\n").replace("\n ", "").replace("\n\t", "");
    let plain = |s: &str| s.replace("\\n", " ").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\").trim().to_string();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        let mut parts = key.split(';');
        // "item1.TEL" is a TEL
        let name = parts.next().unwrap_or("").rsplit('.').next().unwrap_or("").to_ascii_uppercase();
        let value = plain(value);
        if value.is_empty() {
            continue;
        }
        match name.as_str() {
            "FN" => v.name = Some(value),
            "TEL" => {
                let wa = parts.find_map(|p| p.strip_prefix("waid=").map(str::to_string)).filter(|w| (5..=20).contains(&w.len()) && w.chars().all(|c| c.is_ascii_digit()));
                v.phones.push((value.trim_start_matches("tel:").to_string(), wa));
            }
            "ORG" => v.org = Some(value.trim_end_matches(';').replace(';', ", ")).filter(|o| !o.is_empty()),
            "EMAIL" => v.email = Some(value),
            _ => {}
        }
    }
    v
}

/// A message with only the contacts of another (to forward).
fn only_contacts(m: &wa::Message) -> wa::Message {
    let mut o = wa::Message::default();
    o.contact_message = m.contact_message.clone();
    o.contacts_array_message = m.contacts_array_message.clone();
    o
}

/// A message that shares contacts, given as (name, JID).
pub fn share_contacts(people: &[(String, String)]) -> wa::Message {
    let one = |(name, jid): &(String, String)| {
        let digits: String = jid.split('@').next().unwrap_or("").chars().filter(|c| c.is_ascii_digit()).collect();
        let esc = name.replace('\\', "\\\\").replace(['\r', '\n'], " ").replace(',', "\\,").replace(';', "\\;");
        let mut c = wa::message::ContactMessage::default();
        c.display_name = Some(name.clone());
        c.vcard = Some(format!("BEGIN:VCARD\nVERSION:3.0\nN:;{esc};;;\nFN:{esc}\nTEL;type=CELL;type=VOICE;waid={digits}:+{digits}\nEND:VCARD"));
        c
    };
    let mut m = wa::Message::default();
    match people {
        [p] => m.contact_message = MessageField::some(one(p)),
        _ => {
            let mut a = wa::message::ContactsArrayMessage::default();
            a.display_name = Some(format!("{} contacts", people.len()));
            a.contacts = people.iter().map(one).collect();
            m.contacts_array_message = MessageField::some(a);
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contacts_have_a_number_and_a_message_button() {
        let m = share_contacts(&[("Dana; Levi, PhD".into(), "972501111111@s.whatsapp.net".into())]);
        let x = read(&m).unwrap();
        assert_eq!((x.kind, x.text.as_str()), (Kind::Contact, "Dana; Levi, PhD"));
        assert_eq!(x.cards[0].sub, "+972501111111");
        assert_eq!(x.cards[0].buttons[0].act, CardAct::Chat("972501111111@s.whatsapp.net".into()));
        // the name survives being written into the vCard
        assert_eq!(parse_vcard(m.contact_message.as_option().unwrap().vcard.as_deref().unwrap()).name.unwrap(), "Dana; Levi, PhD");
        // several at once
        let x = read(&share_contacts(&[("A".into(), "97250111@s.whatsapp.net".into()), ("B".into(), "97250222@s.whatsapp.net".into())])).unwrap();
        assert_eq!((x.cards.len(), x.text.as_str()), (2, "A, B"));
    }

    #[test]
    fn vcards_from_phones() {
        let v = parse_vcard("BEGIN:VCARD\r\nFN:Moshe\r\nORG:Acme;Sales\r\nitem1.TEL;waid=972521234567:+972 52-123-\r\n 4567\r\nitem1.X-ABLabel:Work\r\nTEL;waid=../x:03-555\r\nEND:VCARD");
        assert_eq!(v.phones, vec![("+972 52-123-4567".to_string(), Some("972521234567".to_string())), ("03-555".to_string(), None)]);
        assert_eq!(v.org.as_deref(), Some("Acme, Sales"));
    }

    #[test]
    fn button_replies_show_what_was_picked() {
        let mut r = wa::message::TemplateButtonReplyMessage::default();
        r.selected_display_text = Some("Yes please".into());
        let mut m = wa::Message::default();
        m.template_button_reply_message = MessageField::some(r);
        assert_eq!(read(&m).unwrap().text, "Yes please");
        let mut r = wa::message::ButtonsResponseMessage::default();
        r.response = Some(wa::message::buttons_response_message::Response::SelectedDisplayText("Track order".into()));
        let mut m = wa::Message::default();
        m.buttons_response_message = MessageField::some(r);
        assert_eq!(read(&m).unwrap().text, "Track order");
    }

    #[test]
    fn flow_buttons_from_json() {
        let b = |name: &str, json: &str| {
            let mut b = wa::message::interactive_message::native_flow_message::NativeFlowButton::default();
            b.name = Some(name.into());
            b.button_params_json = Some(json.into());
            b
        };
        let mut f = wa::message::interactive_message::NativeFlowMessage::default();
        f.buttons = vec![
            b("cta_url", r#"{"display_text":"Open","url":"https://example.com"}"#),
            b("cta_copy", r#"{"display_text":"Copy code","copy_code":"1234"}"#),
            b("cta_url", r#"{"display_text":"Copy","url":"https://www.whatsapp.com/otp/code/?otp_type=COPY_CODE&code=otp998877"}"#),
            b("single_select", r#"{"title":"Pick","sections":[{"rows":[{"title":"One"},{"title":"Two"}]}]}"#),
            b("cta_url", "not json"),
        ];
        let v: Vec<(String, CardAct)> = flow_buttons(&f).into_iter().map(|b| (b.label, b.act)).collect();
        let want = [("Open", CardAct::Open("https://example.com".into())), ("Copy code", CardAct::Copy("1234".into())), ("Copy", CardAct::Copy("998877".into())), ("One", CardAct::Reply), ("Two", CardAct::Reply)];
        assert_eq!(v, want.map(|(l, a)| (l.to_string(), a)).to_vec());
    }

    #[test]
    fn amounts() {
        assert_eq!(money(12500, "ILS"), "12.50 ILS");
        assert_eq!(money(40000, "USD"), "40 USD");
        assert_eq!(length(3725), "1:02:05");
    }
}
