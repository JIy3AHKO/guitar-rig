//! Frequency graph: grid, live spectrum and response curve.

use nih_plug_egui::egui::{
    self, epaint::PathStroke, pos2, vec2, Align2, Color32, FontId, Mesh, Pos2, Rect, Shape, Stroke, StrokeKind,
};

use crate::theme::*;

pub const F_MIN: f32 = 10.0;
pub const F_MAX: f32 = 30_000.0;
const ANA_TOP_DB: f32 = 6.0;
const ANA_SPAN_DB: f32 = 102.0;

/// Coordinate mapping for the plot area.
#[derive(Clone, Copy)]
pub struct Mapping {
    pub rect: Rect,
    pub range_db: f32,
}

impl Mapping {
    pub fn x(&self, f: f32) -> f32 {
        self.rect.left() + self.rect.width() * (f / F_MIN).ln() / (F_MAX / F_MIN).ln()
    }
    pub fn freq(&self, x: f32) -> f32 {
        F_MIN * (F_MAX / F_MIN).powf((x - self.rect.left()) / self.rect.width())
    }
    fn scale(&self) -> f32 {
        self.rect.height() * 0.42 / self.range_db
    }
    pub fn y(&self, db: f32) -> f32 {
        self.rect.center().y - db * self.scale()
    }
    pub fn db(&self, y: f32) -> f32 {
        (self.rect.center().y - y) / self.scale()
    }
    fn y_analyzer(&self, db: f32) -> f32 {
        self.rect.top() + self.rect.height() * (ANA_TOP_DB - db) / ANA_SPAN_DB
    }
}

/// The frequencies at which spectra and curves are drawn, 2 px apart.
#[derive(Default)]
pub struct Columns {
    key: (i32, i32, u32),
    pub xs: Vec<f32>,
    pub freqs: Vec<f32>,
}

impl Columns {
    /// Returns true if the plot size or sample rate changed.
    pub fn update(&mut self, map: &Mapping, sr: f32) -> bool {
        let key = (map.rect.left() as i32, map.rect.width() as i32, sr as u32);
        if key == self.key && !self.xs.is_empty() {
            return false;
        }
        self.key = key;
        let step = 2.0;
        let n = (map.rect.width() / step).ceil() as usize + 1;
        self.xs = (0..n).map(|i| (map.rect.left() + i as f32 * step).min(map.rect.right())).collect();
        self.freqs = self.xs.iter().map(|&x| map.freq(x)).collect();
        true
    }
}

pub fn format_freq(v: f32) -> String {
    if v >= 1000.0 {
        format!("{:.2} kHz", v / 1000.0)
    } else {
        format!("{v:.1} Hz")
    }
}

pub fn note_name(freq: f32) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let midi = 69.0 + 12.0 * (freq / 440.0).log2();
    let n = midi.round();
    let cents = ((midi - n) * 100.0).round() as i32;
    let n = n as i32;
    format!("{}{} {:+03}", NAMES[n.rem_euclid(12) as usize], n.div_euclid(12) - 1, cents)
}

pub fn fill_to_baseline(painter: &egui::Painter, xs: &[f32], ys: &[f32], base: f32, edge: Color32, far: Color32) {
    if xs.len() < 2 {
        return;
    }
    let mut mesh = Mesh::default();
    for (&x, &y) in xs.iter().zip(ys.iter()) {
        mesh.colored_vertex(pos2(x, y), edge);
        mesh.colored_vertex(pos2(x, base), far);
    }
    for i in 0..(xs.len() as u32 - 1) {
        let a = i * 2;
        mesh.add_triangle(a, a + 1, a + 2);
        mesh.add_triangle(a + 1, a + 3, a + 2);
    }
    painter.add(Shape::mesh(mesh));
}

fn vertical_gradient(painter: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    painter.add(Shape::mesh(mesh));
}

pub fn draw_background(painter: &egui::Painter, map: &Mapping) {
    let r = map.rect;
    vertical_gradient(painter, r, BG_TOP, BG_BOTTOM);
    let font = FontId::proportional(11.0);
    let mut f = 10.0f32;
    while f <= F_MAX {
        for m in 1..10 {
            let freq = f * m as f32;
            if !(F_MIN..=F_MAX).contains(&freq) {
                continue;
            }
            let x = map.x(freq);
            let major = m == 1;
            painter.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], Stroke::new(1.0, if major { GRID_MAJOR } else { GRID }));
            let label = match freq as u32 {
                20 | 50 | 100 | 200 | 500 => Some(format!("{}", freq as u32)),
                1000 | 2000 | 5000 | 10_000 | 20_000 => Some(format!("{}k", freq as u32 / 1000)),
                _ => None,
            };
            if let Some(l) = label {
                painter.text(pos2(x, r.bottom() - 4.0), Align2::CENTER_BOTTOM, l, font.clone(), TEXT_FAINT);
            }
        }
        f *= 10.0;
    }

    // EQ gain grid (amber labels) — 4 steps each way.
    let step = map.range_db / 4.0;
    for i in -4..=4 {
        let db = i as f32 * step;
        let y = map.y(db);
        let color = if i == 0 { ZERO_LINE } else { GRID };
        painter.line_segment([pos2(r.left(), y), pos2(r.right(), y)], Stroke::new(1.0, color));
        if i != 0 {
            let text = if step < 1.0 { format!("{db:+.1}") } else { format!("{db:+.0}") };
            painter.text(pos2(r.right() - 34.0, y), Align2::RIGHT_CENTER, text, font.clone(), with_alpha(EQ_LABEL, 170));
        }
    }
    // Analyzer scale (grey, right edge).
    let mut db = 0.0;
    while db >= -90.0 {
        let y = map.y_analyzer(db);
        painter.text(pos2(r.right() - 4.0, y), Align2::RIGHT_CENTER, format!("{db:.0}"), FontId::proportional(10.0), TEXT_FAINT);
        db -= 10.0;
    }
}

pub fn draw_spectrum(painter: &egui::Painter, map: &Mapping, xs: &[f32], values: &[f32], filled: bool) {
    if values.len() != xs.len() {
        return;
    }
    let ys: Vec<f32> = values.iter().map(|&db| map.y_analyzer(db).clamp(map.rect.top(), map.rect.bottom())).collect();
    if filled {
        fill_to_baseline(painter, xs, &ys, map.rect.bottom(), Color32::from_white_alpha(34), Color32::from_white_alpha(4));
        let pts: Vec<Pos2> = xs.iter().zip(ys.iter()).map(|(&x, &y)| pos2(x, y)).collect();
        painter.add(Shape::line(pts, PathStroke::new(1.2, Color32::from_white_alpha(110))));
    } else {
        let pts: Vec<Pos2> = xs.iter().zip(ys.iter()).map(|(&x, &y)| pos2(x, y)).collect();
        painter.add(Shape::line(pts, PathStroke::new(1.0, Color32::from_rgba_unmultiplied(120, 150, 210, 70))));
    }
}

/// The response curve, with a soft glow.
pub fn draw_curve(painter: &egui::Painter, xs: &[f32], ys: &[f32]) {
    let pts: Vec<Pos2> = xs.iter().zip(ys).map(|(&x, &y)| pos2(x, y)).collect();
    painter.add(Shape::line(pts.clone(), PathStroke::new(8.0, with_alpha(CURVE, 18))));
    painter.add(Shape::line(pts.clone(), PathStroke::new(4.0, with_alpha(CURVE, 45))));
    painter.add(Shape::line(pts, PathStroke::new(2.0, CURVE)));
}

/// Frequency, note and level under the mouse, in the top left corner.
pub fn draw_readout(painter: &egui::Painter, map: &Mapping, mouse: Pos2) {
    let f = map.freq(mouse.x);
    painter.text(
        map.rect.min + vec2(10.0, 10.0),
        Align2::LEFT_TOP,
        format!("{}   {}   {:+.1} dB", format_freq(f), note_name(f), map.db(mouse.y)),
        FontId::monospace(11.0),
        TEXT_DIM,
    );
}

pub fn draw_frame(painter: &egui::Painter, map: &Mapping) {
    painter.rect_stroke(map.rect, 0.0, Stroke::new(1.0, Color32::from_rgb(34, 36, 48)), StrokeKind::Inside);
}
