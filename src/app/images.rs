//! Images in notes: `![alt](file)` alone on a line, read on a worker thread and painted in the
//! room `live::layout` leaves for them.

use super::*;
use crate::live;
use eframe::egui::{ColorImage, ImageData, TextureHandle, TextureOptions};
use std::{rc::Rc, time::SystemTime};

/// Longest side kept in memory: sharp at the width of the text on a 2x screen.
const MAX_SIDE: u32 = 1600;

/// An image file of the open note, as it was at `time`.
#[derive(Clone)]
pub(crate) struct NoteImage {
    time: SystemTime,
    /// `None` = can't be read; the note then shows its Markdown. The pixels are kept for the
    /// PDF export, whose egui context needs textures of its own.
    shown: Option<(Arc<ColorImage>, TextureHandle)>,
}

impl NoteImage {
    pub(crate) fn texture_id(&self) -> Option<egui::TextureId> {
        self.shown.as_ref().map(|s| s.1.id())
    }
}

/// By file; only those of the open note.
pub(crate) type Images = HashMap<PathBuf, NoteImage>;

/// A file read by the worker.
pub(crate) type Loaded = (PathBuf, SystemTime, Option<ColorImage>);

fn texture(ctx: &egui::Context, pixels: &Arc<ColorImage>) -> TextureHandle {
    let data = ImageData::Color(pixels.clone());
    ctx.load_texture("note-image", data, TextureOptions::LINEAR)
}

impl Notefy {
    /// The open note's images by link target, as far as they are loaded; starts loading the
    /// others, and those whose file changed.
    pub(crate) fn note_images(
        &mut self,
        ctx: &egui::Context,
    ) -> Rc<HashMap<String, TextureHandle>> {
        while let Some(rx) = &self.images_rx {
            match rx.try_recv() {
                Ok((path, time, pixels)) => {
                    let shown = pixels.map(Arc::new).map(|p| (p.clone(), texture(ctx, &p)));
                    self.images.insert(path, NoteImage { time, shown });
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.images_rx = None,
            }
        }
        let dir = self.base_dir();
        let used: Vec<(String, PathBuf)> = live::images(&self.buffer)
            .into_iter()
            .filter_map(|(_, _, t)| Some((t.to_string(), find_image(&self.vault, &dir, t)?)))
            .collect();
        self.images.retain(|p, _| used.iter().any(|u| u.1 == *p));
        if self.images_rx.is_none() {
            let mut due: Vec<(PathBuf, SystemTime)> = vec![];
            for (_, path) in &used {
                if let Ok(time) = fs::metadata(path).and_then(|m| m.modified())
                    && self.images.get(path).is_none_or(|i| i.time != time)
                    && due.iter().all(|d| d.0 != *path)
                {
                    due.push((path.clone(), time));
                }
            }
            if !due.is_empty() {
                let (tx, rx) = channel();
                self.images_rx = Some(rx);
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    for (path, time) in due {
                        // files are untrusted: a decoder that panics only loses its image
                        let pixels = std::panic::catch_unwind(|| read(&path)).ok().flatten();
                        if tx.send((path, time, pixels)).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                });
            }
        }
        let shown = used.into_iter().filter_map(|(target, path)| {
            let (_, t) = self.images.get(&path)?.shown.as_ref()?;
            Some((target, t.clone()))
        });
        Rc::new(shown.collect())
    }

    /// The loaded images as textures of another egui context.
    pub(crate) fn images_for(&self, ctx: &egui::Context) -> Images {
        let mut images = self.images.clone();
        for (pixels, t) in images.values_mut().filter_map(|i| i.shown.as_mut()) {
            *t = texture(ctx, pixels);
        }
        images
    }
}

/// Decode an image file, upright and at most `MAX_SIDE` long. The `image` crate's default
/// limits stop a small file from asking for gigabytes of pixels.
fn read(path: &Path) -> Option<ColorImage> {
    use image::ImageDecoder;
    let file = image::ImageReader::open(path).ok()?;
    let mut decoder = file.with_guessed_format().ok()?.into_decoder().ok()?;
    let turned = decoder.orientation().ok()?; // phone photos lie on their side
    let mut img = image::DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(turned);
    if img.width().max(img.height()) > MAX_SIDE {
        img = img.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle);
    }
    let img = img.into_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, &img))
}

/// Paint the images over the lines `live::layout` hid for them.
pub(crate) fn draw_images(
    ui: &egui::Ui,
    galley: &egui::Galley,
    pos: egui::Pos2,
    src: &str,
    reveal: &Option<std::ops::RangeInclusive<usize>>,
    th: &live::Theme,
) {
    for (line, ch, target) in live::images(src) {
        let Some(t) = th.images.get(target) else {
            continue;
        };
        if reveal.as_ref().is_some_and(|r| r.contains(&line)) {
            continue; // being edited: shown as text
        }
        let row = galley
            .pos_from_cursor(egui::text::CCursor::new(ch))
            .translate(pos.to_vec2());
        let size = live::image_size(t.size_vec2(), th.size, galley.job.wrap.max_width);
        let min = egui::pos2(pos.x, row.center().y - size.y / 2.0);
        ui.painter().image(
            t.id(),
            egui::Rect::from_min_size(min, size),
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_loaded_and_drawn() {
        let dir = std::env::temp_dir().join(format!("notefy-images-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("attachments")).unwrap();
        let navy = image::RgbImage::from_pixel(3200, 800, image::Rgb([10, 20, 100]));
        navy.save(dir.join("attachments/a (1).png")).unwrap();
        fs::write(dir.join("broken.png"), "no image").unwrap();
        let note = dir.join("n.md");
        let md = "![a](<attachments/a (1).png>)\n\n![b](broken.png)\n\n![c](gone.png)\n";
        fs::write(&note, md).unwrap();
        let mut app = Notefy::with_vault(dir.clone());
        app.open(note);
        let ctx = egui::Context::default();
        let start = Instant::now();
        while app.images.len() < 2 {
            assert!(start.elapsed() < Duration::from_secs(60), "not loaded");
            app.note_images(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        let shown = app.note_images(&ctx);
        assert_eq!(shown.len(), 1); // the others stay text
        assert_eq!(shown["<attachments/a (1).png>"].size(), [1600, 400]);

        // the export draws it too, with textures of its own context, and gives ours back
        let ours = app.images[&dir.join("attachments/a (1).png")].clone();
        let pdf = app.draw_sheet().pdf(false);
        assert!(pdf.starts_with(b"%PDF"));
        let after = &app.images[&dir.join("attachments/a (1).png")];
        let id = |i: &NoteImage| i.shown.as_ref().unwrap().1.id();
        assert_eq!(id(after), id(&ours));

        // another note: nothing is kept
        app.buffer = String::new();
        app.note_images(&ctx);
        assert!(app.images.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
