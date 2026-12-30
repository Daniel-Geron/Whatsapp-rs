//! `whatsapp.exe --demo`: made-up chats, to try the UI without linking a phone.

use crate::store::{Chat, Contact, Kind, Media, Msg, Quote, Status, Store};

fn gradient_jpeg(w: u32, h: u32, a: [u8; 3], b: [u8; 3]) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        let t = (x + y) as f32 / (w + h) as f32;
        let c = |i: usize| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t) as u8;
        // a sun
        let (dx, dy) = (x as f32 - w as f32 * 0.7, y as f32 - h as f32 * 0.35);
        if dx * dx + dy * dy < (h as f32 * 0.14).powi(2) {
            return image::Rgb([255, 214, 102]);
        }
        // hills
        let hill = h as f32 * (0.72 + 0.08 * ((x as f32 / w as f32) * 6.0).sin());
        if y as f32 > hill {
            return image::Rgb([46, 125, 80]);
        }
        image::Rgb([c(0), c(1), c(2)])
    });
    let mut out = vec![];
    let _ = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 70).encode_image(&img);
    out
}

pub fn store() -> Store {
    let now = chrono::Utc::now().timestamp();
    let day = 86400;
    let mut s = Store { me: "972500000000@s.whatsapp.net".into(), my_name: "Me".into(), ..Default::default() };
    // `--english`: leaves out the Hebrew chat, contact and messages (for the README screenshots)
    let english = std::env::args().any(|a| a == "--english");
    let people = [
        ("972501111111@s.whatsapp.net", "Dana Levi"),
        ("972502222222@s.whatsapp.net", "Yossi"),
        ("972503333333@s.whatsapp.net", "Mom"),
        ("15551234567@s.whatsapp.net", "Alex Chen"),
        ("972504444444@s.whatsapp.net", ""),
        ("972505555555@s.whatsapp.net", "Noa"),
        ("972506666666@s.whatsapp.net", "נועה כהן"),
    ];
    for (j, n) in people {
        if english && n.chars().any(|c| ('\u{590}'..='\u{5ff}').contains(&c)) {
            continue;
        }
        s.contacts.insert(j.into(), Contact { name: n.into(), push_name: if n.is_empty() { "Ronen".into() } else { String::new() } });
    }
    let mut id = 0;
    let mut mk = |from_me: bool, sender: &str, ago: i64, text: &str| {
        id += 1;
        Msg {
            id: format!("DEMO{id:04}"),
            from_me,
            sender: if from_me { String::new() } else { sender.to_string() },
            ts: now - ago,
            text: text.to_string(),
            status: if from_me { Status::Read } else { Status::Read },
            ..Default::default()
        }
    };

    // Dana: a normal conversation with a reply, a reaction and a photo
    let dana = "972501111111@s.whatsapp.net";
    let mut c = Chat { id: dana.into(), unread: 2, ..Default::default() };
    c.upsert(mk(false, dana, day + 3000, "Hey! Are we still on for tomorrow?"));
    c.upsert(mk(true, "", day + 2900, "Yes! 10:00 at the usual place"));
    let mut m = mk(false, dana, day + 2800, "Perfect 👍");
    m.reactions.push(("me".into(), "❤️".into()));
    c.upsert(m);
    // a view-once photo of yours that she has opened (made by hand: `mk` would renumber the rest)
    let mut once = Msg { id: "DEMOONCE1".into(), from_me: true, ts: now - day - 2700, kind: Kind::Image, status: Status::Played, once: true, ..Default::default() };
    for (st, ago) in [(Status::Delivered, day + 2695), (Status::Read, day + 2600), (Status::Played, day + 2590)] {
        once.note_seen(dana, st, now - ago);
    }
    c.upsert(once);
    let mut photo = mk(false, dana, 4000, "Look at this view from the hike");
    photo.kind = Kind::Image;
    photo.media = Some(Media { thumb: gradient_jpeg(320, 240, [135, 206, 235], [255, 160, 122]), w: 1600, h: 1200, ..Default::default() });
    c.upsert(photo);
    let mut r = mk(true, "", 3500, "Wow, where is that?");
    r.status = Status::Read;
    r.note_seen(dana, Status::Delivered, now - 3495);
    r.note_seen(dana, Status::Read, now - 3200);
    c.upsert(r);
    let mut q = mk(false, dana, 600, "Near Mitzpe Ramon. We should go together sometime");
    q.quote = Some(Quote { id: "DEMO0005".into(), sender: s.me.clone(), text: "Wow, where is that?".into(), ..Default::default() });
    q.starred = true;
    c.upsert(q);
    c.upsert(mk(false, dana, 500, "😍"));
    let mut vm = mk(false, dana, 450, "");
    vm.kind = Kind::Voice;
    vm.media = Some(Media { seconds: 9, waveform: voice(9).waveform(64), ..Default::default() });
    c.upsert(vm);
    let mut st = mk(false, dana, 400, "");
    st.kind = Kind::Sticker;
    st.media = Some(Media { hash: "demo-anim".into(), w: 512, h: 512, ..Default::default() });
    c.upsert(st);
    s.chats.insert(dana.into(), c);

    // A family group with several senders
    let g = "120363000000000001@g.us";
    let mut c = Chat { id: g.into(), name: "Family 🏡".into(), unread: 5, ..Default::default() };
    c.upsert(mk(false, "972503333333@s.whatsapp.net", 7200, "Who's coming to Friday dinner?"));
    c.upsert(mk(false, "972502222222@s.whatsapp.net", 7000, "Me! I'll bring dessert 🍰"));
    c.upsert(mk(false, "972504444444@s.whatsapp.net", 6900, "Us too, we'll be there at 19:30"));
    let mut mine = mk(true, "", 6000, "Coming, I'll bring wine 🍷");
    mine.reactions.push(("972503333333@s.whatsapp.net".into(), "👍".into()));
    mine.reactions.push(("972502222222@s.whatsapp.net".into(), "👍".into()));
    // Message info: Mom and Yossi read it, Ronen has only got it
    for (who, got, read) in [("972503333333@s.whatsapp.net", 5990, 5400), ("972502222222@s.whatsapp.net", 5980, 4100), ("972504444444@s.whatsapp.net", 5900, 0)] {
        mine.note_seen(who, Status::Delivered, now - got);
        if read > 0 {
            mine.note_seen(who, Status::Read, now - read);
        }
    }
    mine.status = Status::Delivered;
    c.upsert(mine);
    let mut doc = mk(false, "972503333333@s.whatsapp.net", 1500, "");
    doc.id = "DEMOPDF".into();
    doc.kind = Kind::Document;
    doc.media = Some(Media { file_name: "Recipe - Grandma's cake.pdf".into(), size: 245_000, ..Default::default() });
    c.upsert(doc);
    c.upsert(mk(false, "972503333333@s.whatsapp.net", 1400, "Here is the recipe, in case anyone wants to bake it"));
    let mut f = mk(false, "972504444444@s.whatsapp.net", 1300, "@972502222222 the oven needs *180°C*, _not_ 200 ~like last time~ 😅 and use the `fan` setting");
    f.mentions = vec!["972502222222@s.whatsapp.net".into()];
    c.upsert(f);
    let mut poll = mk(false, "972502222222@s.whatsapp.net", 1200, "Friday dessert?
○ Grandma's cake
○ Ice cream
○ Fruit salad");
    poll.kind = Kind::Poll;
    poll.poll = Some(crate::store::Poll {
        question: "Friday dessert?".into(),
        options: vec!["Grandma's cake".into(), "Ice cream".into(), "Fruit salad".into()],
        votes: [
            ("972503333333@s.whatsapp.net".to_string(), vec![0]),
            ("972504444444@s.whatsapp.net".to_string(), vec![0]),
            ("972502222222@s.whatsapp.net".to_string(), vec![1]),
        ]
        .into_iter()
        .collect(),
        ..Default::default()
    });
    c.upsert(poll);
    // an @mention of you among the unread ones (the chat list shows an @)
    let mut at_me = mk(false, "972503333333@s.whatsapp.net", 1100, "@972500000000 can you pick up grandma on the way?");
    at_me.mentions = vec![s.me.clone()];
    c.upsert(at_me);
    s.chats.insert(g.into(), c);

    // Pinned chat with yourself
    let mut c = Chat { id: s.me.clone(), pinned: now - 30 * day, ..Default::default() };
    c.upsert(mk(true, "", 2 * day, "Shopping: milk, eggs, bread"));
    let mut v = mk(true, "", 2 * day - 60, "");
    v.kind = Kind::Voice;
    v.media = Some(Media { seconds: 14, waveform: voice(14).waveform(64), ..Default::default() });
    c.upsert(v);
    // a second one right after (it plays on its own when the first ends)
    let mut v = mk(true, "", 2 * day - 70, "");
    v.kind = Kind::Voice;
    v.media = Some(Media { seconds: 6, waveform: voice(6).waveform(64), ..Default::default() });
    c.upsert(v);
    // stickers you sent (the picker's Recent; one is also a favorite)
    for (n, (hash, ago)) in [("demo-0", 3 * day), ("demo-2", 3 * day - 60)].into_iter().enumerate() {
        c.upsert(Msg { id: format!("DEMOSTK{n}"), from_me: true, ts: now - ago, kind: Kind::Sticker, status: Status::Read, media: Some(Media { hash: hash.into(), w: 512, h: 512, ..Default::default() }), ..Default::default() });
    }
    s.chats.insert(s.me.clone(), c);

    // Muted work group
    let w = "120363000000000002@g.us";
    let mut c = Chat { id: w.into(), name: "Team Rust 🦀".into(), muted_until: -1, unread: 12, ..Default::default() };
    c.upsert(mk(false, "15551234567@s.whatsapp.net", 3 * 3600, "Release build is 9 MB and idles at ~30 MB RAM"));
    c.upsert(mk(true, "", 3 * 3600 - 100, "Nice, no Electron 😎"));
    c.upsert(mk(false, "972505555555@s.whatsapp.net", 3 * 3600 - 50, "Can we ship it on Friday?"));
    let mut fw = mk(false, "972505555555@s.whatsapp.net", 3 * 3600 - 49, "Reminder: the office is closed on Friday for the holiday");
    (fw.forwarded, fw.fwd_score) = (true, 1);
    c.upsert(fw);
    let mut fw = mk(false, "15551234567@s.whatsapp.net", 3 * 3600 - 48, "🍕 Free pizza in the lobby at 13:00, tell everyone!");
    (fw.forwarded, fw.fwd_score) = (true, 7);
    c.upsert(fw);
    // media that plays in the app (the files come from the media cache; see media::cache_file)
    let mut v = mk(false, "15551234567@s.whatsapp.net", 3 * 3600 - 45, "Demo of the release build");
    v.id = "DEMOVIDEO".into();
    v.kind = Kind::Video;
    v.media = Some(Media { thumb: gradient_jpeg(320, 180, [40, 40, 60], [200, 120, 60]), w: 640, h: 360, seconds: 4, ..Default::default() });
    c.upsert(v);
    let mut g2 = mk(false, "972505555555@s.whatsapp.net", 3 * 3600 - 44, "");
    g2.id = "DEMOGIF".into();
    g2.kind = Kind::Gif;
    g2.media = Some(Media { thumb: gradient_jpeg(240, 240, [90, 30, 120], [30, 160, 200]), w: 320, h: 320, ..Default::default() });
    c.upsert(g2);
    let mut a = mk(false, "15551234567@s.whatsapp.net", 3 * 3600 - 43, "");
    a.id = "DEMOSONG".into();
    a.kind = Kind::Document;
    a.media = Some(Media { file_name: "Release theme.mp3".into(), size: 64_000, ..Default::default() });
    c.upsert(a);
    s.chats.insert(w.into(), c);

    let alex = "15551234567@s.whatsapp.net";
    let mut c = Chat { id: alex.into(), ..Default::default() };
    c.upsert(mk(false, alex, 3 * day, "Did you see the PR?"));
    let mut m = mk(true, "", 3 * day - 300, "Yes, left a few comments. Looks good overall");
    m.status = Status::Delivered;
    c.upsert(m);
    // a view-once photo from him, still to be opened (on the phone)
    c.upsert(Msg { id: "DEMOONCE2".into(), sender: alex.into(), ts: now - 3 * day + 360, kind: Kind::Image, status: Status::Delivered, once: true, ..Default::default() });
    let mut l = mk(false, alex, 2 * day, "This talk explains the borrow checker really well https://www.youtube.com/watch?v=rust-talk");
    l.link = Some(crate::store::LinkPreview {
        url: "https://www.youtube.com/watch?v=rust-talk".into(),
        title: "Understanding the borrow checker (conference talk)".into(),
        description: "A friendly walk through lifetimes, moves and borrows, with live examples.".into(),
        thumb: gradient_jpeg(320, 180, [222, 165, 132], [90, 60, 140]),
    });
    c.upsert(l);
    let mut l = mk(true, "", 2 * day - 400, "Nice! Also the docs: https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html");
    l.link = Some(crate::store::LinkPreview {
        url: "https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html".into(),
        title: "Understanding Ownership - The Rust Programming Language".into(),
        description: String::new(),
        thumb: gradient_jpeg(96, 96, [255, 200, 90], [200, 80, 40]),
    });
    c.upsert(l);
    c.upsert(mk(false, alex, 2 * day - 500, "Bookmarked. The repo is at github.com/example/demo too, or www.example.com"));
    s.chats.insert(alex.into(), c);

    let mom = "972503333333@s.whatsapp.net";
    let mut c = Chat { id: mom.into(), ..Default::default() };
    if !english {
        c.upsert(mk(false, mom, 9 * day + 300, "שלום מתוק, איך היה היום?"));
        c.upsert(mk(true, "", 9 * day + 200, "היה טוב, סיימתי את ה-README של whatsapp-rs סוף סוף"));
    }
    c.upsert(mk(false, mom, 9 * day, "Call me when you can ❤️"));
    let mut m = mk(true, "", 9 * day - 100, "Will do, Mom");
    m.status = Status::Read;
    c.upsert(m);
    // one of each of the less common kinds
    {
        use crate::store::{Card, CardAct, CardButton, PinnedMsg};
        let b = |label: &str, act: CardAct| CardButton { label: label.into(), act };
        let shared = crate::kinds::share_contacts(&[("Yossi".into(), "972502222222@s.whatsapp.net".into())]);
        if let Some(crate::net::Item::New(m)) = crate::net::convert(&shared, "DEMOCONTACT".into(), false, mom.into(), String::new(), now - 8 * day) {
            c.upsert(m);
        }
        let mut m = mk(false, mom, 8 * day - 100, "Jaffa Port, Tel Aviv");
        m.id = "DEMOPLACE".into();
        m.kind = Kind::Location;
        m.text_in_card = true;
        m.cards = vec![Card {
            title: "Jaffa Port".into(),
            sub: "Tel Aviv-Yafo".into(),
            thumb: gradient_jpeg(200, 100, [170, 211, 223], [242, 239, 233]),
            map: true,
            buttons: vec![b("Open in Google Maps", CardAct::Open("https://www.google.com/maps/search/?api=1&query=32.05,34.75".into()))],
            ..Default::default()
        }];
        c.upsert(m);
        let mut m = mk(false, mom, 8 * day - 200, "*Delivery*\n\nYour parcel arrives today between 12:00 and 14:00.");
        m.id = "DEMOBUTTONS".into();
        m.cards = vec![Card { buttons: vec![b("Track it", CardAct::Open("https://example.com/track".into())), b("Thanks!", CardAct::Reply), b("Copy code", CardAct::Copy("4821".into()))], ..Default::default() }];
        c.upsert(m);
        let mut m = mk(false, mom, 8 * day - 300, "👥 Invitation to join \"Cousins\"");
        m.id = "DEMOINVITE".into();
        m.text_in_card = true;
        m.cards = vec![Card { title: "Cousins".into(), sub: "Group invitation".into(), jid: "1203630001@g.us".into(), person: true, buttons: vec![b("Join group", CardAct::Join { group: "1203630001@g.us".into(), code: "x".into(), expires: 0 })], ..Default::default() }];
        c.upsert(m);
        c.pin(PinnedMsg { id: "DEMOPLACE".into(), ts: now - day, until: now + 6 * day });
        c.pin(PinnedMsg { id: "DEMOBUTTONS".into(), ts: now - day + 1, until: now + 6 * day });
    }
    s.chats.insert(mom.into(), c);

    // more than the phone's 3 pins, pinned on this computer
    for (id, days) in [(alex, 1), (w, 2), (mom, 3)] {
        if let Some(c) = s.chats.get_mut(id) {
            c.local_pin = now - days * day;
        }
    }
    // a hidden chat with unread messages: not listed, never notifies
    let noa = "972505555555@s.whatsapp.net";
    let mut c = Chat { id: noa.into(), hidden: true, unread: 3, ..Default::default() };
    c.upsert(mk(false, noa, 100, "This chat is hidden"));
    s.chats.insert(noa.into(), c);

    // a Hebrew name
    let hebrew = "972506666666@s.whatsapp.net";
    let mut c = Chat { id: hebrew.into(), ..Default::default() };
    c.upsert(mk(false, hebrew, 12 * day, "נתראה ביום חמישי בצה\"ל, או hello brave world"));
    if !english {
        s.chats.insert(hebrew.into(), c);
    }

    for (i, h) in ["demo-1", "demo-2", "demo-4", "demo-5"].iter().enumerate() {
        s.stickers.push(crate::store::FavSticker { hash: h.to_string(), proto: vec![], ts: now - i as i64 });
    }

    let ronen = "972504444444@s.whatsapp.net";
    let mut c = Chat { id: ronen.into(), archived: true, ..Default::default() };
    c.upsert(mk(false, ronen, 40 * day, "Thanks for the help!"));
    s.chats.insert(ronen.into(), c);

    // status updates: Dana's photo and text (not seen yet), Noa's, Alex's (seen), and yours
    let mut st = Chat { id: crate::net::STATUS.into(), ..Default::default() };
    let mut status = |sid: &str, who: &str, ago: i64, text: &str, bg: u32, seen: bool| {
        let mut m = mk(who.is_empty(), who, ago, text);
        m.id = sid.into();
        m.bg = bg;
        m.status = if seen || who.is_empty() { Status::Read } else { Status::Delivered };
        m
    };
    let mut hike = status("DEMOST1", dana, 3 * 3600, "Morning hike 🌄", 0, false);
    hike.kind = Kind::Image;
    hike.media = Some(Media { thumb: gradient_jpeg(240, 400, [255, 183, 77], [121, 134, 203]), w: 1080, h: 1800, ..Default::default() });
    st.upsert(hike);
    st.upsert(status("DEMOST2", dana, 2 * 3600, "Best coffee in town ☕", 0xFF00897B, false));
    st.upsert(status("DEMOST3", "972505555555@s.whatsapp.net", 5 * 3600, "Exam done!! 🎉🎉", 0xFFD81B60, false));
    st.upsert(status("DEMOST4", alex, 20 * 3600, "Shipping v2 today 🚀", 0xFF1E88E5, true));
    let mut mine = status("DEMOST5", "", 6 * 3600, "Building a WhatsApp client in Rust", 0xFF5E35B1, true);
    // who has seen yours ("Viewed by")
    for (who, ago) in [(dana, 5 * 3600), (alex, 4 * 3600), ("972503333333@s.whatsapp.net", 3600)] {
        mine.note_seen(who, Status::Read, now - ago);
    }
    st.upsert(mine);
    s.chats.insert(crate::net::STATUS.into(), st);
    s.favorites = vec![dana.into(), "120363000000000001@g.us".into()];
    // a call history for the Calls tab
    use crate::store::{CallRec, CallResult as R};
    for (peer, from_me, video, result, secs, ago) in [
        (dana, false, false, R::Missed, 0, 1800),
        (dana, false, false, R::Missed, 0, 1500),
        ("972503333333@s.whatsapp.net", true, false, R::Connected, 754, 3 * 3600),
        ("15551234567@s.whatsapp.net", false, true, R::Connected, 1932, day + 7200),
        ("972502222222@s.whatsapp.net", true, false, R::NoAnswer, 0, day + 3600 * 5),
        ("972503333333@s.whatsapp.net", false, false, R::Declined, 0, 3 * day),
        ("120363000000000001@g.us", false, true, R::Missed, 0, 4 * day),
    ] {
        s.calls.push(CallRec { id: format!("DEMO-CALL-{ago}"), peer: peer.into(), from_me, video, result, secs, ts: now - ago });
    }
    s.calls.sort_by_key(|c| c.ts);
    s
}

/// `--demo --live`: a stream of fake events (typing, messages, receipts, reactions) for chats in the
/// demo store.
pub fn live_event(n: u32) -> Vec<crate::net::Net> {
    use crate::net::{Item, Net};
    let dana = "972501111111@s.whatsapp.net".to_string();
    let fam = "120363000000000001@g.us".to_string();
    let mom = "972503333333@s.whatsapp.net".to_string();
    let now = chrono::Utc::now().timestamp();
    let msg = |chat_sender: &str, text: &str| Msg {
        id: format!("LIVE{n:05}"),
        sender: chat_sender.to_string(),
        ts: now,
        text: text.to_string(),
        status: Status::Delivered,
        ..Default::default()
    };
    match n % 6 {
        0 => vec![Net::Typing { chat: dana.clone(), who: dana.clone(), on: true }],
        1 => vec![Net::Items { items: vec![(dana.clone(), Item::New(msg(&dana, &format!("message number {n} 🙂"))))], live: true }],
        2 => vec![Net::Typing { chat: fam.clone(), who: mom.clone(), on: true }],
        3 => vec![Net::Items { items: vec![(fam.clone(), Item::New(msg(&mom, &format!("family message {n}"))))], live: true }],
        4 => vec![
            Net::Receipt { chat: dana.clone(), ids: vec!["DEMO0005".into()], status: Status::Read, who: dana.clone(), ts: now },
            Net::Items { items: vec![(dana.clone(), Item::React { target: "DEMO0005".into(), who: dana.clone(), emoji: "😂".into() })], live: true },
        ],
        _ => vec![Net::Items { items: vec![(mom.clone(), Item::New(msg(&mom, "📷")))], live: true }],
    }
}

/// `--demo --live --history`: an older message for Dana's chat, as a history sync would add.
pub fn old_event(n: u32) -> crate::net::Net {
    let dana = "972501111111@s.whatsapp.net".to_string();
    let m = Msg {
        id: format!("OLD{n:05}"),
        sender: dana.clone(),
        ts: chrono::Utc::now().timestamp() - 40 * 86400 - n as i64 * 3600,
        text: format!("older message {n}
from a history sync"),
        status: Status::Read,
        ..Default::default()
    };
    crate::net::Net::Items { items: vec![(dana, crate::net::Item::New(m))], live: false }
}

/// `--demo`: Dana is online, Alex was last seen yesterday evening.
/// Dana, who the demo's calls are with.
pub fn dana() -> String {
    "972501111111@s.whatsapp.net".to_string()
}

pub fn presence() -> std::collections::HashMap<String, (bool, Option<i64>)> {
    use chrono::{Duration, Local, TimeZone};
    let yesterday = (Local::now() - Duration::days(1)).date_naive().and_hms_opt(21, 40, 0).and_then(|t| Local.from_local_datetime(&t).single()).map(|t| t.timestamp());
    [("972501111111@s.whatsapp.net", (true, None)), ("15551234567@s.whatsapp.net", (false, yesterday))].into_iter().map(|(j, p)| (j.to_string(), p)).collect()
}

/// `--demo --missed`: two messages for Alex that came while the computer was offline.
pub fn missed_event() -> crate::net::Net {
    let alex = "15551234567@s.whatsapp.net".to_string();
    let now = chrono::Utc::now().timestamp();
    let m = |i: i64, text: &str| Msg { id: format!("MISSED{i}"), sender: alex.clone(), ts: now - 600 + i * 60, text: text.into(), status: Status::Delivered, ..Default::default() };
    let items = vec![(alex.clone(), crate::net::Item::New(m(1, "Sent while your PC was asleep"))), (alex.clone(), crate::net::Item::New(m(2, "And one more")))];
    crate::net::Net::Missed(items)
}

/// Made-up sticker art for `--demo`: a round face in a color picked by the hash.
/// `--demo`'s animated sticker: the face cycling through colors.
pub fn sticker_frames(hash: &str) -> Option<Vec<(egui::ColorImage, u32)>> {
    (hash == "demo-anim").then(|| (0..6).filter_map(|i| sticker_image(&format!("demo-{}", (3 + i) % 6)).map(|f| (f, 150))).collect())
}

pub fn sticker_image(hash: &str) -> Option<egui::ColorImage> {
    let n: usize = if hash == "demo-anim" { 3 } else { hash.trim_start_matches("demo-").parse().ok()? };
    let colors = [[255, 196, 0], [255, 112, 67], [102, 187, 106], [66, 165, 245], [171, 71, 188], [255, 202, 40]];
    let c = colors[n % colors.len()];
    let size = 128usize;
    let mut px = vec![egui::Color32::TRANSPARENT; size * size];
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 - 64.0, y as f32 - 64.0);
            let d = (fx * fx + fy * fy).sqrt();
            let eye = |ex: f32| ((x as f32 - ex).powi(2) + (y as f32 - 50.0).powi(2)).sqrt() < 8.0;
            let smile = d > 30.0 && d < 38.0 && fy > 8.0;
            px[y * size + x] = if d > 60.0 {
                egui::Color32::TRANSPARENT
            } else if d > 56.0 {
                egui::Color32::WHITE
            } else if eye(46.0) || eye(82.0) || smile {
                egui::Color32::from_rgb(60, 40, 20)
            } else {
                egui::Color32::from_rgb(c[0], c[1], c[2])
            };
        }
    }
    Some(egui::ColorImage::new([size, size], px))
}

/// A made-up voice for `--demo`: syllables of a gliding tone, so playing can be tried.
pub fn voice(seconds: u32) -> crate::audio::Pcm {
    let rate = 48_000u32;
    let n = rate as usize * seconds.max(1) as usize;
    let mut s = Vec::with_capacity(n);
    let mut phase = 0.0f32;
    for i in 0..n {
        let t = i as f32 / rate as f32;
        let syllable = (t * 3.1).fract();
        let env = if syllable < 0.7 { (syllable / 0.7 * std::f32::consts::PI).sin() } else { 0.0 };
        let f = 170.0 + 40.0 * (t * 1.3).sin();
        phase += f / rate as f32 * std::f32::consts::TAU;
        s.push((phase.sin() * 0.6 + (2.0 * phase).sin() * 0.25) * env * 0.4);
    }
    crate::audio::Pcm { samples: std::sync::Arc::new(s), channels: 1, rate }
}
