//! The EQ graph: spectrum analyzer, band shading, total curve, band nodes,
//! piano strip and all mouse interaction on them.

use nih_plug::prelude::*;
use nih_plug_egui::egui::{
    self, epaint::PathStroke, pos2, vec2, Align2, Color32, FontId, Key, Pos2, Rect, Sense, Shape, Stroke, Ui,
};

use pedal::graph::*;
use pedal::theme::*;

use super::{band_menu, create_band, remove_band, set_param, EditorState};
use crate::filter::{Cascade, FilterType, Trig};
use crate::params::{AnalyzerMode, MAX_GAIN_DB, MAX_Q, MIN_Q, NUM_BANDS};

const NODE_RADIUS: f32 = 6.5;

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
    if st.columns.update(&map, sr) {
        st.trig = st.columns.freqs.iter().map(|&f| Trig::new(f as f64, sr as f64)).collect();
    }
    let painter = ui.painter_at(plot);
    let gain_scale = params.gain_scale.value();

    draw_background(&painter, &map);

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

    if params.bands.iter().any(|b| b.used.value() && b.enabled.value()) {
        draw_curve(&painter, &st.columns.xs, &to_ys(&total));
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

    // Keyboard: delete removes the selected band, unless a preset's name is being typed.
    if let Some(i) = st.selected.filter(|_| !ui.ctx().wants_keyboard_input()) {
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
            draw_readout(&painter, &map, p);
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

    draw_frame(&painter, &map);
}
