//! Reading documents inside the app: PDFs through Windows' own PDF renderer
//! (Windows.Data.Pdf), page by page as they scroll into view, and plain text files.

use egui::{ColorImage, TextureHandle};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

pub enum Doc {
    Pdf(Pdf),
    Text(String),
}

/// Files the viewer can show.
pub fn can_show(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    ext == "pdf" || is_text(&ext)
}

fn is_text(ext: &str) -> bool {
    matches!(ext, "txt" | "log" | "md" | "csv" | "json" | "ini" | "cfg" | "toml" | "yaml" | "yml" | "srt" | "vtt")
}

pub fn open(path: &Path, name: &str) -> Result<Doc, String> {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if is_text(&ext) {
        let b = std::fs::read(path).map_err(|e| e.to_string())?;
        let cut = b.len().min(2 << 20);
        let mut s = String::from_utf8_lossy(&b[..cut]).into_owned();
        if cut < b.len() {
            s.push_str("\n\n… (the rest is too long to show here; save the file to read it all)");
        }
        return Ok(Doc::Text(s.trim_start_matches('\u{feff}').to_string()));
    }
    Pdf::open(path).map(Doc::Pdf)
}

pub struct Pdf {
    /// Each page's size in points.
    pub sizes: Vec<(f32, f32)>,
    req: Sender<(usize, u32)>,
    got: Receiver<(usize, u32, Option<ColorImage>)>,
    /// Rendered pages: texture, the width it was rendered at, the pass it last showed in.
    pages: HashMap<usize, (TextureHandle, u32, u64)>,
    asked: HashSet<(usize, u32)>,
}

impl Pdf {
    fn open(path: &Path) -> Result<Pdf, String> {
        let (req, rrx) = std::sync::mpsc::channel::<(usize, u32)>();
        let (gtx, got) = std::sync::mpsc::channel();
        let (stx, srx) = std::sync::mpsc::channel::<Result<Vec<(f32, f32)>, String>>();
        let path = path.to_path_buf();
        std::thread::Builder::new()
            .name("pdf".into())
            .spawn(move || pdf_thread(&path, stx, rrx, gtx))
            .map_err(|e| e.to_string())?;
        let sizes = srx.recv_timeout(Duration::from_secs(20)).map_err(|_| "The PDF didn't open.".to_string())??;
        if sizes.is_empty() {
            return Err("This PDF has no pages.".into());
        }
        Ok(Pdf { sizes, req, got, pages: HashMap::new(), asked: HashSet::new() })
    }

    /// Page `i` drawn `px` pixels wide, once rendered (an older, other-sized copy meanwhile).
    pub fn page(&mut self, ctx: &egui::Context, i: usize, px: u32) -> Option<TextureHandle> {
        while let Ok((p, w, img)) = self.got.try_recv() {
            self.asked.remove(&(p, w));
            if let Some(img) = img {
                let t = ctx.load_texture(format!("pdf-{p}-{w}"), img, egui::TextureOptions::LINEAR);
                self.pages.insert(p, (t, w, ctx.cumulative_pass_nr()));
            }
        }
        let pass = ctx.cumulative_pass_nr();
        // re-render only when the size changed noticeably (window resized, zoomed)
        let have = self.pages.get_mut(&i).map(|(t, w, seen)| {
            *seen = pass;
            (t.clone(), *w)
        });
        let stale = have.as_ref().is_none_or(|(_, w)| (*w as f32 - px as f32).abs() > px as f32 * 0.15);
        if stale && self.asked.insert((i, px)) {
            let _ = self.req.send((i, px));
        }
        if stale {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        have.map(|(t, _)| t)
    }

    /// Frees pages that haven't been on screen for a while.
    pub fn forget_hidden(&mut self, pass: u64) {
        self.pages.retain(|_, (_, _, seen)| *seen + 60 >= pass);
    }
}

fn pdf_thread(path: &Path, sizes: Sender<Result<Vec<(f32, f32)>, String>>, req: Receiver<(usize, u32)>, got: Sender<(usize, u32, Option<ColorImage>)>) {
    use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
    use windows::Storage::StorageFile;
    use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let doc = (|| -> windows::core::Result<PdfDocument> {
        let file = StorageFile::GetFileFromPathAsync(&windows::core::HSTRING::from(path.as_os_str()))?.join()?;
        PdfDocument::LoadFromFileAsync(&file)?.join()
    })();
    let doc = match doc {
        Ok(d) => d,
        Err(e) => {
            let msg = if e.message().to_lowercase().contains("password") { "This PDF is password-protected.".to_string() } else { format!("Can't open this PDF: {}", e.message()) };
            let _ = sizes.send(Err(msg));
            return;
        }
    };
    let n = doc.PageCount().unwrap_or(0) as usize;
    let list = (0..n)
        .map(|i| doc.GetPage(i as u32).and_then(|p| p.Size()).map(|s| (s.Width, s.Height)).unwrap_or((612.0, 792.0)))
        .collect();
    let _ = sizes.send(Ok(list));
    while let Ok(first) = req.recv() {
        // the newest requests first: those are the pages on screen now
        let mut todo = vec![first];
        while let Ok(r) = req.try_recv() {
            todo.push(r);
        }
        for (i, w) in todo.into_iter().rev() {
            let img = (|| -> windows::core::Result<Vec<u8>> {
                let page = doc.GetPage(i as u32)?;
                let opts = PdfPageRenderOptions::new()?;
                opts.SetDestinationWidth(w.clamp(64, 4000))?;
                let stream = InMemoryRandomAccessStream::new()?;
                page.RenderWithOptionsToStreamAsync(&stream, &opts)?.join()?;
                let size = stream.Size()? as u32;
                let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
                reader.LoadAsync(size)?.join()?;
                let mut buf = vec![0u8; size as usize];
                reader.ReadBytes(&mut buf)?;
                Ok(buf)
            })()
            .ok()
            .and_then(|png| crate::media::load(&png))
            .map(|img| {
                let rgba = img.to_rgba8();
                ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw())
            });
            if got.send((i, w, img)).is_err() {
                return;
            }
        }
    }
}
