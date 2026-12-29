//! A drawn note as a PDF: egui's own triangles painted into page pictures, so a page looks
//! exactly like the app, under an invisible text layer to select and search. No UI.

use eframe::egui::{
    Color32, ColorImage, Context, FullOutput, ImageData, Pos2, Rect, Shape, TextureId,
    epaint::{ClippedShape, Mesh, Primitive, Vertex},
    pos2,
};
use flate2::{Compression, write::ZlibEncoder};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Write as _,
    io::Write as _,
};

/// An A4 page in the app's points (96 per inch), and in PDF points.
pub(crate) const PAGE: [f32; 2] = [794.0, 1123.0];
const A4: [f32; 2] = [595.0, 842.0];
/// Free room above and below the text of a page.
const MARGIN: f32 = 48.0;
/// Pixels per point of the page pictures (288 dpi).
pub(crate) const PPP: f32 = 3.0;

/// A piece of text on one line, for the invisible layer.
struct Run {
    /// Left end of the baseline.
    at: Pos2,
    width: f32,
    size: f32,
    text: String,
}

/// A note drawn on one endless page.
pub(crate) struct Sheet {
    /// What to paint, in order, each only inside its rectangle.
    meshes: Vec<(Rect, Mesh)>,
    textures: HashMap<TextureId, ColorImage>,
    /// The textures that are images of the note: they keep their colors when saving ink.
    photos: HashSet<TextureId>,
    /// Top and bottom of every text row: pages end between them.
    rows: Vec<(f32, f32)>,
    text: Vec<Run>,
    paper: Color32,
}

impl Sheet {
    /// `out`: the first frame of `ctx`, drawn `PPP` pixels per point.
    pub(crate) fn new(
        ctx: &Context,
        mut out: FullOutput,
        paper: Color32,
        photos: HashSet<TextureId>,
    ) -> Self {
        let mut textures = HashMap::new();
        for (id, deltas) in std::mem::take(&mut out.textures_delta.set) {
            for d in deltas {
                let ImageData::Color(img) = d.image;
                match d.pos {
                    None => drop(textures.insert(id, (*img).clone())),
                    Some([x, y]) => {
                        let Some(t) = textures.get_mut(&id) else {
                            continue;
                        };
                        let (w, tw) = (img.size[0], t.size[0]);
                        for (r, line) in img.pixels.chunks(w.max(1)).enumerate() {
                            let to = (y + r) * tw + x;
                            t.pixels[to..to + w].copy_from_slice(line);
                        }
                    }
                }
            }
        }
        let (mut rows, mut text) = (vec![], vec![]);
        for ClippedShape { shape, .. } in &out.shapes {
            read_text(shape, &mut rows, &mut text);
        }
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        let meshes = ctx
            .tessellate(out.shapes, PPP)
            .into_iter()
            .filter_map(|c| match c.primitive {
                Primitive::Mesh(m) => Some((c.clip_rect, m)),
                Primitive::Callback(_) => None,
            })
            .collect();
        Self {
            meshes,
            textures,
            photos,
            rows,
            text,
            paper,
        }
    }

    /// The PDF file; `ink_saving` = dark on white paper. Slow for long notes: not for the UI
    /// thread.
    pub(crate) fn pdf(&self, ink_saving: bool) -> Vec<u8> {
        let mut codes = BTreeMap::new();
        for c in self.text.iter().flat_map(|r| r.text.chars()) {
            let n = codes.len();
            codes.entry(c).or_insert(n);
        }
        let mut chars = vec![' '; codes.len()];
        for (c, n) in &codes {
            chars[*n] = *c;
        }

        // 1 catalog, 2 pages, 3 the empty glyph; the rest in the order made
        let mut objs: Vec<Vec<u8>> = vec![vec![], vec![], stream("", b"600 0 d0")];
        let mut add = |o: Vec<u8>| {
            objs.push(o);
            objs.len()
        };
        let mut fonts = String::new();
        for (f, chars) in chars.chunks(256).enumerate() {
            let map = add(stream("", to_unicode(chars).as_bytes()));
            let font = add(format!(
                "<</Type/Font/Subtype/Type3/FontBBox[0 0 600 1000]/FontMatrix[.001 0 0 .001 0 0]\
                 /Resources<<>>/CharProcs<</g 3 0 R>>/Encoding<</Type/Encoding\
                 /Differences[0{}]>>/FirstChar 0/LastChar 255/Widths[{}]/ToUnicode {map} 0 R>>",
                "/g".repeat(256),
                "600 ".repeat(256),
            )
            .into_bytes());
            let _ = write!(fonts, "/F{f} {font} 0 R");
        }
        let mut kids = String::new();
        let mut n_pages = 0;
        for (from, to) in pages(&self.rows, PAGE[1] - 2.0 * MARGIN) {
            let [w, h] = PAGE.map(|x| (x * PPP) as usize);
            let picture = self.picture(from, to, w, h, ink_saving);
            let image = add(stream(
                &format!(
                    "/Type/XObject/Subtype/Image/Width {w}/Height {h}\
                     /ColorSpace/DeviceRGB/BitsPerComponent 8"
                ),
                &picture,
            ));
            let [aw, ah] = A4;
            let mut c = format!("q {aw} 0 0 {ah} 0 0 cm /I Do Q\nBT 3 Tr\n");
            let (kx, ky) = (aw / PAGE[0], ah / PAGE[1]);
            for r in &self.text {
                if r.at.y <= from || r.at.y > to {
                    continue;
                }
                let n = r.text.chars().count() as f32;
                let stretch = 100.0 * r.width / (n * 0.6 * r.size);
                let (x, y) = (r.at.x * kx, ah - (r.at.y - from + MARGIN) * ky);
                let _ = write!(c, "{stretch:.2} Tz 1 0 0 1 {x:.2} {y:.2} Tm ");
                let mut font = None;
                for ch in r.text.chars() {
                    let code = codes[&ch];
                    if font != Some(code / 256) {
                        if font.is_some() {
                            c.push_str("> Tj ");
                        }
                        font = Some(code / 256);
                        let _ = write!(c, "/F{} {:.2} Tf <", code / 256, r.size * ky);
                    }
                    let _ = write!(c, "{:02x}", code % 256);
                }
                c.push_str("> Tj\n");
            }
            c.push_str("ET");
            let content = add(stream("", c.as_bytes()));
            let page = add(format!(
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 {aw} {ah}]/Contents {content} 0 R\
                 /Resources<</XObject<</I {image} 0 R>>/Font<<{fonts}>>>>>>"
            )
            .into_bytes());
            let _ = write!(kids, "{page} 0 R ");
            n_pages += 1;
        }
        objs[0] = b"<</Type/Catalog/Pages 2 0 R>>".to_vec();
        objs[1] = format!("<</Type/Pages/Kids[{kids}]/Count {n_pages}>>").into_bytes();

        let mut out = b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut xref = format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1);
        for (i, o) in objs.iter().enumerate() {
            let _ = writeln!(xref, "{:010} 00000 n ", out.len());
            out.extend(format!("{} 0 obj\n", i + 1).bytes());
            out.extend(o);
            out.extend(b"\nendobj\n");
        }
        let at = out.len();
        let size = objs.len() + 1;
        out.extend(
            format!("{xref}trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{at}\n%%EOF\n").bytes(),
        );
        out
    }

    /// The page showing the rows between `from` and `to`, as RGB.
    fn picture(&self, from: f32, to: f32, w: usize, h: usize, ink_saving: bool) -> Vec<u8> {
        let [r, g, b, _] = self.paper.to_array();
        let mut img = [r, g, b].repeat(w * h);
        self.paint(&mut img, from, to, w, h, false);
        if ink_saving {
            save_ink(&mut img, self.paper);
        }
        self.paint(&mut img, from, to, w, h, true);
        img
    }

    /// Paint those rows: only the note's images (`photos`), or all but them.
    fn paint(&self, img: &mut [u8], from: f32, to: f32, w: usize, h: usize, photos: bool) {
        // a line on the edge of a row (tables) is drawn whole
        let shown = Rect::everything_below(from - 1.0).intersect(Rect::everything_above(to + 1.0));
        for (clip, mesh) in &self.meshes {
            if self.photos.contains(&mesh.texture_id) != photos {
                continue;
            }
            let Some(tex) = self.textures.get(&mesh.texture_id) else {
                continue;
            };
            let clip = clip.intersect(shown);
            // vertices to pixels
            let place = |p: Pos2| pos2(p.x * PPP, (p.y - from + MARGIN) * PPP);
            let clip = Rect::from_min_max(place(clip.min), place(clip.max));
            for t in mesh.indices.as_chunks::<3>().0 {
                let tri = [t[0], t[1], t[2]].map(|i| {
                    let v = mesh.vertices[i as usize];
                    Vertex {
                        pos: place(v.pos),
                        ..v
                    }
                });
                triangle(img, w, h, clip, tri, tex);
            }
        }
    }
}

/// Swap light and dark in an RGB picture, keeping the hues, with `paper` (a dark gray) and
/// anything darker becoming white.
fn save_ink(img: &mut [u8], paper: Color32) {
    let white = 255 - i32::from(paper.r());
    for px in img.as_chunks_mut::<3>().0 {
        let [r, g, b] = px.map(i32::from);
        let shift = 255 - r.max(g).max(b) - r.min(g).min(b);
        *px = [r, g, b].map(|c| ((c + shift) * 255 / white).min(255) as u8);
    }
}

/// Collect the rows and the visible text of `shape`.
fn read_text(shape: &Shape, rows: &mut Vec<(f32, f32)>, out: &mut Vec<Run>) {
    let t = match shape {
        Shape::Vec(v) => return v.iter().for_each(|s| read_text(s, rows, out)),
        Shape::Text(t) => t,
        _ => return,
    };
    for row in t.galley.rows.iter().filter(|r| !r.glyphs.is_empty()) {
        let rect = row.rect().translate(t.pos.to_vec2());
        rows.push((rect.top(), rect.bottom()));
        let origin = t.pos + row.pos.to_vec2();
        let mut run: Option<Run> = None;
        for g in &row.glyphs {
            // markdown markers are hidden by drawing them tiny (`live`)
            if g.font_height < 2.0 {
                out.extend(run.take());
                continue;
            }
            let at = origin + g.pos.to_vec2();
            let size = g.font_height * 0.75;
            match &mut run {
                Some(r) if (r.at.x + r.width - at.x).abs() < 1.0 && r.size == size => {
                    r.width = at.x + g.advance_width - r.at.x;
                    r.text.push(g.chr);
                }
                _ => {
                    out.extend(run.take());
                    run = Some(Run {
                        at,
                        width: g.advance_width,
                        size,
                        text: g.chr.into(),
                    });
                }
            }
        }
        out.extend(run);
    }
}

/// Where each page starts and ends, at most `height` apart, cutting no row that fits on one.
/// `rows` are sorted by their top.
fn pages(rows: &[(f32, f32)], height: f32) -> Vec<(f32, f32)> {
    let Some(&(first, _)) = rows.first() else {
        return vec![(0.0, height)];
    };
    let end = rows.iter().fold(first, |m, r| m.max(r.1));
    let on_pixel = |y: f32| (y * PPP).round() / PPP;
    let mut out = vec![];
    let mut from = on_pixel(first);
    while end - from > height {
        let full = on_pixel(from + height);
        let mut to = full;
        while let Some(&(top, _)) = rows.iter().find(|r| r.0 < to - 0.5 && r.1 > to + 0.5) {
            // a row taller than a page is cut
            if top <= from + 0.5 {
                to = full;
                break;
            }
            to = on_pixel(top);
        }
        out.push((from, to));
        from = to;
    }
    out.push((from, end));
    out
}

/// Paint a triangle like egui's shader: vertex color × texture, premultiplied, over `img`.
fn triangle(img: &mut [u8], w: usize, h: usize, clip: Rect, t: [Vertex; 3], tex: &ColorImage) {
    // > 0 on one side of a→b; exactly the opposite for b→a, so a pixel on the edge of two
    // triangles is painted by one of them
    let edge = |a: Pos2, b: Pos2, p: Pos2| -> f64 {
        let flip = (a.x, a.y) > (b.x, b.y);
        let (s, e) = if flip { (b, a) } else { (a, b) };
        let [sx, sy, ex, ey, px, py] = [s.x, s.y, e.x, e.y, p.x, p.y].map(f64::from);
        let v = (ex - sx) * (py - sy) - (ey - sy) * (px - sx);
        if flip { -v } else { v }
    };
    let [a, mut b, mut c] = t;
    let mut area = edge(a.pos, b.pos, c.pos);
    if area < 0.0 {
        std::mem::swap(&mut b, &mut c);
        area = -area;
    }
    let bounds = Rect::from_points(&[a.pos, b.pos, c.pos]).intersect(clip);
    if area.is_nan() || area == 0.0 || !bounds.is_positive() {
        return;
    }
    let span = |lo: f32, hi: f32, n: usize| {
        ((lo - 0.5).ceil().max(0.0) as usize)..(((hi - 0.5).ceil().max(0.0) as usize).min(n))
    };
    let owns = |a: Pos2, b: Pos2| (b.y, a.x) < (a.y, b.x);
    let sides = [(b.pos, c.pos), (c.pos, a.pos), (a.pos, b.pos)];
    for y in span(bounds.top(), bounds.bottom(), h) {
        for x in span(bounds.left(), bounds.right(), w) {
            let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
            let k = sides.map(|(s, e)| edge(s, e, p));
            let inside = |i: usize| k[i] > 0.0 || k[i] == 0.0 && owns(sides[i].0, sides[i].1);
            if !(inside(0) && inside(1) && inside(2)) {
                continue;
            }
            let k = k.map(|v| (v / area) as f32);
            let mix = |f: &dyn Fn(&Vertex) -> f32| k[0] * f(&a) + k[1] * f(&b) + k[2] * f(&c);
            let texel = sample(tex, mix(&|v| v.uv.x), mix(&|v| v.uv.y));
            let src: [f32; 4] =
                std::array::from_fn(|i| mix(&|v| f32::from(v.color[i])) * texel[i] / 255.0);
            let at = (y * w + x) * 3;
            for (dst, s) in img[at..at + 3].iter_mut().zip(src) {
                *dst = (s + f32::from(*dst) * (1.0 - src[3] / 255.0)).round() as u8;
            }
        }
    }
}

/// The texture at `u`, `v` (0 to 1), between its pixels.
fn sample(tex: &ColorImage, u: f32, v: f32) -> [f32; 4] {
    let axis = |t: f32, n: usize| {
        let x = (t * n as f32 - 0.5).clamp(0.0, (n - 1) as f32);
        let i = x as usize;
        (i, (i + 1).min(n - 1), x.fract())
    };
    let (x0, x1, fx) = axis(u, tex.size[0]);
    let (y0, y1, fy) = axis(v, tex.size[1]);
    let px = |x: usize, y: usize| tex.pixels[y * tex.size[0] + x].to_array();
    let [a, b, c, d] = [px(x0, y0), px(x1, y0), px(x0, y1), px(x1, y1)];
    std::array::from_fn(|i| {
        let [a, b, c, d] = [a[i], b[i], c[i], d[i]].map(f32::from);
        (a + (b - a) * fx) * (1.0 - fy) + (c + (d - c) * fx) * fy
    })
}

/// A compressed stream object; `dict` = its other entries.
fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut z = ZlibEncoder::new(vec![], Compression::default());
    let done = z.write_all(data).and_then(|_| z.finish());
    let z = done.expect("writing to memory");
    let mut out = format!("<</Length {}/Filter/FlateDecode{dict}>>stream\n", z.len()).into_bytes();
    out.extend(z);
    out.extend(b"\nendstream");
    out
}

/// The CMap telling which characters the codes 0, 1, … of a font are.
fn to_unicode(chars: &[char]) -> String {
    let mut s = String::from(
        "/CIDInit/ProcSet findresource begin 12 dict begin begincmap\n\
         /CMapName/N def/CMapType 2 def\n\
         1 begincodespacerange <00> <ff> endcodespacerange\n",
    );
    // at most 100 entries in a block
    for (k, block) in chars.chunks(100).enumerate() {
        let _ = writeln!(s, "{} beginbfchar", block.len());
        for (i, c) in block.iter().enumerate() {
            let _ = write!(s, "<{:02x}> <", k * 100 + i);
            for unit in c.encode_utf16(&mut [0; 2]) {
                let _ = write!(s, "{unit:04x}");
            }
            s.push_str(">\n");
        }
        s.push_str("endbfchar\n");
    }
    s + "endcmap end end"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_end_between_rows() {
        let rows: Vec<_> = (0..10)
            .map(|i| (i as f32 * 30.0, i as f32 * 30.0 + 30.0))
            .collect();
        assert_eq!(pages(&rows, 100.0)[..2], [(0.0, 90.0), (90.0, 180.0)]);
        assert_eq!(pages(&rows, 100.0).last(), Some(&(270.0, 300.0)));
        // a small row inside a tall one doesn't make a break in it
        assert_eq!(
            pages(&[(0.0, 50.0), (50.0, 120.0), (60.0, 70.0)], 100.0),
            [(0.0, 50.0), (50.0, 120.0)]
        );
        // taller than a page: cut
        let tall = pages(&[(0.0, 10.0), (10.0, 260.0)], 100.0);
        assert_eq!(
            tall,
            [(0.0, 10.0), (10.0, 110.0), (110.0, 210.0), (210.0, 260.0)]
        );
        assert_eq!(pages(&[], 100.0).len(), 1);
    }

    #[test]
    fn ink_saving_is_dark_on_white() {
        let p = &crate::theme::DARK;
        let saved = |c: Color32| {
            let mut px = [c.r(), c.g(), c.b()];
            save_ink(&mut px, p.bg);
            px
        };
        assert_eq!(saved(p.bg), [255; 3]);
        assert_eq!(saved(Color32::BLACK), [255; 3]);
        assert!(saved(p.text).iter().all(|c| *c < 40));
        let [r, g, b] = saved(p.link); // still a brown, readable on white
        assert!(r > g && g > b && r < 140, "{r} {g} {b}");
    }

    #[test]
    fn photos_keep_their_colors() {
        let ctx = Context::default();
        let navy = Color32::from_rgb(10, 20, 100);
        let load = |c| ctx.load_texture("t", ColorImage::filled([1, 1], c), Default::default());
        let (photo, other) = (load(navy), load(navy));
        let out = ctx.run_ui(Default::default(), |ui| {
            for (t, x) in [(&photo, 0.0), (&other, 20.0)] {
                let at = Rect::from_min_size(pos2(x, 0.0), [20.0, 20.0].into());
                let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                ui.painter().image(t.id(), at, uv, Color32::WHITE);
            }
        });
        let paper = crate::theme::DARK.bg;
        let sheet = Sheet::new(&ctx, out, paper, [photo.id()].into());
        let (w, h) = (180, 300);
        for ink_saving in [false, true] {
            let img = sheet.picture(0.0, 20.0, w, h, ink_saving);
            let at = |x: usize| {
                let i = ((MARGIN + 10.0) * PPP) as usize * w + x;
                [img[i * 3], img[i * 3 + 1], img[i * 3 + 2]]
            };
            assert_eq!(at(30), [10, 20, 100]);
            assert_eq!(at(90) == [10, 20, 100], !ink_saving);
            assert_eq!(at(150) == [255; 3], ink_saving);
        }
    }

    #[test]
    fn neighbours_cover_each_pixel_once() {
        let tex = ColorImage::filled([1, 1], Color32::WHITE);
        let v = |x: f32, y: f32| Vertex {
            pos: pos2(x, y),
            uv: Pos2::ZERO,
            color: Color32::from_rgba_premultiplied(100, 0, 0, 0), // adds up where painted twice
        };
        let mut img = vec![0; 8 * 8 * 3];
        let [a, b, c, d] = [v(1.0, 1.0), v(7.0, 1.0), v(7.0, 7.0), v(1.0, 7.0)];
        for t in [[a, b, c], [a, d, c]] {
            triangle(&mut img, 8, 8, Rect::EVERYTHING, t, &tex);
        }
        for (i, px) in img.chunks(3).enumerate() {
            let inside = (1..7).contains(&(i % 8)) && (1..7).contains(&(i / 8));
            assert_eq!(px[0], if inside { 100 } else { 0 }, "{i}");
        }
    }
}
