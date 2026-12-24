//! The EQ graph: grid, spectrum analyzer, band shading, total curve, band
//! nodes, piano strip and all mouse interaction on them.

use nih_plug::prelude::*;
use nih_plug_egui::egui::{
    self, epaint::PathStroke, pos2, vec2, Align2, Color32, FontId, Key, Mesh, Pos2, Rect, Sense,
    Shape, Stroke, StrokeKind, Ui,
};

use super::theme::*;
use super::{band_menu, create_band, remove_band, set_param, EditorState};
use crate::filter::{Cascade, FilterType, Trig};
use crate::params::{format_freq, AnalyzerMode, MAX_GAIN_DB, MAX_Q, MIN_Q, NUM_BANDS};

pub const F_MIN: f32 = 10.0;
pub const F_MAX: f32 = 30_000.0;
const ANA_TOP_DB: f32 = 6.0;
const ANA_SPAN_DB: f32 = 102.0;
const NODE_RADIUS: f32 = 6.5;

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

/// Per-column frequency data, rebuilt when the plot size or sample rate changes.
#[derive(Default)]
pub struct Columns {
    key: (i32, i32, u32),
    pub xs: Vec<f32>,
    pub freqs: Vec<f32>,
    trig: Vec<Trig>,
}

impl Columns {
    fn update(&mut self, map: &Mapping, sr: f32) {
        let key = (map.rect.left() as i32, map.rect.width() as i32, sr as u32);
        if key == self.key && !self.xs.is_empty() {
            return;
        }
        self.key = key;
        let step = 2.0;
        let n = (map.rect.width() / step).ceil() as usize + 1;
        self.xs = (0..n).map(|i| (map.rect.left() + i as f32 * step).min(map.rect.right())).collect();
        self.freqs = self.xs.iter().map(|&x| map.freq(x)).collect();
        self.trig = self.freqs.iter().map(|&f| Trig::new(f as f64, sr as f64)).collect();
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

fn fill_to_baseline(painter: &egui::Painter, xs: &[f32], ys: &[f32], base: f32, edge: Color32, far: Color32) {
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

fn draw_grid(painter: &egui::Painter, map: &Mapping) {
    let r = map.rect;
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

fn draw_spectrum(painter: &egui::Painter, map: &Mapping, xs: &[f32], values: &[f32], filled: bool) {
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

fn draw_piano(painter: &egui::Painter, map: &Mapping, rect: Rect, st: &EditorState, highlight: Option<f32>) {
    painter.rect_filled(rect, 0.0, Color32::from_rgb(10, 11, 16));
    let hl_midi = highlight.map(|f| (69.0 + 12.0 * (f / 440.0).log2()).round() as i32);
    for midi in 0..=136 {
        let f = 440.0 * 2f32.powf((midi as f32 - 69.0) / 12.0);
        let x0 = map.x(f * 2f32.powf(-1.0 / 24.0)).max(rect.left());
        let x1 = map.x(f * 2f32.powf(1.0 / 24.0)).min(rect.right());
        if x1 <= x0 {
            continue;
        }
        let black = matches!(midi % 12, 1 | 3 | 6 | 8 | 10);
        let key = if black {
            Rect::from_min_max(pos2(x0, rect.top()), pos2(x1, rect.top() + rect.height() * 0.62))
        } else {
            Rect::from_min_max(pos2(x0, rect.top() + 1.0), pos2((x1 - 0.6).max(x0 + 0.4), rect.bottom()))
        };
        let mut color = if black { Color32::from_rgb(22, 23, 30) } else { Color32::from_rgb(150, 154, 168) };
        if hl_midi == Some(midi) {
            color = ACCENT;
        }
        painter.rect_filled(key, 1.0, color);
        if midi % 12 == 0 && x1 - x0 > 9.0 {
            painter.text(
                pos2((x0 + x1) / 2.0, rect.bottom() - 2.0),
                Align2::CENTER_BOTTOM,
                format!("C{}", midi / 12 - 1),
                FontId::proportional(8.5),
                Color32::from_rgb(40, 42, 52),
            );
        }
    }
    // Band markers.
    for (i, bp) in st.params.bands.iter().enumerate() {
        if bp.used.value() {
            let x = map.x(bp.freq.value());
            if x >= rect.left() && x <= rect.right() {
                let c = if bp.enabled.value() { band_color(i) } else { Color32::GRAY };
                painter.circle_filled(pos2(x, rect.top() + 4.0), 3.5, c);
            }
        }
    }
}

fn draw_tooltip(painter: &egui::Painter, bounds: Rect, anchor: Pos2, lines: &[(String, Color32, f32)]) {
    let pad = vec2(10.0, 7.0);
    let galleys: Vec<_> = lines
        .iter()
        .map(|(t, c, size)| painter.layout_no_wrap(t.clone(), FontId::proportional(*size), *c))
        .collect();
    let w = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max) + pad.x * 2.0;
    let h = galleys.iter().map(|g| g.size().y + 1.0).sum::<f32>() + pad.y * 2.0;
    let mut rect = Rect::from_min_size(anchor + vec2(-w / 2.0, 18.0), vec2(w, h));
    if rect.bottom() > bounds.bottom() - 4.0 {
        rect = rect.translate(vec2(0.0, -(h + 36.0)));
    }
    let dx = (bounds.left() + 4.0 - rect.left()).max(0.0) + (bounds.right() - 4.0 - rect.right()).min(0.0);
    let rect = rect.translate(vec2(dx, 0.0));
    painter.rect_filled(rect.translate(vec2(0.0, 3.0)), 7.0, Color32::from_black_alpha(90));
    painter.rect_filled(rect, 7.0, Color32::from_rgba_unmultiplied(236, 238, 244, 242));
    let mut y = rect.top() + pad.y;
    for g in galleys {
        let x = rect.center().x - g.size().x / 2.0;
        let gh = g.size().y;
        painter.galley(pos2(x, y), g, Color32::BLACK);
        y += gh + 1.0;
    }
}

/// Draw the graph and handle its interaction. `plot` is the curve area,
/// `piano` the optional keyboard strip below it.
pub fn show(ui: &mut Ui, setter: &ParamSetter, st: &mut EditorState, plot: Rect, piano: Option<Rect>) {
    let params = st.params.clone();
    let sr = st.shared.sample_rate();
    let map = Mapping { rect: plot, range_db: params.display_range_db() };
    st.columns.update(&map, sr);
    let painter = ui.painter_at(plot);
    let gain_scale = params.gain_scale.value();

    vertical_gradient(&painter, plot, BG_TOP, BG_BOTTOM);
    draw_grid(&painter, &map);

    // ---- Analyzer -------------------------------------------------------
    let mode = params.analyzer_mode();
    if mode != AnalyzerMode::Off {
        let dt = ui.input(|i| i.stable_dt).clamp(0.001, 0.1);
        if mode.shows_pre() {
            st.pre.update(&st.shared.pre, sr, &st.columns.freqs, dt);
            draw_spectrum(&painter, &map, &st.columns.xs, &st.pre.columns, !mode.shows_post());
        }
        if mode.shows_post() {
            st.post.update(&st.shared.post, sr, &st.columns.freqs, dt);
            draw_spectrum(&painter, &map, &st.columns.xs, &st.post.columns, true);
        }
    }

    // ---- Band responses ---------------------------------------------------
    let ncols = st.columns.xs.len();
    let mut total = vec![0.0f32; ncols];
    let mut cascades: Vec<Option<Cascade>> = vec![None; NUM_BANDS];
    let mut band_db: Vec<Vec<f32>> = vec![Vec::new(); NUM_BANDS];
    for (i, bp) in params.bands.iter().enumerate() {
        if !bp.used.value() {
            continue;
        }
        let cascade = bp.design(gain_scale).design(sr as f64);
        let db: Vec<f32> = st
            .columns
            .trig
            .iter()
            .map(|t| (20.0 * cascade.magnitude(t).max(1e-9).log10()) as f32)
            .collect();
        if bp.enabled.value() {
            for (t, d) in total.iter_mut().zip(db.iter()) {
                *t += d;
            }
        }
        cascades[i] = Some(cascade);
        band_db[i] = db;
    }

    let zero_y = map.y(0.0);
    let limit = map.range_db * 1.25;
    let to_ys = |db: &[f32]| -> Vec<f32> { db.iter().map(|&d| map.y(d.clamp(-limit, limit))).collect() };

    // Band shading ("what this band changes"), strongest for the focused band.
    let focus = st.dragging.or(st.hovered).or(st.selected);
    for (i, bp) in params.bands.iter().enumerate() {
        if band_db[i].is_empty() || !bp.enabled.value() {
            continue;
        }
        let ys = to_ys(&band_db[i]);
        let c = band_color(i);
        let focused = focus == Some(i);
        let (edge_a, line_a) = if focused { (120, 255) } else { (55, 150) };
        fill_to_baseline(&painter, &st.columns.xs, &ys, zero_y, with_alpha(c, edge_a), with_alpha(c, 6));
        let pts: Vec<Pos2> = st.columns.xs.iter().zip(ys.iter()).map(|(&x, &y)| pos2(x, y)).collect();
        painter.add(Shape::line(pts, PathStroke::new(if focused { 1.6 } else { 1.0 }, with_alpha(c, line_a))));
    }

    // Total curve with a soft glow.
    if params.bands.iter().any(|b| b.used.value() && b.enabled.value()) {
        let ys = to_ys(&total);
        let pts: Vec<Pos2> = st.columns.xs.iter().zip(ys.iter()).map(|(&x, &y)| pos2(x, y)).collect();
        painter.add(Shape::line(pts.clone(), PathStroke::new(8.0, with_alpha(CURVE, 18))));
        painter.add(Shape::line(pts.clone(), PathStroke::new(4.0, with_alpha(CURVE, 45))));
        painter.add(Shape::line(pts, PathStroke::new(2.0, CURVE)));
    } else {
        painter.line_segment([pos2(plot.left(), zero_y), pos2(plot.right(), zero_y)], Stroke::new(1.5, with_alpha(CURVE, 120)));
    }

    // ---- Interaction ------------------------------------------------------
    let bg = ui.interact(plot, ui.id().with("graph-bg"), Sense::click());
    if bg.double_clicked() {
        if let Some(p) = bg.interact_pointer_pos() {
            st.selected = create_band(setter, &params, None, map.freq(p.x), map.db(p.y) / gain_scale.max(0.05));
        }
    } else if bg.clicked() {
        st.selected = None;
    }
    if bg.secondary_clicked() {
        st.menu_pos = bg.interact_pointer_pos();
    }
    bg.context_menu(|ui| {
        ui.label(egui::RichText::new("Add band").color(TEXT_DIM));
        if let Some(p) = st.menu_pos {
            for t in FilterType::ALL {
                if ui.button(t.name()).clicked() {
                    st.selected = create_band(setter, &params, Some(t), map.freq(p.x), map.db(p.y) / gain_scale.max(0.05));
                    ui.close_menu();
                }
            }
        }
    });

    st.hovered = None;
    let mut tooltip_band: Option<usize> = None;
    let mut removed: Option<usize> = None;
    for (i, bp) in params.bands.iter().enumerate() {
        let Some(cascade) = &cascades[i] else { continue };
        let ft = bp.filter_type.value();
        let freq = bp.freq.value();
        let node_db = if ft.has_gain() {
            bp.gain.value() * gain_scale
        } else if ft.has_slope() {
            (20.0 * cascade.magnitude(&Trig::new(freq as f64, sr as f64)).max(1e-9).log10()) as f32
        } else {
            0.0
        };
        let node = pos2(map.x(freq), map.y(node_db.clamp(-map.range_db * 1.1, map.range_db * 1.1)));
        let resp = ui.interact(Rect::from_center_size(node, vec2(22.0, 22.0)), ui.id().with(("node", i)), Sense::click_and_drag());

        if resp.hovered() {
            st.hovered = Some(i);
        }
        if resp.clicked() {
            st.selected = Some(i);
        }
        if resp.double_clicked() {
            removed = Some(i);
        }
        if resp.drag_started() {
            st.selected = Some(i);
            st.dragging = Some(i);
            setter.begin_set_parameter(&bp.freq);
            if ft.has_gain() {
                setter.begin_set_parameter(&bp.gain);
            } else {
                setter.begin_set_parameter(&bp.q);
            }
        }
        if resp.dragged() {
            let fine = ui.input(|i| i.modifiers.shift);
            let k = if fine { 0.15 } else { 1.0 };
            let d = resp.drag_delta() * k;
            let new_freq = map.freq(map.x(freq) + d.x).clamp(F_MIN, F_MAX);
            setter.set_parameter(&bp.freq, new_freq);
            if ft.has_gain() {
                let new_db = map.db(map.y(bp.gain.value() * gain_scale) + d.y) / gain_scale.max(0.05);
                setter.set_parameter(&bp.gain, new_db.clamp(-MAX_GAIN_DB, MAX_GAIN_DB));
            } else if d.y != 0.0 {
                setter.set_parameter(&bp.q, (bp.q.value() * (-d.y * 0.012).exp()).clamp(MIN_Q, MAX_Q));
            }
        }
        if resp.drag_stopped() {
            st.dragging = None;
            setter.end_set_parameter(&bp.freq);
            setter.end_set_parameter(&bp.gain);
            setter.end_set_parameter(&bp.q);
        }
        if resp.hovered() && ft.has_q() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                set_param(setter, &bp.q, (bp.q.value() * (scroll * 0.004).exp()).clamp(MIN_Q, MAX_Q));
            }
        }
        if resp.hovered() || st.dragging == Some(i) {
            tooltip_band = Some(i);
        }
        resp.context_menu(|ui| band_menu(ui, setter, st, i));

        // Node graphics.
        let c = if bp.enabled.value() { band_color(i) } else { Color32::from_gray(110) };
        let active = st.selected == Some(i) || st.dragging == Some(i);
        if node_db.abs() > 0.05 && ft.has_gain() {
            // Stem from the curve's zero line hints the band's gain.
            painter.line_segment([pos2(node.x, zero_y), node], Stroke::new(1.0, with_alpha(c, 50)));
        }
        if active {
            painter.circle_filled(node, NODE_RADIUS + 7.0, with_alpha(c, 40));
        }
        painter.circle_filled(node + vec2(0.0, 1.5), NODE_RADIUS + 1.0, Color32::from_black_alpha(120));
        painter.circle_filled(node, NODE_RADIUS, if bp.enabled.value() { c } else { BG_TOP });
        painter.circle_stroke(node, NODE_RADIUS, Stroke::new(if active { 2.0 } else { 1.2 }, if active { Color32::WHITE } else { with_alpha(Color32::WHITE, 170) }));
        let place = bp.placement.value().short();
        if !place.is_empty() {
            painter.text(node + vec2(NODE_RADIUS + 3.0, NODE_RADIUS + 1.0), Align2::LEFT_TOP, place, FontId::proportional(10.0), with_alpha(c, 230));
        }
        if resp.hovered() || active {
            painter.text(node + vec2(0.0, -NODE_RADIUS - 9.0), Align2::CENTER_CENTER, format!("{}", i + 1), FontId::proportional(10.0), TEXT);
        }
    }

    if let Some(i) = removed {
        remove_band(setter, &params, i);
        if st.selected == Some(i) {
            st.selected = None;
        }
    }

    // Keyboard: delete removes the selected band.
    if let Some(i) = st.selected {
        if ui.input(|inp| inp.key_pressed(Key::Delete) || inp.key_pressed(Key::Backspace)) {
            remove_band(setter, &params, i);
            st.selected = None;
        }
    }

    // ---- Piano, hints, tooltip ----------------------------------------------
    if let Some(pr) = piano {
        let hl = tooltip_band.map(|i| params.bands[i].freq.value());
        draw_piano(&ui.painter_at(pr), &map, pr, st, hl);
    }

    if !params.bands.iter().any(|b| b.used.value()) {
        painter.text(
            plot.center() + vec2(0.0, -plot.height() * 0.18),
            Align2::CENTER_CENTER,
            "Double-click anywhere to add a band",
            FontId::proportional(15.0),
            TEXT_DIM,
        );
        painter.text(
            plot.center() + vec2(0.0, -plot.height() * 0.18 + 22.0),
            Align2::CENTER_CENTER,
            "Right-click for more shapes",
            FontId::proportional(12.0),
            TEXT_FAINT,
        );
    }

    // Cursor readout when hovering empty space.
    if tooltip_band.is_none() {
        if let Some(p) = bg.hover_pos() {
            let f = map.freq(p.x);
            painter.text(
                pos2(plot.left() + 10.0, plot.top() + 10.0),
                Align2::LEFT_TOP,
                format!("{}   {}   {:+.1} dB", format_freq(f), note_name(f), map.db(p.y)),
                FontId::monospace(11.0),
                TEXT_DIM,
            );
        }
    }

    if let Some(i) = tooltip_band {
        let bp = &params.bands[i];
        let ft = bp.filter_type.value();
        let f = bp.freq.value();
        let mut lines = vec![
            (format!("Band {} · {}", i + 1, ft.name()), Color32::BLACK, 13.0),
            (format!("{}   {}", format_freq(f), note_name(f)), Color32::from_gray(40), 12.0),
        ];
        let mut detail = String::new();
        if ft.has_gain() {
            detail.push_str(&format!("{:+.2} dB", bp.gain.value()));
        }
        if ft.has_q() {
            if !detail.is_empty() {
                detail.push_str("   ");
            }
            detail.push_str(&format!("Q {:.2}", bp.q.value()));
        }
        if ft.has_slope() {
            detail.push_str(&format!("   {}", bp.slope.value().name()));
        }
        lines.push((detail, Color32::from_gray(40), 12.0));
        let anchor = pos2(map.x(f), ui.input(|inp| inp.pointer.hover_pos()).map(|p| p.y).unwrap_or(plot.center().y));
        let top = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, ui.id().with("band-tip")));
        draw_tooltip(&top, plot, anchor, &lines);
    }

    // Frame.
    painter.rect_stroke(plot, 0.0, Stroke::new(1.0, Color32::from_rgb(34, 36, 48)), StrokeKind::Inside);
}
