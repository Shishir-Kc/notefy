//! LaTeX formulas (`$x^2$`) typeset by RaTeX into textures, cached per formula.

use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions, Vec2, vec2};
use ratex_layout::{LayoutOptions, layout, to_display_list};
use ratex_render::{RenderOptions, render_to_png};
use ratex_types::{color::Color, math_style::MathStyle};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

/// Font size formulas are typeset at; the drawn size comes from `Formula::size`.
const FONT: f32 = 16.0;
/// Formulas are drawn this much larger than the text: their font's letters are smaller.
const SCALE: f32 = 1.35;
/// Transparent margin, so antialiased edges aren't cut.
const MARGIN: f32 = 1.0;
/// Most pixels of a formula; RaTeX refuses more than 16.7 million.
const MAX_PIXELS: f32 = 16e6;

/// A typeset formula: white on transparent, so drawing it can tint it.
pub struct Formula {
    pub texture: TextureHandle,
    /// Width and height in font sizes (em).
    pub size: Vec2,
    /// Distance from the top to the baseline, in em.
    pub ascent: f32,
}

/// Formulas by (LaTeX, display style); `None` = invalid LaTeX.
// shortcut: never evicted, drop old entries if notes with thousands of formulas show up
pub type Cache = Rc<RefCell<HashMap<(String, bool), Option<Rc<Formula>>>>>;

#[derive(Clone)]
pub struct Math {
    pub ctx: Context,
    pub cache: Cache,
}

impl Math {
    /// The typeset formula, or `None` if `tex` isn't valid.
    pub fn get(&self, tex: &str, display: bool) -> Option<Rc<Formula>> {
        let key = (tex.to_string(), display);
        if let Some(f) = self.cache.borrow().get(&key) {
            return f.clone();
        }
        let f = typeset(&self.ctx, tex, display).map(Rc::new);
        self.cache.borrow_mut().insert(key, f.clone());
        f
    }

    /// `get`, only if `wanted` (don't typeset what is being typed).
    pub fn get_if(&self, wanted: bool, tex: &str, display: bool) -> Option<Rc<Formula>> {
        wanted.then(|| self.get(tex, display)).flatten()
    }
}

fn typeset(ctx: &Context, tex: &str, display: bool) -> Option<Formula> {
    // twice the size on screen keeps formulas sharp in headings
    let density = ctx.pixels_per_point() * 2.0 * SCALE;
    let max_side = ctx.input(|i| i.max_texture_side) as f32;
    let render = || {
        let options = LayoutOptions {
            style: if display {
                MathStyle::Display
            } else {
                MathStyle::Text
            },
            color: Color {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            ..Default::default()
        };
        let list = to_display_list(&layout(&ratex_parser::parse(tex).ok()?, &options));
        // a very big one is drawn coarser rather than not at all
        let w = list.width as f32 * FONT + 2.0 * MARGIN;
        let h = (list.height + list.depth) as f32 * FONT + 2.0 * MARGIN;
        let density = density
            .min((max_side - 2.0) / w.max(h))
            .min((MAX_PIXELS / (w * h)).sqrt());
        let options = RenderOptions {
            font_size: FONT,
            padding: MARGIN,
            device_pixel_ratio: density,
            background_color: Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            },
            ..Default::default()
        };
        let png = render_to_png(&list, &options).ok()?;
        let img = eframe::icon_data::from_png_bytes(&png).ok()?;
        Some((list.height as f32, density, img))
    };
    // any user text gets here: a bug in the typesetter must not take unsaved notes down
    let (height, density, img) = std::panic::catch_unwind(render).ok()??;
    let px = [img.width as usize, img.height as usize];
    if px[0].max(px[1]) > ctx.input(|i| i.max_texture_side) {
        return None;
    }
    let em = FONT * density / SCALE;
    Some(Formula {
        texture: ctx.load_texture(
            "formula",
            ColorImage::from_rgba_unmultiplied(px, &img.rgba),
            TextureOptions::LINEAR,
        ),
        size: vec2(px[0] as f32, px[1] as f32) / em,
        ascent: (height + MARGIN / FONT) * SCALE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typesets_valid_formulas_only() {
        let math = Math {
            ctx: Context::default(),
            cache: Default::default(),
        };
        let x = math.get("x", false).unwrap();
        let frac = math.get(r"\frac{a}{b}", true).unwrap();
        assert!(frac.size.y > x.size.y && x.ascent < x.size.y);
        for bad in [r"\frac{", r"\nope", "}", r"\left("] {
            assert!(math.get(bad, true).is_none(), "{bad}");
        }
        // too long for a texture at full sharpness
        assert!(math.get(&"x+y".repeat(200), false).is_some());
        assert!(Rc::ptr_eq(&x, &math.get("x", false).unwrap())); // cached
    }
}
