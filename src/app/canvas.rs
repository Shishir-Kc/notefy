//! Canvas tab: a `.canvas` file (JSON) of freehand strokes, lines, arrows, boxes, ellipses and
//! text, drawn and moved with the mouse, like Excalidraw without the hand-drawn look.

use super::widgets::icon_button;
use super::*;
use eframe::egui::{
    Color32, FontId, PointerButton, Pos2, Rect, Sense, Shape, StrokeKind, TextEdit, Vec2, pos2,
};
use serde_json::{Value, json};

/// What a drag on the canvas does. All but `Select` draw an item of that kind.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub(crate) enum Tool {
    #[default]
    Select,
    Pen,
    Line,
    Arrow,
    Rect,
    Ellipse,
    Text,
    /// A named area (dashed frame) a note can show: `![[Name.canvas#Space name]]`.
    Space,
    // ready-made shapes, drawn from corner to corner like `Rect` (see `SHAPES`)
    Terminal,
    Diamond,
    Data,
    Document,
    Database,
    Cube,
    Trapezoid,
    Stack,
    Operator,
    // logic gates, inputs on the left (see `gate`)
    Buffer,
    Not,
    And,
    Nand,
    Or,
    Nor,
    Xor,
    Xnor,
}

/// The "Shapes" menu: a heading, then its shapes and their names.
const SHAPES: [(&str, &[(Tool, &str)]); 3] = [
    (
        "Flowchart",
        &[
            (Tool::Terminal, "Start / end"),
            (Tool::Diamond, "Decision"),
            (Tool::Data, "Input / output"),
            (Tool::Document, "Document"),
            (Tool::Database, "Database / dataset"),
        ],
    ),
    (
        "ML / AI",
        &[
            (Tool::Cube, "Tensor / layer"),
            (Tool::Stack, "Feature maps"),
            (Tool::Trapezoid, "Encoder / decoder"),
            (Tool::Operator, "Add / combine (⊕)"),
        ],
    ),
    (
        "Logic gates",
        &[
            (Tool::Buffer, "Buffer"),
            (Tool::Not, "NOT"),
            (Tool::And, "AND"),
            (Tool::Nand, "NAND"),
            (Tool::Or, "OR"),
            (Tool::Nor, "NOR"),
            (Tool::Xor, "XOR"),
            (Tool::Xnor, "XNOR"),
        ],
    ),
];

/// The toolbar: tool, its glyph, tooltip and key.
const TOOLS: [(Tool, &str, &str, Key); 8] = [
    (Tool::Select, "↖", "Select and move (V)", Key::V),
    (Tool::Pen, "\u{ea73}", "Pen (P)", Key::P),
    (Tool::Line, "╱", "Line (L)", Key::L),
    (Tool::Arrow, "→", "Arrow (A)", Key::A),
    (Tool::Rect, "□", "Rectangle (R)", Key::R),
    (Tool::Ellipse, "◯", "Ellipse (O)", Key::O),
    (Tool::Text, "T", "Text (T)", Key::T),
    (
        Tool::Space,
        "⬚",
        "Space (S): a named area a note can show",
        Key::S,
    ),
];

/// Item colors; 0 is the theme's text color.
const COLORS: [Color32; 5] = [
    Color32::PLACEHOLDER,
    Color32::from_rgb(0xe0, 0x6c, 0x75),
    Color32::from_rgb(0x8f, 0xc3, 0x79),
    Color32::from_rgb(0x6c, 0xa8, 0xe0),
    Color32::from_rgb(0xe5, 0xb8, 0x4b),
];

const STROKE: f32 = 2.0;
const TEXT_SIZE: f32 = 20.0;
/// A space's name, above its frame.
const LABEL_SIZE: f32 = 14.0;
/// How near (screen pixels) a click must be to pick an item.
const SLOP: f32 = 6.0;

impl Tool {
    fn name(self) -> &'static str {
        match self {
            Tool::Select => "select",
            Tool::Pen => "pen",
            Tool::Line => "line",
            Tool::Arrow => "arrow",
            Tool::Rect => "rect",
            Tool::Ellipse => "ellipse",
            Tool::Text => "text",
            Tool::Space => "space",
            Tool::Terminal => "terminal",
            Tool::Diamond => "diamond",
            Tool::Data => "data",
            Tool::Document => "document",
            Tool::Database => "database",
            Tool::Cube => "cube",
            Tool::Trapezoid => "trapezoid",
            Tool::Stack => "stack",
            Tool::Operator => "operator",
            Tool::Buffer => "buffer",
            Tool::Not => "not",
            Tool::And => "and",
            Tool::Nand => "nand",
            Tool::Or => "or",
            Tool::Nor => "nor",
            Tool::Xor => "xor",
            Tool::Xnor => "xnor",
        }
    }
}

/// One thing on the canvas, in canvas units.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Item {
    kind: Tool,
    /// Index into `COLORS`.
    color: usize,
    /// Pen: every point. Line, arrow: start, three bend points, end. Rect, ellipse: two
    /// corners. Text: its top left.
    points: Vec<Pos2>,
    text: String,
}

/// The open canvas. Saved to the tab's file after every change.
#[derive(Default)]
pub(crate) struct Board {
    items: Vec<Item>,
    /// Earlier `items`, for Ctrl+Z.
    undo: Vec<Vec<Item>>,
    /// `items` when the current drag or text edit started.
    before: Option<Vec<Item>>,
    tool: Tool,
    color: usize,
    /// Canvas point at the view's top left, and screen pixels per canvas unit.
    pan: Vec2,
    zoom: f32,
    /// Indices into `items`, ascending.
    selected: Vec<usize>,
    /// Item being drawn, not in `items` yet.
    drawing: Option<Item>,
    /// Text item being typed in, and has its box got the keyboard yet?
    typing: Option<(usize, bool)>,
    /// Point of the selected line or arrow being dragged.
    handle: Option<usize>,
    /// The file isn't a canvas we can read: shown empty and never saved over.
    broken: bool,
    /// Name of a space to fit in the view next frame (opened by a link to it).
    pub(crate) focus: Option<String>,
}

/// Canvas files drawn in notes, by path: when last read, and their items.
pub(crate) type Embedded = HashMap<PathBuf, (std::time::SystemTime, Vec<Item>)>;

impl Board {
    pub(crate) fn open(src: &str) -> Self {
        let items = parse(src);
        Board {
            broken: items.is_none(),
            items: items.unwrap_or_default(),
            zoom: 1.0,
            ..Default::default()
        }
    }

    /// Remember `before` for Ctrl+Z if `items` changed since. True = changed.
    fn commit(&mut self) -> bool {
        let Some(before) = self.before.take() else {
            return false;
        };
        if before == self.items {
            return false;
        }
        self.undo.push(before);
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        true
    }
}

/// Items of a canvas file; an empty file is an empty canvas, anything unreadable `None`.
fn parse(src: &str) -> Option<Vec<Item>> {
    if src.trim().is_empty() {
        return Some(vec![]);
    }
    let v: Value = serde_json::from_str(src).ok()?;
    let item = |v: &Value| {
        let shapes = SHAPES.iter().flat_map(|(_, s)| s.iter().map(|s| s.0));
        let kind = TOOLS
            .iter()
            .map(|t| t.0)
            .chain(shapes)
            .find(|t| *t != Tool::Select && Some(t.name()) == v["kind"].as_str())?;
        let flat: Vec<f32> = v["points"]
            .as_array()?
            .iter()
            .map(|n| n.as_f64().map(|n| n as f32))
            .collect::<Option<_>>()?;
        let points: Vec<Pos2> = flat
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[x, y]| pos2(x, y))
            .collect();
        let mut points = points;
        if matches!(kind, Tool::Line | Tool::Arrow) {
            bendable(&mut points);
        }
        (!points.is_empty()).then(|| Item {
            kind,
            color: v["color"].as_u64().unwrap_or(0) as usize % COLORS.len(),
            points,
            text: v["text"].as_str().unwrap_or_default().into(),
        })
    };
    v["items"].as_array()?.iter().map(item).collect()
}

fn to_json(items: &[Item]) -> String {
    let items: Vec<Value> = items
        .iter()
        .map(|i| {
            let points: Vec<f32> = i.points.iter().flat_map(|p| [p.x, p.y]).collect();
            json!({"kind": i.kind.name(), "color": i.color, "points": points, "text": i.text})
        })
        .collect();
    serde_json::to_string_pretty(&json!({"version": 1, "items": items})).unwrap_or_default()
}

/// Bend points for a line or arrow that has only its two ends (drawn, or an older file).
fn bendable(points: &mut Vec<Pos2>) {
    if let [a, z] = points[..] {
        *points = [0.0, 0.25, 0.5, 0.75, 1.0].map(|t| a.lerp(z, t)).to_vec();
    }
}

/// A smooth curve through `pts` (Catmull-Rom), as a polyline.
fn smooth(pts: &[Pos2]) -> Vec<Pos2> {
    const STEPS: usize = 12;
    let mut out = vec![];
    for i in 0..pts.len().saturating_sub(1) {
        let (p0, p1, p2) = (pts[i.saturating_sub(1)], pts[i], pts[i + 1]);
        let p3 = pts[(i + 2).min(pts.len() - 1)];
        for k in 0..STEPS {
            let t = k as f32 / STEPS as f32;
            let (t2, t3) = (t * t, t * t * t);
            let v = (p1.to_vec2() * 2.0
                + (p2 - p0) * t
                + (p0.to_vec2() * 2.0 - p1.to_vec2() * 5.0 + p2.to_vec2() * 4.0 - p3.to_vec2())
                    * t2
                + (p1.to_vec2() * 3.0 - p0.to_vec2() - p2.to_vec2() * 3.0 + p3.to_vec2()) * t3)
                * 0.5;
            out.push(v.to_pos2());
        }
    }
    out.extend(pts.last());
    out
}

/// Points on the ellipse around `c` from angle `a` to `b` (radians; y points down).
fn arc(c: Pos2, r: Vec2, a: f32, b: f32) -> impl Iterator<Item = Pos2> {
    const N: usize = 24;
    (0..=N).map(move |i| {
        let t = a + (b - a) * i as f32 / N as f32;
        c + Vec2::new(t.cos() * r.x, t.sin() * r.y)
    })
}

/// The lines a ready-made shape filling `r` is drawn with (closed ones end where they start).
fn outline(kind: Tool, r: Rect) -> Vec<Vec<Pos2>> {
    use std::f32::consts::{FRAC_PI_2 as QUARTER, PI, TAU};
    let (l, t, rt, b, w, h) = (
        r.left(),
        r.top(),
        r.right(),
        r.bottom(),
        r.width(),
        r.height(),
    );
    let closed = |pts: &[Pos2]| pts.iter().chain(&pts[..1]).copied().collect::<Vec<_>>();
    let rect = |r: Rect| {
        closed(&[
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
        ])
    };
    match kind {
        Tool::Terminal => {
            let rad = (h / 2.0).min(w / 2.0);
            let (cy, v) = (r.center().y, Vec2::splat(rad));
            let right = arc(pos2(rt - rad, cy), v, -QUARTER, QUARTER);
            let left = arc(pos2(l + rad, cy), v, QUARTER, 3.0 * QUARTER);
            vec![closed(&right.chain(left).collect::<Vec<_>>())]
        }
        Tool::Diamond => {
            let c = r.center();
            vec![closed(&[
                pos2(c.x, t),
                pos2(rt, c.y),
                pos2(c.x, b),
                pos2(l, c.y),
            ])]
        }
        Tool::Data => {
            let s = w * 0.2;
            vec![closed(&[
                pos2(l + s, t),
                pos2(rt, t),
                pos2(rt - s, b),
                pos2(l, b),
            ])]
        }
        Tool::Trapezoid => {
            let s = w * 0.2;
            vec![closed(&[
                pos2(l + s, t),
                pos2(rt - s, t),
                pos2(rt, b),
                pos2(l, b),
            ])]
        }
        Tool::Document => {
            // wavy bottom edge, right to left
            let a = h * 0.08;
            let wave = (0..=24).map(|i| {
                let x = rt - w * i as f32 / 24.0;
                pos2(x, b - a + a * (TAU * (x - l) / w).sin())
            });
            let pts: Vec<Pos2> = [pos2(l, t), pos2(rt, t)].into_iter().chain(wave).collect();
            vec![closed(&pts)]
        }
        Tool::Database => {
            let ry = (h * 0.12).min(w / 4.0);
            let rad = Vec2::new(w / 2.0, ry);
            let cx = r.center().x;
            vec![
                arc(pos2(cx, t + ry), rad, 0.0, TAU).collect(),
                arc(pos2(cx, b - ry), rad, 0.0, PI).collect(),
                vec![pos2(l, t + ry), pos2(l, b - ry)],
                vec![pos2(rt, t + ry), pos2(rt, b - ry)],
            ]
        }
        Tool::Cube => {
            let d = w.min(h) * 0.2;
            vec![
                rect(Rect::from_min_max(pos2(l, t + d), pos2(rt - d, b))),
                vec![
                    pos2(l, t + d),
                    pos2(l + d, t),
                    pos2(rt, t),
                    pos2(rt - d, t + d),
                ],
                vec![pos2(rt, t), pos2(rt, b - d), pos2(rt - d, b)],
            ]
        }
        Tool::Stack => {
            let d = w.min(h) * 0.08;
            (0..3)
                .rev()
                .map(|k| {
                    let k = k as f32 * d;
                    let min = pos2(l + k, t + 2.0 * d - k);
                    rect(Rect::from_min_size(min, r.size() - Vec2::splat(2.0 * d)))
                })
                .collect()
        }
        Tool::Operator => {
            let c = r.center();
            vec![
                arc(c, r.size() / 2.0, 0.0, TAU).collect(),
                vec![pos2(l, c.y), pos2(rt, c.y)],
                vec![pos2(c.x, t), pos2(c.x, b)],
            ]
        }
        gate => gates(gate, r),
    }
}

/// Points on the quadratic Bézier curve from `a` to `b` pulled towards `c`.
fn quad(a: Pos2, c: Pos2, b: Pos2) -> impl Iterator<Item = Pos2> {
    (0..=16).map(move |i| {
        let (s, u) = (i as f32 / 16.0, 1.0 - i as f32 / 16.0);
        (a.to_vec2() * u * u + c.to_vec2() * 2.0 * u * s + b.to_vec2() * s * s).to_pos2()
    })
}

/// A logic gate filling `r` (US symbols): input wires on the left, the output on the right.
fn gates(kind: Tool, r: Rect) -> Vec<Vec<Pos2>> {
    use std::f32::consts::{FRAC_PI_2 as QUARTER, TAU};
    use std::iter::once;
    let (l, t, rt, b, cy, h) = (
        r.left(),
        r.top(),
        r.right(),
        r.bottom(),
        r.center().y,
        r.height(),
    );
    let wire = r.width() * 0.15;
    let (bl, br) = (l + wire, rt - wire);
    let bubble = matches!(kind, Tool::Not | Tool::Nand | Tool::Nor | Tool::Xnor);
    let rr = if bubble {
        (r.width().min(h) * 0.07).min(wire)
    } else {
        0.0
    };
    let end = br - 2.0 * rr; // the body's tip, the bubble after it
    let (or, xor) = (
        matches!(kind, Tool::Or | Tool::Nor | Tool::Xor | Tool::Xnor),
        matches!(kind, Tool::Xor | Tool::Xnor),
    );
    let back = if xor { bl + (end - bl) * 0.12 } else { bl };
    let d = (end - back) * 0.2; // how far an OR's back bows in
    let bow = |x: f32, from: f32| arc(pos2(x, cy), Vec2::new(d, h / 2.0), from, -from);
    let mut out = vec![match kind {
        Tool::Buffer | Tool::Not => vec![pos2(bl, t), pos2(end, cy), pos2(bl, b), pos2(bl, t)],
        Tool::And | Tool::Nand => {
            let mx = (bl + end) / 2.0;
            let front = arc(
                pos2(mx, cy),
                Vec2::new(end - mx, h / 2.0),
                -QUARTER,
                QUARTER,
            );
            once(pos2(bl, b))
                .chain(once(pos2(bl, t)))
                .chain(front)
                .chain(once(pos2(bl, b)))
                .collect()
        }
        _ => {
            let c = back + (end - back) * 0.6;
            quad(pos2(back, t), pos2(c, t), pos2(end, cy))
                .chain(quad(pos2(end, cy), pos2(c, b), pos2(back, b)))
                .chain(bow(back, QUARTER))
                .collect()
        }
    }];
    if xor {
        out.push(bow(bl, -QUARTER).collect());
    }
    if bubble {
        out.push(arc(pos2(end + rr, cy), Vec2::splat(rr), 0.0, TAU).collect());
    }
    out.push(vec![pos2(br, cy), pos2(rt, cy)]);
    let ins: &[f32] = if matches!(kind, Tool::Buffer | Tool::Not) {
        &[0.5]
    } else {
        &[0.3, 0.7]
    };
    for f in ins {
        let y = t + h * f;
        // OR wires end on the bowed back
        let x = if or {
            bl + d * (1.0 - ((y - cy) / (h / 2.0)).powi(2)).sqrt()
        } else {
            bl
        };
        out.push(vec![pos2(l, y), pos2(x, y)]);
    }
    out
}

/// Distance from `p` to the segment `a`–`b`.
fn seg_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 {
        ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

/// Is the screen point `p` on an item drawn through `pts` within `bounds`?
fn hits(kind: Tool, pts: &[Pos2], bounds: Rect, p: Pos2) -> bool {
    match kind {
        Tool::Pen | Tool::Line | Tool::Arrow => {
            pts.windows(2).any(|w| seg_dist(p, w[0], w[1]) <= SLOP)
                || pts.first().is_some_and(|a| a.distance(p) <= SLOP)
        }
        // its frame or name, so what is inside stays clickable
        Tool::Space => {
            let c = [
                bounds.left_top(),
                bounds.right_top(),
                bounds.right_bottom(),
                bounds.left_bottom(),
            ];
            let label =
                Rect::from_min_max(bounds.left_top() - Vec2::new(0.0, 24.0), bounds.right_top());
            (0..4).any(|i| seg_dist(p, c[i], c[(i + 1) % 4]) <= SLOP) || label.contains(p)
        }
        _ => bounds.expand(SLOP).contains(p),
    }
}

/// Where a space's name goes, above its frame `r` (screen), at `size` points.
fn label_at(r: Rect, size: f32) -> Pos2 {
    r.left_top() - Vec2::new(0.0, size * 1.4)
}

/// Draw `items`, `screen` turning canvas points into screen ones (`zoom` pixels per unit);
/// gives each item's screen points and bounds, for hit-testing. `typing`: a text not drawn.
fn paint<'a>(
    painter: &egui::Painter,
    items: impl IntoIterator<Item = &'a Item>,
    screen: impl Fn(Pos2) -> Pos2,
    zoom: f32,
    p: &Palette,
    typing: Option<usize>,
) -> Vec<(Vec<Pos2>, Rect)> {
    let color = |i: usize| if i == 0 { p.text } else { COLORS[i] };
    let mut shown = vec![];
    for (i, it) in items.into_iter().enumerate() {
        let mut pts: Vec<Pos2> = it.points.iter().map(|&c| screen(c)).collect();
        if matches!(it.kind, Tool::Line | Tool::Arrow) {
            pts = smooth(&pts); // hit-tested along the curve, too
        }
        let stroke = Stroke::new(STROKE * zoom, color(it.color));
        let mut bounds = Rect::from_points(&pts);
        match it.kind {
            Tool::Pen | Tool::Line => {
                painter.add(Shape::line(pts.clone(), stroke));
            }
            Tool::Arrow => {
                painter.add(Shape::line(pts.clone(), stroke));
                // the head follows the curve's last bit
                let z = pts[pts.len() - 1];
                let tail = pts.iter().rev().find(|q| q.distance(z) > 4.0 * zoom);
                if let Some(&a) = tail {
                    let dir = (z - a).normalized() * 14.0 * zoom;
                    for angle in [0.5, -0.5] {
                        let back = egui::emath::Rot2::from_angle(angle) * dir;
                        painter.line_segment([z, z - back], stroke);
                    }
                }
            }
            Tool::Rect => {
                painter.rect_stroke(bounds, 2.0 * zoom, stroke, StrokeKind::Middle);
            }
            Tool::Ellipse => {
                painter.add(Shape::ellipse_stroke(
                    bounds.center(),
                    bounds.size() / 2.0,
                    stroke,
                ));
            }
            Tool::Text => {
                let font = FontId::proportional(TEXT_SIZE * zoom);
                let galley = painter.layout_no_wrap(it.text.clone(), font, stroke.color);
                bounds = Rect::from_min_size(pts[0], galley.size());
                if typing != Some(i) {
                    painter.galley(pts[0], galley, stroke.color);
                }
            }
            Tool::Space => {
                let c = if it.color == 0 { p.muted } else { stroke.color };
                let r = bounds;
                let frame = [
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                    r.left_top(),
                ];
                painter.extend(Shape::dashed_line(&frame, Stroke::new(1.5, c), 8.0, 5.0));
                if typing != Some(i) {
                    let font = FontId::proportional(LABEL_SIZE * zoom);
                    let galley = painter.layout_no_wrap(it.text.clone(), font, c);
                    painter.galley(label_at(r, LABEL_SIZE * zoom), galley, c);
                }
            }
            Tool::Select => {}
            shape => {
                for line in outline(shape, bounds) {
                    painter.add(Shape::line(line, stroke));
                }
            }
        }
        shown.push((pts, bounds));
    }
    shown
}

impl Notefy {
    /// Draw the canvas spaces of the open note (`![[Name.canvas#Space]]`) in the rows
    /// `live::layout` left for them; gives where each is and its link, for clicks.
    pub(crate) fn draw_embeds(
        &mut self,
        ui: &egui::Ui,
        galley: &egui::Galley,
        pos: Pos2,
        reveal: &Option<std::ops::RangeInclusive<usize>>,
    ) -> Vec<(Rect, String)> {
        let p = self.pal();
        let dir = self.base_dir();
        let embeds: Vec<(usize, usize, String)> = crate::live::canvas_embeds(&self.buffer)
            .into_iter()
            .map(|(l, c, t)| (l, c, t.to_string()))
            .collect();
        let mut out = vec![];
        for (line, ch, target) in embeds {
            if reveal.as_ref().is_some_and(|r| r.contains(&line)) {
                continue; // being edited: shown as text
            }
            let row = galley
                .pos_from_cursor(egui::text::CCursor::new(ch))
                .translate(pos.to_vec2());
            let rect = Rect::from_min_size(
                pos2(pos.x, row.top() + 4.0),
                Vec2::new(galley.job.wrap.max_width, row.height() - 8.0),
            );
            let (file, name) = target.split_once('#').unwrap_or((&target, ""));
            let path = file_among(&self.canvases, &self.vault, &dir, file, is_canvas);
            if let Some(path) = &path {
                self.read_embedded(path);
            }
            let items = path.and_then(|p| self.embedded.get(&p)).map(|e| &e.1);
            let space = items.and_then(|its| {
                its.iter()
                    .find(|i| i.kind == Tool::Space && i.text == name.trim())
            });
            ui.painter()
                .rect_stroke(rect, 6.0, Stroke::new(1.0, p.border), StrokeKind::Inside);
            match (items, space) {
                (Some(its), Some(s)) => {
                    let area = Rect::from_points(&s.points);
                    let inner = rect.shrink(16.0);
                    let zoom = (inner.width() / area.width())
                        .min(inner.height() / area.height())
                        .min(2.0);
                    let origin = inner.center() - area.size() * zoom / 2.0;
                    let screen = |c: Pos2| origin + (c - area.min) * zoom;
                    // only what is inside the space
                    let painter = ui.painter_at(Rect::from_min_size(origin, area.size() * zoom));
                    let inside = its.iter().filter(|i| i.kind != Tool::Space);
                    paint(&painter, inside, screen, zoom, p, None);
                }
                _ => {
                    let why = match items {
                        Some(_) => format!("No space \"{name}\" in {file}"),
                        None => format!("No canvas named \"{file}\""),
                    };
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        why,
                        FontId::proportional(14.0),
                        p.muted,
                    );
                }
            }
            out.push((rect, target));
        }
        out
    }

    /// Spaces for the `[[` popup: typed as `Name.canvas#part`, that canvas's whose name has
    /// `part`; else any whose name, or its canvas's, has `query` (none for an empty one).
    pub(super) fn space_suggestions(&mut self, query: &str) -> Vec<Suggestion> {
        let (file, part) = match query.split_once('#') {
            Some((f, part)) => (Some(f), part),
            None => (None, query),
        };
        let part = part.trim().to_lowercase();
        if file.is_none() && part.is_empty() {
            return vec![];
        }
        let canvases = match file {
            Some(f) => {
                let dir = self.base_dir();
                file_among(&self.canvases, &self.vault, &dir, f, is_canvas)
                    .into_iter()
                    .collect()
            }
            None => self.canvases.clone(),
        };
        let mut out = vec![];
        for c in canvases {
            self.read_embedded(&c);
            let canvas_has = file.is_none()
                && c.file_stem()
                    .is_some_and(|n| n.to_string_lossy().to_lowercase().contains(&part));
            let items = self.embedded.get(&c).map_or(&[][..], |e| &e.1);
            for it in items.iter().filter(|i| i.kind == Tool::Space) {
                if canvas_has || it.text.to_lowercase().contains(&part) {
                    out.push(Suggestion::Space(c.clone(), it.text.clone()));
                }
            }
        }
        out.truncate(30);
        out
    }

    /// Read a canvas drawn in a note into `embedded`, again when the file changed.
    fn read_embedded(&mut self, path: &Path) {
        let Ok(time) = fs::metadata(path).and_then(|m| m.modified()) else {
            return;
        };
        if self.embedded.get(path).is_some_and(|e| e.0 == time) {
            return;
        }
        let items = fs::read_to_string(path).ok().and_then(|s| parse(&s));
        self.embedded
            .insert(path.to_path_buf(), (time, items.unwrap_or_default()));
    }

    pub(crate) fn new_canvas(&mut self) {
        let dir = self.vault.join(CANVAS_DIR);
        let path = (0..)
            .map(|i| match i {
                0 => dir.join("Untitled.canvas"),
                i => dir.join(format!("Untitled {i}.canvas")),
            })
            .find(|p| !p.exists())
            .expect("some name is free");
        if let Err(e) = fs::create_dir_all(&dir).and_then(|_| fs::write(&path, "")) {
            self.flash(format!("Can't create canvas: {e}"));
            return;
        }
        self.refresh();
        self.open(path);
        self.focus_title = true;
    }

    /// Open the canvas a `[[Name.canvas]]` link in the open note means, in a tab of its own.
    pub(crate) fn open_canvas_link(&mut self, target: &str) {
        match find_canvas(&self.vault, &self.base_dir(), target) {
            Some(path) => {
                self.open_new_tab(path);
                if let Some((_, space)) = target.split_once('#') {
                    self.canvas.focus = Some(space.trim().into());
                }
            }
            None => self.flash(format!("No canvas named \"{target}\"")),
        }
    }

    fn save_canvas(&mut self) {
        let Some(path) = self.current.clone() else {
            return;
        };
        if self.canvas.broken {
            return;
        }
        match fs::write(&path, to_json(&self.canvas.items)) {
            Ok(_) => self.cloud_push(&path),
            Err(e) => self.flash(format!("Save failed: {e}")),
        }
    }

    pub(crate) fn canvas_view(&mut self, ui: &mut egui::Ui) {
        let p = self.pal();
        if self.current.is_none() {
            ui.centered_and_justified(|ui| ui.label("This canvas was deleted"));
            return;
        }
        let ctx = ui.ctx().clone();
        let mut changed = false;

        // toolbar: name, tools, colors
        let mut title_resp = None;
        egui::Frame::new()
            .inner_margin(Margin::symmetric(16, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let r = ui.add(
                        TextEdit::singleline(&mut self.title_edit)
                            .font(FontId::proportional(16.0))
                            .desired_width(180.0),
                    );
                    if std::mem::take(&mut self.focus_title) {
                        r.request_focus();
                    }
                    title_resp = Some(r);
                    ui.add_space(12.0);
                    let b = &mut self.canvas;
                    for (tool, glyph, tip, _) in TOOLS {
                        if icon_button(ui, glyph, tip, b.tool == tool).clicked() {
                            b.tool = tool;
                        }
                    }
                    let all = SHAPES.iter().flat_map(|(_, s)| s.iter());
                    let label = match all.clone().find(|s| s.0 == b.tool) {
                        Some((_, name)) => format!("◇ {name} ▾"),
                        None => "◇ Shapes ▾".into(),
                    };
                    ui.menu_button(label, |ui| {
                        for (heading, shapes) in SHAPES {
                            ui.label(egui::RichText::new(heading).size(12.0).color(p.muted));
                            for &(tool, name) in shapes {
                                if ui.selectable_label(b.tool == tool, name).clicked() {
                                    b.tool = tool;
                                    ui.close();
                                }
                            }
                        }
                    });
                    ui.add_space(12.0);
                    for (i, c) in COLORS.iter().enumerate() {
                        let c = if i == 0 { p.text } else { *c };
                        let (r, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                        ui.painter().circle_filled(r.center(), 7.0, c);
                        if b.color == i {
                            ui.painter()
                                .circle_stroke(r.center(), 10.0, Stroke::new(1.5, p.muted));
                        }
                        if resp.clicked() {
                            b.color = i;
                            b.before = Some(b.items.clone());
                            for &s in &b.selected {
                                b.items[s].color = i;
                            }
                            changed |= b.commit();
                        }
                    }
                    if b.broken {
                        ui.add_space(12.0);
                        ui.label(
                            egui::RichText::new("Can't read this file: changes aren't saved")
                                .color(COLORS[1]),
                        );
                    }
                });
            });
        if let Some(r) = title_resp
            && r.lost_focus()
        {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.title_edit = self.current_title();
            } else {
                self.commit_title();
            }
        }

        let b = &mut self.canvas;
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        if let Some(name) = b.focus.take()
            && let Some(s) = b
                .items
                .iter()
                .find(|i| i.kind == Tool::Space && i.text == name)
        {
            let area = Rect::from_points(&s.points).expand(40.0);
            b.zoom = (rect.width() / area.width())
                .min(rect.height() / area.height())
                .clamp(0.1, 8.0);
            b.pan = area.center().to_vec2() - rect.size() / 2.0 / b.zoom;
        }
        let painter = ui.painter_at(rect);
        let (origin, zoom) = (rect.min, b.zoom);
        let pan = b.pan;
        let screen = move |c: Pos2| origin + (c.to_vec2() - pan) * zoom;
        let canvas = move |s: Pos2| ((s - origin) / zoom + pan).to_pos2();
        let color = |i: usize| if i == 0 { p.text } else { COLORS[i] };

        // draw everything, keeping each item's screen points and bounds for hit-testing
        let typing = b.typing.map(|t| t.0);
        let mut shown = paint(
            &painter,
            b.items.iter().chain(&b.drawing),
            screen,
            zoom,
            p,
            typing,
        );
        shown.truncate(b.items.len());
        // one line or arrow alone shows its points, to drag; anything else a box
        let handles: Vec<Pos2> = match b.selected[..] {
            [s] if matches!(b.items[s].kind, Tool::Line | Tool::Arrow) => {
                b.items[s].points.iter().map(|&c| screen(c)).collect()
            }
            _ => vec![],
        };
        for &h in &handles {
            painter.circle(h, 5.0, p.bg, Stroke::new(1.5, p.link));
        }
        if handles.is_empty() {
            for (_, r) in b.selected.iter().filter_map(|&s| shown.get(s)) {
                let r = r.expand(SLOP);
                painter.rect_stroke(r, 2.0, Stroke::new(1.0, p.link), StrokeKind::Outside);
            }
        }
        let kinds: Vec<Tool> = b.items.iter().map(|i| i.kind).collect();
        let hit = |s: Pos2| {
            (0..shown.len())
                .rev()
                .find(|&i| hits(kinds[i], &shown[i].0, shown[i].1, s))
        };

        // pan (scroll, middle or right drag) and zoom (Ctrl+scroll, pinch) around the mouse
        if resp.hovered() {
            let (scroll, z) = ctx.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
            b.pan -= scroll / zoom;
            if z != 1.0
                && let Some(m) = resp.hover_pos()
            {
                let at = canvas(m);
                b.zoom = (b.zoom * z).clamp(0.1, 8.0);
                b.pan = at.to_vec2() - (m - origin) / b.zoom;
            }
        }
        if resp.dragged_by(PointerButton::Middle) || resp.dragged_by(PointerButton::Secondary) {
            b.pan -= resp.drag_delta() / zoom;
        }

        // drawing and moving
        let at = resp.interact_pointer_pos().map(canvas);
        if resp.drag_started_by(PointerButton::Primary)
            && let Some(c) = at
        {
            let start = canvas(ctx.input(|i| i.pointer.press_origin()).unwrap_or(screen(c)));
            let on = hit(screen(start));
            // a selected item moves whatever the tool, with the rest of the selection
            let grab = on.is_some_and(|i| b.selected.contains(&i));
            b.handle = handles
                .iter()
                .position(|h| h.distance(screen(start)) <= SLOP + 3.0);
            match b.tool {
                _ if grab || b.handle.is_some() => b.before = Some(b.items.clone()),
                Tool::Select => {
                    b.selected = on.into_iter().collect();
                    b.before = on.map(|_| b.items.clone());
                }
                Tool::Text => {}
                kind => {
                    b.selected.clear();
                    let (color, points, text) = (b.color, vec![start, c], String::new());
                    b.drawing = Some(Item {
                        kind,
                        color,
                        points,
                        text,
                    });
                }
            }
        }
        if resp.dragged_by(PointerButton::Primary)
            && let Some(c) = at
        {
            let delta = resp.drag_delta() / zoom;
            match &mut b.drawing {
                Some(d) if d.kind == Tool::Pen => {
                    if d.points.last().is_some_and(|l| l.distance(c) * zoom > 2.0) {
                        d.points.push(c);
                    }
                }
                Some(d) => d.points[1] = c,
                None if let (Some(k), [s]) = (b.handle, &b.selected[..]) => {
                    b.items[*s].points[k] = c;
                }
                None if b.before.is_some() => {
                    for &s in &b.selected {
                        b.items[s].points.iter_mut().for_each(|p| *p += delta);
                    }
                }
                None => {}
            }
        }
        if resp.drag_stopped_by(PointerButton::Primary) {
            b.handle = None;
            let mut naming = None;
            if let Some(mut d) = b.drawing.take()
                && d.points.first() != d.points.last()
            {
                if matches!(d.kind, Tool::Line | Tool::Arrow) {
                    bendable(&mut d.points);
                }
                let space = d.kind == Tool::Space;
                if space {
                    let r = Rect::from_points(&d.points);
                    d.points = vec![r.min, r.max]; // its name sits on the top left
                    let n = b.items.iter().filter(|i| i.kind == Tool::Space).count();
                    d.text = format!("Space {}", n + 1);
                }
                b.before = Some(b.items.clone());
                // like Excalidraw: a drawn shape is selected, ready to move (the pen keeps drawing)
                if d.kind != Tool::Pen {
                    b.tool = Tool::Select;
                    b.selected = vec![b.items.len()];
                }
                b.items.push(d);
                if space {
                    naming = Some(b.items.len() - 1);
                }
            }
            changed |= b.commit();
            if let Some(i) = naming {
                // name it right away: a step of its own, saved when the name is done (set
                // after the commit above, which would otherwise take it and leave the name
                // unsaved and out of Ctrl+Z)
                b.before = Some(b.items.clone());
                b.typing = Some((i, false));
                b.selected.clear();
            }
        }
        if resp.clicked()
            && let Some(c) = resp.interact_pointer_pos()
        {
            let on = hit(c);
            let text_on = on.filter(|&i| matches!(b.items[i].kind, Tool::Text | Tool::Space));
            b.selected = on.into_iter().collect();
            // a click while typing only ends the typing
            let write = b.tool == Tool::Text || (resp.double_clicked() && text_on.is_some());
            if b.typing.is_none() && write {
                b.before = Some(b.items.clone());
                let i = text_on.unwrap_or_else(|| {
                    let (color, points) = (b.color, vec![canvas(c)]);
                    let text = String::new();
                    b.items.push(Item {
                        kind: Tool::Text,
                        color,
                        points,
                        text,
                    });
                    b.items.len() - 1
                });
                b.typing = Some((i, false));
                b.selected.clear();
            }
        }

        // the text being typed, in a box over the canvas
        if let Some((i, focused)) = b.typing {
            let it = &mut b.items[i];
            let space = it.kind == Tool::Space;
            let ts = if space { LABEL_SIZE } else { TEXT_SIZE } * zoom;
            let font = FontId::proportional(ts);
            // a text just created this frame isn't in `shown` yet
            let size = shown.get(i).map_or(egui::Vec2::ZERO, |s| s.1.size());
            let area = if space {
                let at = label_at(Rect::from_min_size(screen(it.points[0]), size), ts);
                Rect::from_min_size(at, egui::vec2(size.x.max(160.0), ts * 1.4))
            } else {
                let w = (size.x + 40.0 * zoom).max(120.0);
                let h = size.y.max(ts) + ts;
                Rect::from_min_size(screen(it.points[0]), egui::vec2(w, h))
            };
            // a space's name is one line: Enter ends it
            let edit = if space {
                TextEdit::singleline(&mut it.text)
            } else {
                TextEdit::multiline(&mut it.text)
            };
            let r = ui.put(
                area,
                edit.frame(egui::Frame::NONE)
                    .margin(Margin::ZERO)
                    .font(font)
                    .text_color(color(it.color))
                    .desired_rows(1),
            );
            if !focused {
                r.request_focus();
                b.typing = Some((i, true));
            } else if !r.has_focus() || ctx.input(|i| i.key_pressed(Key::Escape)) {
                let it = &mut b.items[i];
                if it.kind == Tool::Space {
                    it.text = it.text.trim().to_string();
                    if it.text.is_empty() {
                        it.text = "Space".into();
                    }
                } else if it.text.trim().is_empty() {
                    b.items.remove(i);
                }
                b.typing = None;
                b.tool = Tool::Select;
                changed |= b.commit();
            }
        }

        // keys, unless a text box has them
        if b.typing.is_none() && ctx.memory(|m| m.focused().is_none()) {
            let (del, undo, esc, all) = ctx.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::NONE, Key::Delete)
                        || i.consume_key(egui::Modifiers::NONE, Key::Backspace),
                    i.consume_key(egui::Modifiers::COMMAND, Key::Z),
                    i.key_pressed(Key::Escape),
                    // before the tool keys: A alone is the arrow
                    i.consume_key(egui::Modifiers::COMMAND, Key::A),
                )
            });
            if all {
                b.tool = Tool::Select;
                b.selected = (0..b.items.len()).collect();
            }
            for (tool, _, _, key) in TOOLS {
                if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
                    b.tool = tool;
                }
            }
            if esc {
                b.selected.clear();
            }
            if del && !b.selected.is_empty() {
                b.before = Some(b.items.clone());
                for s in std::mem::take(&mut b.selected).into_iter().rev() {
                    b.items.remove(s);
                }
                changed |= b.commit();
            }
            if undo && let Some(prev) = b.undo.pop() {
                b.items = prev;
                b.selected.clear();
                changed = true;
            }
        }
        if changed {
            self.save_canvas();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_file_round_trip() {
        assert_eq!(parse(""), Some(vec![]));
        assert_eq!(parse("not json"), None);
        assert_eq!(parse(r#"{"items":[{"kind":"blob","points":[0,0]}]}"#), None);
        let items = vec![
            Item {
                kind: Tool::Pen,
                color: 2,
                points: vec![pos2(0.0, 0.0), pos2(1.5, 2.0), pos2(3.0, -4.0)],
                text: String::new(),
            },
            Item {
                kind: Tool::Text,
                color: 0,
                points: vec![pos2(10.0, 20.0)],
                text: "héllo\nworld".into(),
            },
        ];
        assert_eq!(parse(&to_json(&items)), Some(items));
    }

    #[test]
    fn select_all_and_drag_moves_everything() {
        use egui::{Event as E, Modifiers, vec2};
        let root = std::env::temp_dir().join(format!("notefy-canvas-ui-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("a.canvas");
        let rect = |x: f32| Item {
            kind: Tool::Rect,
            color: 0,
            points: vec![pos2(x, 100.0), pos2(x + 100.0, 200.0)],
            text: String::new(),
        };
        fs::write(&path, to_json(&[rect(100.0), rect(400.0)])).unwrap();
        let mut app = Notefy::with_vault(root.clone());
        app.open(path.clone());
        assert_eq!(app.view(), Some(View::Canvas));
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let run = |app: &mut Notefy, events: Vec<E>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.canvas_view(ui));
            out.textures_delta.clear();
        };
        let button = |pos, pressed| E::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let ctrl_a = E::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        run(&mut app, vec![]);
        run(&mut app, vec![ctrl_a]);
        assert_eq!(app.canvas.selected, vec![0, 1]);
        // drag the first box: both move, and the file is saved
        let (from, to) = (pos2(150.0, 200.0), pos2(200.0, 230.0));
        run(&mut app, vec![E::PointerMoved(from), button(from, true)]);
        run(&mut app, vec![E::PointerMoved(pos2(170.0, 210.0))]);
        run(&mut app, vec![E::PointerMoved(to)]);
        run(&mut app, vec![button(to, false)]);
        run(&mut app, vec![]);
        let saved = parse(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved[0].points[0], pos2(150.0, 130.0));
        assert_eq!(saved[1].points[0], pos2(450.0, 130.0));
        // and Ctrl+Z puts them back
        let ctrl_z = E::Key {
            key: Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        run(&mut app, vec![ctrl_z]);
        assert_eq!(app.canvas.items[0].points[0], pos2(100.0, 100.0));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn text_tool_types_without_crashing() {
        use egui::{Event as E, Modifiers, vec2};
        let root = std::env::temp_dir().join(format!("notefy-canvas-text-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("a.canvas");
        fs::write(&path, to_json(&[])).unwrap();
        let mut app = Notefy::with_vault(root.clone());
        app.open(path.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let run = |app: &mut Notefy, events: Vec<E>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.canvas_view(ui));
            out.textures_delta.clear();
        };
        let key = |key| E::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let button = |pos, pressed| E::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        run(&mut app, vec![]);
        run(&mut app, vec![key(Key::T)]);
        assert_eq!(app.canvas.tool, Tool::Text);
        let at = pos2(300.0, 300.0);
        run(&mut app, vec![E::PointerMoved(at)]);
        run(&mut app, vec![button(at, true)]);
        run(&mut app, vec![button(at, false)]);
        for _ in 0..3 {
            run(&mut app, vec![]);
        }
        run(&mut app, vec![E::Text("hi".into())]);
        run(&mut app, vec![]);
        assert_eq!(app.canvas.items[0].text, "hi");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn space_name_kept_on_enter() {
        use egui::{Event as E, Modifiers, vec2};
        let root = std::env::temp_dir().join(format!("notefy-canvas-space-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("a.canvas");
        fs::write(&path, to_json(&[])).unwrap();
        let mut app = Notefy::with_vault(root.clone());
        app.open(path.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let run = |app: &mut Notefy, events: Vec<E>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.canvas_view(ui));
            out.textures_delta.clear();
        };
        let key = |key| E::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let button = |pos, pressed| E::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        run(&mut app, vec![]);
        run(&mut app, vec![key(Key::S)]);
        assert_eq!(app.canvas.tool, Tool::Space);
        let (from, to) = (pos2(200.0, 200.0), pos2(400.0, 350.0));
        run(&mut app, vec![E::PointerMoved(from), button(from, true)]);
        run(&mut app, vec![E::PointerMoved(pos2(300.0, 300.0))]);
        run(&mut app, vec![E::PointerMoved(to)]);
        run(&mut app, vec![button(to, false)]);
        for _ in 0..3 {
            run(&mut app, vec![]);
        }
        assert_eq!(app.canvas.typing, Some((0, true)));
        assert_eq!(app.canvas.items[0].text, "Space 1");
        run(&mut app, vec![E::Text(" Logic".into())]);
        run(&mut app, vec![key(Key::Enter)]);
        run(&mut app, vec![]);
        assert_eq!(app.canvas.typing, None);
        // the name is in the file, not only on screen
        let saved = parse(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            (saved[0].kind, saved[0].text.as_str()),
            (Tool::Space, "Space 1 Logic")
        );
        // Ctrl+Z takes back the name, then the space
        let ctrl_z = E::Key {
            key: Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        run(&mut app, vec![ctrl_z.clone()]);
        assert_eq!(app.canvas.items[0].text, "Space 1");
        run(&mut app, vec![ctrl_z]);
        assert!(app.canvas.items.is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn lines_bend_through_their_points() {
        // an older two-point line gets its three bend points
        let src = r#"{"items":[{"kind":"arrow","points":[0,0,100,0]}]}"#;
        let pts = &parse(src).unwrap()[0].points;
        assert_eq!(pts.len(), 5);
        assert_eq!(pts[2], pos2(50.0, 0.0));
        // the curve passes through every point, and only near them
        let bent = [
            pos2(0.0, 0.0),
            pos2(25.0, 30.0),
            pos2(50.0, -20.0),
            pos2(75.0, 10.0),
            pos2(100.0, 0.0),
        ];
        let curve = smooth(&bent);
        for p in bent {
            assert!(curve.iter().any(|c| c.distance(p) < 0.01), "{p:?}");
        }
        let b = Rect::from_points(&curve);
        assert!(hits(Tool::Line, &curve, b, pos2(25.0, 28.0)));
        assert!(!hits(Tool::Line, &curve, b, pos2(25.0, 0.0)));
    }

    #[test]
    fn ready_made_shapes() {
        let r = Rect::from_min_max(pos2(10.0, 20.0), pos2(210.0, 120.0));
        for (_, shapes) in SHAPES {
            for &(kind, name) in shapes {
                // saved and read back
                let item = Item {
                    kind,
                    color: 0,
                    points: vec![r.min, r.max],
                    text: String::new(),
                };
                assert_eq!(
                    parse(&to_json(std::slice::from_ref(&item))),
                    Some(vec![item])
                );
                // drawn inside its box
                let lines = outline(kind, r);
                assert!(!lines.is_empty(), "{name}");
                for p in lines.iter().flatten() {
                    assert!(r.expand(0.01).contains(*p), "{name}: {p:?}");
                }
            }
        }
    }

    #[test]
    fn hit_testing() {
        let line = [pos2(0.0, 0.0), pos2(100.0, 0.0)];
        let b = Rect::from_points(&line);
        assert!(hits(Tool::Line, &line, b, pos2(50.0, 4.0)));
        assert!(!hits(Tool::Line, &line, b, pos2(50.0, 20.0)));
        assert!(!hits(Tool::Line, &line, b, pos2(120.0, 0.0)));
        let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(50.0, 50.0));
        assert!(hits(Tool::Rect, &[r.min, r.max], r, pos2(25.0, 25.0)));
        // a space: its frame and name, not what is inside it
        assert!(hits(Tool::Space, &[r.min, r.max], r, pos2(50.0, 25.0)));
        assert!(hits(Tool::Space, &[r.min, r.max], r, pos2(10.0, -10.0)));
        assert!(!hits(Tool::Space, &[r.min, r.max], r, pos2(25.0, 25.0)));
        let src = r#"{"items":[{"kind":"space","points":[0,0,50,50],"text":"Logic"}]}"#;
        let items = parse(src).unwrap();
        assert_eq!(
            (items[0].kind, items[0].text.as_str()),
            (Tool::Space, "Logic")
        );
    }
}
