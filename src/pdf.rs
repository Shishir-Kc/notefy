//! Opens a PDF and draws its pages (hayro) on a worker thread. No UI.

use eframe::egui::{ColorImage, Vec2, vec2};
use hayro::{
    PixmapSettings, RenderCache, RenderSettings,
    hayro_interpret::InterpreterSettings,
    hayro_syntax::{LoadPdfError, Pdf},
    render,
    vello_cpu::color::palette::css::WHITE,
};
use std::{
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
};

pub(crate) enum Event {
    /// Size of every page in points, or why the file can't be shown. Always the first event.
    Opened(Result<Vec<Vec2>, String>),
    /// A requested page drawn at `scale` pixels per point (`None` = it can't be drawn).
    Page {
        page: usize,
        scale: f32,
        image: Option<ColorImage>,
    },
}

/// An open PDF; dropping it stops its thread.
pub(crate) struct Doc {
    /// Page number and scale to draw.
    pub(crate) tx: Sender<(usize, f32)>,
    pub(crate) rx: Receiver<Event>,
}

/// Open `path`; `wake` is called after each event (repaint).
// shortcut: a page that never finishes drawing keeps its thread; needs its own process to be stopped
pub(crate) fn open(path: PathBuf, wake: impl Fn() + Send + 'static) -> Doc {
    let (tx, jobs) = channel::<(usize, f32)>();
    let (out, rx) = channel();
    let work = move || {
        let send = |e| {
            let ok = out.send(e).is_ok();
            wake();
            ok
        };
        let pdf = match fs::read(&path) {
            Ok(bytes) => safely(|| Pdf::new(Arc::new(bytes))),
            Err(e) => {
                send(Event::Opened(Err(format!("Can't read the file: {e}"))));
                return;
            }
        };
        let pdf = match pdf {
            Some(Ok(pdf)) => pdf,
            Some(Err(LoadPdfError::Decryption(_))) => {
                send(Event::Opened(Err("This PDF is password-protected".into())));
                return;
            }
            _ => {
                send(Event::Opened(Err("This is not a readable PDF".into())));
                return;
            }
        };
        let sizes = safely(|| pdf.pages().iter().map(page_size).collect::<Vec<_>>())
            .filter(|s| !s.is_empty())
            .ok_or("This PDF has no pages".to_string());
        let ok = sizes.is_ok();
        if !send(Event::Opened(sizes)) || !ok {
            return;
        }
        while let Ok((page, scale)) = jobs.recv() {
            let image = safely(|| draw(&pdf, page, scale)).flatten();
            if !send(Event::Page { page, scale, image }) {
                return;
            }
        }
    };
    // a deeply nested file must not overflow the stack: that would end the whole app
    let spawned = thread::Builder::new().stack_size(64 << 20).spawn(work);
    if spawned.is_err() {
        eprintln!("notefy: no thread for the PDF viewer");
    }
    Doc { tx, rx }
}

/// A broken file must not take the app down.
fn safely<T>(f: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(f)).ok()
}

/// Page size in points, kept within what can be laid out whatever the file claims.
fn page_size(page: &hayro::hayro_syntax::page::Page<'_>) -> Vec2 {
    let (w, h) = page.render_dimensions();
    let sane = |x: f32| {
        if x.is_finite() {
            x.clamp(1.0, 14400.0)
        } else {
            612.0
        }
    };
    vec2(sane(w), sane(h))
}

fn draw(pdf: &Pdf, page: usize, scale: f32) -> Option<ColorImage> {
    let page = pdf.pages().get(page)?;
    let (w, h) = page.render_dimensions();
    // under a pixel can't be drawn, over this (a page size hidden by `page_size`) eats memory
    if !(1.0..=16384.0).contains(&(w * scale)) || !(1.0..=16384.0).contains(&(h * scale)) {
        return None;
    }
    // a new cache per page: it can't be emptied and would grow with the file
    let pixmap = render(
        page,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    let size = [pixmap.width() as usize, pixmap.height() as usize];
    Some(ColorImage::from_rgba_premultiplied(
        size,
        pixmap.data_as_u8_slice(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(name: &str, bytes: &[u8]) -> (Doc, Result<Vec<Vec2>, String>) {
        let f = std::env::temp_dir().join(format!("notefy-{}-{name}", std::process::id()));
        fs::write(&f, bytes).unwrap();
        let doc = open(f.clone(), || {});
        let first = doc.rx.recv().unwrap();
        fs::remove_file(f).unwrap();
        match first {
            Event::Opened(r) => (doc, r),
            Event::Page { .. } => panic!("page before open"),
        }
    }

    #[test]
    fn draws_pages_and_survives_bad_files() {
        let stream = "1 0 0 rg 0 0 100 50 re f";
        let pdf = format!(
            "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
             2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
             3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R>>endobj\n\
             4 0 obj<</Length {}>>stream\n{stream}\nendstream endobj\n\
             trailer<</Root 1 0 R>>\n",
            stream.len()
        );
        let (doc, sizes) = opened("ok.pdf", pdf.as_bytes());
        assert_eq!(sizes.unwrap(), [vec2(200.0, 100.0)]);
        let image = |page, scale| {
            doc.tx.send((page, scale)).unwrap();
            match doc.rx.recv().unwrap() {
                Event::Page { image, .. } => image,
                Event::Opened(_) => panic!("opened twice"),
            }
        };
        let img = image(0, 2.0).unwrap();
        assert_eq!(img.size, [400, 200]);
        assert_eq!(img[(10, 190)].to_array(), [255, 0, 0, 255]); // bottom left
        assert_eq!(img[(390, 10)].to_array(), [255; 4]); // paper
        assert!(image(0, 1e6).is_none() && image(0, 0.0).is_none() && image(7, 1.0).is_none());

        assert!(opened("junk.pdf", b"not a pdf").1.is_err());
        assert!(opened("empty.pdf", b"").1.is_err());
    }
}
