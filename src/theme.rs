//! Look & feel: color palette, egui style, bundled fonts and Nerd Font icons.

use crate::live;
use eframe::{
    egui::{self, Color32, CornerRadius, FontId, Stroke, TextStyle},
    epaint::text::{GlyphBitmap, GlyphRasterizer, RasterizedGlyph},
};

pub(crate) struct Palette {
    pub(crate) bg: Color32,
    pub(crate) panel: Color32,
    pub(crate) surface: Color32,
    pub(crate) text: Color32,
    pub(crate) muted: Color32,
    pub(crate) accent: Color32,
    pub(crate) border: Color32,
    pub(crate) link: Color32,
    /// Tasks that are open, in progress, completed (`Status as usize`).
    pub(crate) task: [Color32; 3],
}

pub(crate) const DARK: Palette = Palette {
    bg: Color32::from_rgb(0x1e, 0x1e, 0x1e),      // editor page
    panel: Color32::from_rgb(0x26, 0x26, 0x26),   // sidebar, tab strip, popups
    surface: Color32::from_rgb(0x36, 0x36, 0x36), // hover / selected rows
    text: Color32::from_rgb(0xf3, 0xef, 0xe6),    // milky white
    muted: Color32::from_rgb(0x9a, 0x96, 0x8e),
    accent: Color32::from_rgb(0xe8, 0xe2, 0xd4),
    border: Color32::from_rgb(0x33, 0x33, 0x33),
    link: Color32::from_rgb(0xd9, 0xc4, 0x9a), // warm latte
    task: [
        Color32::from_rgb(0xe0, 0x6c, 0x75),
        Color32::from_rgb(0xe5, 0xb8, 0x4b),
        Color32::from_rgb(0x8f, 0xc3, 0x79),
    ],
};

pub(crate) fn apply_theme(ctx: &egui::Context) {
    let p = &DARK;
    let mut v = egui::Visuals::dark();
    v.panel_fill = p.bg;
    v.window_fill = p.panel;
    v.extreme_bg_color = p.bg;
    v.faint_bg_color = p.panel;
    v.code_bg_color = p.surface;
    // No override_text_color: it would also repaint links. Text color comes from fg_stroke.
    v.override_text_color = None;
    v.hyperlink_color = p.link;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.selection.bg_fill = p.surface;
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.text_cursor.stroke = Stroke::new(2.0, p.accent);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(4);
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.inactive.bg_fill = p.surface;
    v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.hovered.bg_fill = p.surface;
    v.widgets.hovered.weak_bg_fill = p.surface;
    v.widgets.hovered.bg_stroke = Stroke::NONE;
    v.widgets.active.bg_fill = p.surface;
    v.widgets.active.weak_bg_fill = p.surface;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
    v.widgets.hovered.fg_stroke = Stroke::new(1.5, p.accent);
    v.widgets.active.fg_stroke = Stroke::new(2.0, p.text);
    v.widgets.open.fg_stroke = Stroke::new(1.0, p.text);
    ctx.set_visuals(v);

    ctx.global_style_mut(|s| {
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(15.0));
        s.text_styles
            .insert(TextStyle::Heading, FontId::proportional(30.0));
        s.text_styles
            .insert(TextStyle::Monospace, FontId::monospace(14.5));
        s.text_styles
            .insert(TextStyle::Button, FontId::proportional(14.0));
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(8.0, 4.0);
    });
}

// JetBrainsMono Nerd Font (Omarchy's default), bundled so icons always render.
pub(crate) const NERD_FONT: &[u8] = include_bytes!("../assets/JetBrainsMonoNerdFont-Regular.ttf");
pub(crate) const NERD_FONT_BOLD: &[u8] = include_bytes!("../assets/JetBrainsMonoNerdFont-Bold.ttf");
pub(crate) const NERD_FONT_ITALIC: &[u8] =
    include_bytes!("../assets/JetBrainsMonoNerdFont-Italic.ttf");

/// Codicons (VS Code's line icon set, shipped in the bundled Nerd Font).
pub(crate) mod icon {
    pub const FILES: &str = "\u{eaf0}";
    pub const SEARCH: &str = "\u{ea6d}";
    pub const BOOKMARK: &str = "\u{eaa5}";
    pub const READ: &str = "\u{eaa4}";
    pub const SIDEBAR: &str = "\u{ebf3}";
    pub const NEW_NOTE: &str = "\u{ea7f}";
    pub const NEW_FOLDER: &str = "\u{ea80}";
    pub const SORT: &str = "\u{eb55}";
    pub const COLLAPSE_ALL: &str = "\u{eac5}";
    pub const EXPAND_ALL: &str = "\u{eb95}";
    pub const CHEVRON: &str = "\u{eab6}";
    pub const CHEVRON_DOWN: &str = "\u{eab4}";
    pub const CHEVRON_UP: &str = "\u{eab7}";
    pub const CLOSE: &str = "\u{ea76}";
    pub const ADD: &str = "\u{ea60}";
    pub const REMOVE: &str = "\u{eb3b}";
    pub const BACK: &str = "\u{ea9b}";
    pub const REFRESH: &str = "\u{eb37}";
    pub const FORWARD: &str = "\u{ea9c}";
    pub const MORE: &str = "\u{ea7c}";
    pub const FILE: &str = "\u{ea7b}";
    pub const FOLDER: &str = "\u{ea83}";
    pub const VAULT: &str = "\u{eb46}";
    pub const TRASH: &str = "\u{ea81}";
    pub const CLOCK: &str = "\u{ea82}";
    pub const IMAGE: &str = "\u{eaea}";
    pub const DOWNLOAD: &str = "\u{eac2}";
    pub const PDF: &str = "\u{eaeb}";
    pub const TODO: &str = "\u{eab3}";
    pub const CANVAS: &str = "\u{eb2a}";
    pub const TABLE: &str = "\u{ebb7}";
    pub const SHARE: &str = "\u{eb18}";
    pub const LINK: &str = "\u{eb15}";
    pub const COPY: &str = "\u{ebcc}";
    pub const LOCK: &str = "\u{ea75}";
    pub const KEY: &str = "\u{eb11}";
    pub const GLOBE: &str = "\u{eb01}";
    pub const HELP: &str = "\u{eb32}";
    pub const MATH: &str = "\u{eb64}";
    pub const PLAY: &str = "\u{eb2c}";
    pub const ARROW_UP: &str = "\u{eaa1}";
    pub const STOP: &str = "\u{ead7}";
    pub const OPEN_EXTERNAL: &str = "\u{eb14}";
    pub const TERMINAL: &str = "\u{ea85}";
    pub const CLEAR: &str = "\u{eabf}";
    /// Notefy AI: `assets/ai.png`, drawn by `ai_icon` (no font has this character).
    pub const AI: &str = "\u{10f000}";
    pub const GEAR: &str = "\u{eb51}";
    /// GitHub Octicons "git-branch": the graph view.
    pub const GRAPH: &str = "\u{f418}";
}

pub(crate) fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [
        ("jbm-nerd", NERD_FONT),
        ("jbm-bold", NERD_FONT_BOLD),
        ("jbm-italic", NERD_FONT_ITALIC),
    ] {
        fonts.font_data.insert(
            name.into(),
            std::sync::Arc::new(egui::FontData::from_static(bytes)),
        );
    }
    let fallback = fonts.families[&egui::FontFamily::Proportional].clone();
    for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(fam)
            .or_default()
            .insert(0, "jbm-nerd".into());
    }
    for (fam, font) in [
        (live::bold_family(), "jbm-bold"),
        (live::italic_family(), "jbm-italic"),
    ] {
        let mut list = vec![font.to_string(), "jbm-nerd".to_string()];
        list.extend(fallback.iter().cloned());
        fonts.families.insert(fam, list);
    }
    ctx.set_fonts(fonts);
    ctx.add_glyph_rasterizer(ai_icon());
}

/// Draws `icon::AI` from its picture, in the text's color like any other icon.
fn ai_icon() -> GlyphRasterizer {
    let png = eframe::icon_data::from_png_bytes(include_bytes!("../assets/ai.png"))
        .expect("a bundled picture");
    GlyphRasterizer::new("notefy-ai-icon", move |r| {
        if r.cluster != icon::AI {
            return None;
        }
        // larger than the font's icons: its lines are finer
        let side = (r.font_size_px * 1.4).round().max(1.0);
        let n = side as usize;
        let (w, h) = (png.width as usize, png.height as usize);
        // each pixel is the average of the part of the picture it covers
        let span = |i: usize, len: usize| i * len / n..((i + 1) * len / n).max(i * len / n + 1);
        let pixels = (0..n * n).map(|i| {
            let (xs, ys) = (span(i % n, w), span(i / n, h));
            let count = (xs.len() * ys.len()) as f32;
            let alpha = |y: usize| xs.clone().map(move |x| (x, y));
            let sum: f32 = ys
                .flat_map(alpha)
                .map(|(x, y)| f32::from(png.rgba[(y * w + x) * 4 + 3]))
                .sum();
            // a little stronger, or the thin lines look faint
            let a = (sum / count / 255.0).powf(1.0 / 1.6);
            Color32::from_white_alpha((a * 255.0).round() as u8)
        });
        Some(RasterizedGlyph {
            bitmap: GlyphBitmap {
                image: egui::ColorImage::new([n, n], pixels.collect()),
                // around the middle of the text line, 0.36 em above the baseline
                offset_px: egui::vec2(0.0, (-0.36 * r.font_size_px - side / 2.0).round()),
                is_color: false,
            },
            advance_px: side,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_icon_is_drawn_in_the_middle_of_its_line() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let font = FontId::proportional(16.0);
            let g = ui.fonts_mut(|f| f.layout_no_wrap(icon::AI.into(), font, Color32::WHITE));
            assert!((g.size().x - 22.0).abs() < 1.0, "{:?}", g.size());
            let drawn = g.mesh_bounds;
            assert!((drawn.width() - 22.0).abs() < 1.0, "{drawn:?}");
            assert!(
                (drawn.center().y - g.size().y / 2.0).abs() < 1.5,
                "{drawn:?}"
            );
        });
        out.textures_delta.clear();
    }
}
