//! Opens a PDF, draws its pages and reads their text (hayro) on a worker thread. No UI.

use eframe::egui::{ColorImage, Pos2, Rect, Vec2, pos2, vec2};
use hayro::{
    PixmapSettings, RenderCache, RenderSettings,
    hayro_interpret::{
        self as interpret, BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image,
        ImageDrawProps, InterpreterCache, InterpreterSettings, SoftMask, TransformExt,
        font::{Glyph, GlyphRun},
        hayro_cmap::BfString,
    },
    hayro_syntax::{LoadPdfError, Pdf},
    kurbo::{self, Affine, BezPath},
    render,
    vello_cpu::color::palette::css::WHITE,
};
use std::{
    fs, io,
    ops::Range,
    panic::{AssertUnwindSafe, catch_unwind},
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
        /// The page's text, if asked for.
        text: Option<Vec<Char>>,
    },
}

/// A page to draw.
pub(crate) struct Job {
    pub(crate) page: usize,
    pub(crate) scale: f32,
    /// Read its text, too.
    pub(crate) text: bool,
}

/// A character (or ligature) on a page.
pub(crate) struct Char {
    pub(crate) text: String,
    /// Where it is, in points from the page's top left.
    pub(crate) rect: Rect,
}

/// An open PDF; dropping it stops its thread.
pub(crate) struct Doc {
    pub(crate) tx: Sender<Job>,
    pub(crate) rx: Receiver<Event>,
}

/// Open what `source` gives (called on the worker thread); `wake` is called after each event
/// (repaint).
// shortcut: a page that never finishes drawing keeps its thread; needs its own process to be stopped
pub(crate) fn open(
    source: impl FnOnce() -> io::Result<Arc<Vec<u8>>> + Send + 'static,
    wake: impl Fn() + Send + 'static,
) -> Doc {
    let (tx, jobs) = channel::<Job>();
    let (out, rx) = channel();
    let work = move || {
        let send = |e| {
            let ok = out.send(e).is_ok();
            wake();
            ok
        };
        let pdf = match source() {
            Ok(bytes) => safely(|| Pdf::new(bytes)),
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
        while let Ok(Job { page, scale, text }) = jobs.recv() {
            let image = safely(|| draw(&pdf, page, scale)).flatten();
            let text = text.then(|| safely(|| read(&pdf, page)).unwrap_or_default());
            let done = Event::Page {
                page,
                scale,
                image,
                text,
            };
            if !send(done) {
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

/// The text of a PDF's first `max_pages` pages, a page per block (`None` = unreadable).
/// Slow on a big file: call it from a worker thread with a big stack, like `open` does.
pub(crate) fn read_text(path: &std::path::Path, max_pages: usize) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let pdf = safely(|| Pdf::new(Arc::new(bytes)))?.ok()?;
    let pages = safely(|| pdf.pages().len())?;
    let mut out = String::new();
    for page in 0..pages.min(max_pages) {
        let chars = safely(|| read(&pdf, page)).unwrap_or_default();
        out.push_str(&format!("--- page {} ---\n", page + 1));
        out.push_str(text_of(&chars, 0..chars.len()).trim());
        out.push_str("\n\n");
    }
    Some(out)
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

fn read(pdf: &Pdf, page: usize) -> Vec<Char> {
    let Some(page) = pdf.pages().get(page) else {
        return vec![];
    };
    let (w, h) = page.render_dimensions();
    let cache = InterpreterCache::new();
    let mut context = Context::new(
        page.initial_transform(true).to_kurbo(),
        kurbo::Rect::new(0.0, 0.0, w as f64, h as f64),
        &cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut reader = Reader(vec![]);
    interpret::interpret_page(page, &mut context, &mut reader);
    reader.0
}

/// Collects the text instead of drawing.
struct Reader(Vec<Char>);

impl Device<'_> for Reader {
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, '_>, props: DrawProps<'_>, _: &DrawMode) {
        for g in run.glyphs() {
            let mut text = match g.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                None => continue,
            };
            text.retain(|c| !c.is_control());
            if text.is_empty() {
                continue;
            }
            // glyphs are 1000 units to the font size; from below the baseline to above it
            let (width, below, above) = match &**g {
                Glyph::Outline(o) => (o.advance_width().unwrap_or(500.0), -200.0, 800.0),
                // drawn by the file, in units of its own
                Glyph::Type3(t) => {
                    let w = t.advance_width().unwrap_or(0.0);
                    (w, 0.0, w as f64)
                }
            };
            let cell = kurbo::Rect::new(0.0, below, width as f64, above);
            let t: Affine = props.transform * g.transform();
            let r = t.transform_rect_bbox(cell);
            let rect = Rect::from_min_max(
                pos2(r.x0 as f32, r.y0 as f32),
                pos2(r.x1 as f32, r.y1 as f32),
            );
            if rect.is_finite() {
                self.0.push(Char { text, rect });
            }
        }
    }
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'_>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'_, '_>, _: ImageDrawProps<'_>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

fn same_line(a: &Rect, b: &Rect) -> bool {
    (a.center().y - b.center().y).abs() < 0.5 * a.height().max(b.height())
}

/// The place between two characters nearest to `pos`: 0 is before the first one.
pub(crate) fn caret_at(chars: &[Char], pos: Pos2) -> Option<usize> {
    let far = |r: &Rect| {
        let dx = (r.left() - pos.x).max(pos.x - r.right()).max(0.0);
        let dy = (r.top() - pos.y).max(pos.y - r.bottom()).max(0.0);
        // the line beside the pointer rather than the one above it
        dx + 3.0 * dy
    };
    let near = |a: &(usize, &Char), b: &(usize, &Char)| far(&a.1.rect).total_cmp(&far(&b.1.rect));
    let (i, c) = chars.iter().enumerate().min_by(near)?;
    Some(i + usize::from(pos.x > c.rect.center().x))
}

/// The selected part of the page's text. Files often leave spaces and line ends out: the
/// places of the characters tell.
pub(crate) fn text_of(chars: &[Char], range: Range<usize>) -> String {
    let mut out = String::new();
    let mut last: Option<&Char> = None;
    for c in chars.get(range).unwrap_or_default() {
        if let Some(l) = last {
            let gap = c.rect.left() - l.rect.right();
            let blank =
                out.ends_with(char::is_whitespace) || c.text.starts_with(char::is_whitespace);
            if !same_line(&l.rect, &c.rect) {
                out.truncate(out.trim_end_matches(' ').len());
                out.push('\n');
            } else if !blank && gap.abs() > 0.2 * c.rect.height() {
                out.push(' ');
            }
        }
        out.push_str(&c.text);
        last = Some(c);
    }
    out
}

/// One rectangle per selected line.
pub(crate) fn lines_of(chars: &[Char], range: Range<usize>) -> Vec<Rect> {
    let mut out: Vec<Rect> = vec![];
    for c in chars.get(range).unwrap_or_default() {
        match out.last_mut() {
            // a long way off on the same line is the next column
            Some(l)
                if same_line(l, &c.rect)
                    && (c.rect.left() - l.right()).abs() < 2.0 * c.rect.height() =>
            {
                *l = l.union(c.rect);
            }
            _ => out.push(c.rect),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(name: &str, bytes: &[u8]) -> (Doc, Result<Vec<Vec2>, String>) {
        let f = std::env::temp_dir().join(format!("notefy-{}-{name}", std::process::id()));
        fs::write(&f, bytes).unwrap();
        let path = f.clone();
        let doc = open(move || fs::read(path).map(Arc::new), || {});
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
            let text = false;
            doc.tx.send(Job { page, scale, text }).unwrap();
            match doc.rx.recv().unwrap() {
                Event::Page { image, text, .. } => {
                    assert!(text.is_none());
                    image
                }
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

    #[test]
    fn reads_and_selects_text() {
        // no space or line end in the file: "Hello" and "big" are only placed apart
        let stream = "BT /F 10 Tf 20 80 Td (Hello) Tj 40 0 Td (big) Tj -40 -15 Td (World) Tj ET";
        let pdf = format!(
            "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
             2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
             3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R\
             /Resources<</Font<</F 5 0 R>>>>>>endobj\n\
             4 0 obj<</Length {}>>stream\n{stream}\nendstream endobj\n\
             5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\n\
             trailer<</Root 1 0 R>>\n",
            stream.len()
        );
        let (doc, _) = opened("text.pdf", pdf.as_bytes());
        let job = Job {
            page: 0,
            scale: 1.0,
            text: true,
        };
        doc.tx.send(job).unwrap();
        let Event::Page { text: Some(c), .. } = doc.rx.recv().unwrap() else {
            panic!("no text");
        };
        assert_eq!(text_of(&c, 0..c.len()), "Hello big\nWorld");
        assert_eq!(text_of(&c, 1..4), "ell");
        assert_eq!(text_of(&c, 3..999), "");
        // "H" starts at (20, 80) from the bottom left of a 100 high page
        let h = c[0].rect;
        assert!(
            (h.left() - 20.0).abs() < 0.1 && h.top() < 20.0 && h.bottom() > 20.0,
            "{h:?}"
        );
        assert!(h.width() > 5.0 && h.width() < 9.0, "{h:?}");

        assert_eq!(caret_at(&c, h.left_center()), Some(0));
        assert_eq!(caret_at(&c, h.right_center() - vec2(0.5, 0.0)), Some(1));
        assert_eq!(caret_at(&c, pos2(199.0, 18.0)), Some(8)); // right of the first line
        assert_eq!(caret_at(&c, pos2(0.0, 99.0)), Some(8)); // before "World"
        assert_eq!(caret_at(&[], pos2(0.0, 0.0)), None);
        assert_eq!(lines_of(&c, 0..c.len()).len(), 2);
        assert!(lines_of(&c, 3..3).is_empty());
    }
}
