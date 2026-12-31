//! Places to send: where you are (Windows' location service), a map link or coordinates you
//! paste, or a search on OpenStreetMap, and a little map of the spot from OpenStreetMap's tiles.

use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub lat: f64,
    pub lon: f64,
    pub name: String,
    pub address: String,
    /// How sure Windows is of your own location, in meters (0 for a place).
    pub accuracy: f64,
}

impl Place {
    /// "32.08530, 34.78180"
    pub fn coords(&self) -> String {
        format!("{:.5}, {:.5}", self.lat, self.lon)
    }

    /// How close the map should be: a spot up close, a rough fix of where you are less so.
    pub fn zoom(&self) -> u32 {
        match self.accuracy {
            a if a <= 0.0 => 16,
            a if a < 60.0 => 17,
            a if a < 250.0 => 16,
            a if a < 1200.0 => 14,
            a if a < 6000.0 => 12,
            _ => 10,
        }
    }
}

fn agent() -> ureq::Agent {
    // OpenStreetMap asks apps to say who they are
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .user_agent(concat!("WhatsApp-rs/", env!("CARGO_PKG_VERSION"), " (+https://github.com/Daniel-Geron/Whatsapp-rs)"))
        .build()
        .into()
}

// ------------------------------------------------------------------ where you are

/// Where this PC is, from Windows' location service (Wi-Fi, or GPS where there is one).
pub fn here() -> Result<Place, String> {
    if crate::sys::headless() {
        // the window-less test mode never asks Windows
        return Ok(Place { lat: 32.0853, lon: 34.7818, accuracy: 40.0, ..Default::default() });
    }
    use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator, PositionAccuracy};
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    let blocked = "Windows isn't sharing your location with apps. Turn on Settings → Privacy & security → Location, and \"Let desktop apps access your location\" below it.";
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let r = (|| -> Result<Place, String> {
            if let Ok(op) = Geolocator::RequestAccessAsync() {
                if let Ok(s) = op.join() {
                    if s == GeolocationAccessStatus::Denied {
                        return Err(blocked.into());
                    }
                }
            }
            let g = Geolocator::new().map_err(|e| format!("Windows' location service isn't available ({e})."))?;
            let _ = g.SetDesiredAccuracy(PositionAccuracy::High);
            let pos = g.GetGeopositionAsync().and_then(|op| op.join()).map_err(|e| {
                log::warn!("location: {e}");
                // E_ACCESSDENIED: turned off for apps
                if e.code().0 as u32 == 0x8007_0005 { blocked.to_string() } else { "Windows couldn't tell where you are. Try again, or search for the place.".to_string() }
            })?;
            let c = pos.Coordinate().map_err(|e| e.to_string())?;
            let p = c.Point().and_then(|p| p.Position()).map_err(|e| e.to_string())?;
            Ok(Place { lat: p.Latitude, lon: p.Longitude, accuracy: c.Accuracy().unwrap_or(0.0), ..Default::default() })
        })();
        if com {
            CoUninitialize();
        }
        r
    }
}

// ------------------------------------------------------------------ links and coordinates

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                Ok(v) => {
                    out.push(v);
                    i += 3;
                    continue;
                }
                Err(_) => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A latitude and longitude at the start of `s`: "32.08, 34.78", "32.08,34.78", "32.08 34.78".
fn pair(s: &str) -> Option<(f64, f64)> {
    let num = |s: &str| -> Option<(f64, usize)> {
        let end = s.char_indices().find(|(i, c)| !(c.is_ascii_digit() || *c == '.' || (*i == 0 && (*c == '-' || *c == '+')))).map_or(s.len(), |(i, _)| i);
        let v: f64 = s[..end].parse().ok()?;
        Some((v, end))
    };
    let s = s.trim_start();
    let (lat, n) = num(s)?;
    let rest = &s[n..];
    let sep = rest.len() - rest.trim_start_matches([',', ' ', ';', '/']).len();
    if sep == 0 {
        return None;
    }
    let (lon, _) = num(&rest[sep..])?;
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) && !(lat == 0.0 && lon == 0.0)).then_some((lat, lon))
}

/// The place in a map link (Google Maps, Apple Maps, Waze, OpenStreetMap, `geo:`) or plain
/// coordinates. Short links (maps.app.goo.gl) are followed first by [`resolve`].
pub fn parse(text: &str) -> Option<Place> {
    let raw = text.trim();
    let s = unescape(raw);
    let at = |lat: f64, lon: f64| Place { lat, lon, ..Default::default() };
    // Google's place pin is the most exact: !3d<lat>!4d<lon>
    if let Some(i) = s.find("!3d") {
        let rest = &s[i + 3..];
        if let Some(j) = rest.find("!4d") {
            if let (Ok(lat), Some(lon)) = (rest[..j].parse::<f64>(), rest[j + 3..].split(['!', '?', '&', '/']).next().and_then(|v| v.parse::<f64>().ok())) {
                return Some(Place { name: google_name(&s), ..at(lat, lon) });
            }
        }
    }
    for key in ["?q=", "&q=", "query=", "?ll=", "&ll=", "sll=", "destination=", "daddr=", "center=", "to=ll.", "geo:", "loc:"] {
        if let Some(i) = s.find(key) {
            if let Some((lat, lon)) = pair(&s[i + key.len()..]) {
                return Some(Place { name: google_name(&s), ..at(lat, lon) });
            }
        }
    }
    if let (Some(a), Some(b)) = (s.find("mlat="), s.find("mlon=")) {
        let num = |i: usize| s[i + 5..].split(['&', '#']).next().and_then(|v| v.parse::<f64>().ok());
        if let (Some(lat), Some(lon)) = (num(a), num(b)) {
            return Some(at(lat, lon));
        }
    }
    if let Some(i) = s.find("#map=") {
        let mut it = s[i + 5..].split('/');
        it.next();
        if let (Some(lat), Some(lon)) = (it.next().and_then(|v| v.parse().ok()), it.next().and_then(|v| v.split(['&', '?']).next()?.parse().ok())) {
            return Some(at(lat, lon));
        }
    }
    if let Some(i) = s.find('@') {
        if let Some((lat, lon)) = pair(&s[i + 1..]) {
            return Some(Place { name: google_name(&s), ..at(lat, lon) });
        }
    }
    // just coordinates (and nothing else)
    let (lat, lon) = pair(&s)?;
    let tail = s.trim().trim_start_matches(|c: char| c.is_ascii_digit() || " .,-+;/".contains(c));
    tail.is_empty().then(|| at(lat, lon))
}

/// The place's name in a Google Maps link: …/maps/place/<name>/@…
fn google_name(s: &str) -> String {
    s.split_once("/place/").and_then(|(_, r)| r.split('/').next()).filter(|n| !n.is_empty() && pair(n).is_none()).map(|n| n.trim().to_string()).unwrap_or_default()
}

/// Is this a link at all (a short one needs following before [`parse`] can read it)?
pub fn is_link(text: &str) -> bool {
    let t = text.trim();
    t.starts_with("http://") || t.starts_with("https://")
}

/// Follows a short map link to where it leads and reads the place there.
pub fn resolve(link: &str) -> Result<Place, String> {
    if let Some(p) = parse(link) {
        return Ok(p);
    }
    use ureq::ResponseExt;
    let resp = agent().get(link.trim()).call().map_err(|e| format!("Couldn't open the link ({e})."))?;
    let to = resp.get_uri().to_string();
    let mut p = parse(&to).ok_or("That link doesn't show a place on a map.")?;
    if p.name.is_empty() {
        p.name = google_name(&unescape(&to));
    }
    Ok(p)
}

// ------------------------------------------------------------------ search

/// Places matching `q`, from OpenStreetMap's search (Nominatim).
pub fn search(q: &str) -> Result<Vec<Place>, String> {
    if crate::sys::headless() && std::env::var_os("WRS_NET").is_none() {
        return Ok(vec![
            Place { lat: 32.0750, lon: 34.7750, name: format!("{q} Center"), address: "Dizengoff Street, Tel Aviv-Yafo, Israel".into(), accuracy: 0.0 },
            Place { lat: 31.7780, lon: 35.2350, name: format!("{q} Market"), address: "Jaffa Road, Jerusalem, Israel".into(), accuracy: 0.0 },
        ]);
    }
    let url = format!("https://nominatim.openstreetmap.org/search?format=jsonv2&limit=6&q={}", escape(q.trim()));
    let mut resp = agent().get(&url).call().map_err(|e| format!("The search didn't answer ({e})."))?;
    let body = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let list: Vec<serde_json::Value> = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    Ok(list
        .iter()
        .filter_map(|v| {
            let num = |k: &str| v.get(k).and_then(|x| x.as_str()).and_then(|x| x.parse::<f64>().ok());
            let full = v.get("display_name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let mut name = v.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            if name.is_empty() {
                name = full.split(", ").next().unwrap_or("").to_string();
            }
            let address = full.strip_prefix(&name).map(|r| r.trim_start_matches(", ").to_string()).unwrap_or(full.clone());
            Some(Place { lat: num("lat")?, lon: num("lon")?, name, address, accuracy: 0.0 })
        })
        .collect())
}

// ------------------------------------------------------------------ the map

/// A `w`×`h` map with the place in the middle, from OpenStreetMap's tiles.
pub fn map(p: &Place, w: u32, h: u32) -> Result<image::RgbImage, String> {
    let z = p.zoom();
    let n = (1u64 << z) as f64 * 256.0;
    let lat = p.lat.clamp(-85.0, 85.0).to_radians();
    let x = (p.lon + 180.0) / 360.0 * n;
    let y = (1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI) / 2.0 * n;
    let (left, top) = ((x - w as f64 / 2.0).floor() as i64, (y - h as f64 / 2.0).floor() as i64);
    let mut out = image::RgbImage::from_pixel(w, h, image::Rgb([0xe0, 0xdf, 0xdb]));
    let tiles = 1i64 << z;
    let agent = agent();
    let mut got = 0;
    for ty in top.div_euclid(256)..=(top + h as i64 - 1).div_euclid(256) {
        if !(0..tiles).contains(&ty) {
            continue;
        }
        for tx in left.div_euclid(256)..=(left + w as i64 - 1).div_euclid(256) {
            let url = format!("https://tile.openstreetmap.org/{z}/{}/{ty}.png", tx.rem_euclid(tiles));
            let Ok(mut resp) = agent.get(&url).call() else { continue };
            let Ok(bytes) = resp.body_mut().with_config().limit(2 << 20).read_to_vec() else { continue };
            let Ok(tile) = image::load_from_memory(&bytes) else { continue };
            let tile = tile.to_rgb8();
            image::imageops::overlay(&mut out, &tile, tx * 256 - left, ty * 256 - top);
            got += 1;
        }
    }
    if got == 0 {
        return Err("The map didn't load.".into());
    }
    Ok(out)
}

/// The map as the small JPEG that rides inside the message.
pub fn thumb(img: &image::RgbImage) -> Vec<u8> {
    let mut out = vec![];
    let _ = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 72).encode_image(img);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_map_links_and_coordinates() {
        let p = parse("32.0853, 34.7818").unwrap();
        assert!((p.lat - 32.0853).abs() < 1e-9 && (p.lon - 34.7818).abs() < 1e-9);
        assert!(parse("32.0853 34.7818").is_some());
        assert!(parse("-33.8688,151.2093").is_some());
        assert_eq!(parse("meet at 5"), None);
        assert_eq!(parse("120.5, 34.2"), None);

        let g = parse("https://www.google.com/maps/place/Dizengoff+Center/@32.0753,34.7744,17z/data=!3m1!4b1!4m6!3m5!1s0x0:0x0!8m2!3d32.07534!4d34.77451").unwrap();
        assert!((g.lat - 32.07534).abs() < 1e-9 && (g.lon - 34.77451).abs() < 1e-9);
        assert_eq!(g.name, "Dizengoff Center");

        let q = parse("https://maps.google.com/?q=31.7767,35.2345").unwrap();
        assert!((q.lat - 31.7767).abs() < 1e-9);
        assert!(parse("https://www.google.com/maps/search/?api=1&query=31.7767%2C35.2345").is_some());
        assert!(parse("https://maps.apple.com/?ll=48.8584,2.2945&q=Eiffel").is_some());
        assert!(parse("https://www.waze.com/ul?ll=40.7580%2C-73.9855&navigate=yes").is_some());
        assert!(parse("https://www.openstreetmap.org/?mlat=51.5007&mlon=-0.1246#map=17/51.5007/-0.1246").is_some());
        assert!(parse("https://www.openstreetmap.org/#map=17/51.5007/-0.1246").is_some());
        assert!(parse("geo:37.7749,-122.4194").is_some());
        assert_eq!(parse("https://maps.app.goo.gl/AbCdEf123"), None);
        assert!(is_link("https://maps.app.goo.gl/AbCdEf123"));
    }

    #[test]
    fn zoom_follows_how_sure_the_fix_is() {
        let mut p = Place::default();
        assert_eq!(p.zoom(), 16);
        p.accuracy = 30.0;
        assert_eq!(p.zoom(), 17);
        p.accuracy = 3000.0;
        assert_eq!(p.zoom(), 12);
    }
}
