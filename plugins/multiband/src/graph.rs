//! The graph: the spectrum before and after, and the gain applied right now at
//! each frequency.

use nih_plug::prelude::*;
use pedal::analyzer::Spectrum;
use pedal::egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Rect, Response, Sense, Stroke, Ui, Vec2};
use pedal::graph::*;
use pedal::theme::*;
use std::f32::consts::PI;
use std::sync::atomic::Ordering;

use crate::{MultibandParams, BANDS, BAND_NAMES};

const RANGE_DB: f32 = 24.0;

#[derive(Default)]
pub struct View {
    columns: Columns,
    pre: Spectrum,
    post: Spectrum,
}

/// The compressor's gain at `freq` for the given gain of each band. The bands
/// are in phase with each other, so their magnitudes simply add up.
pub fn response(freq: f32, sr: f32, crossovers: [f32; 2], gains: [f32; BANDS]) -> f32 {
    let warp = |f: f32| (PI * (f / sr).min(0.499)).tan();
    let [above_low, above_mid] = crossovers.map(|crossover| {
        let x = (warp(freq) / warp(crossover)).powi(4);
        x / (1.0 + x)
    });
    let upper = gains[1] * (1.0 - above_mid) + gains[2] * above_mid;
    gains[0] * (1.0 - above_low) + upper * above_low
}

/// Lets the mouse drag a parameter: `value` turns the movement into a new value.
fn drag(
    ui: &Ui,
    setter: &ParamSetter,
    param: &FloatParam,
    area: Rect,
    cursor: CursorIcon,
    value: impl Fn(Vec2) -> f32,
) -> Response {
    let response = ui.interact(area, ui.id().with(param.name()), Sense::click_and_drag()).on_hover_cursor(cursor);
    if response.drag_started() {
        setter.begin_set_parameter(param);
    }
    if response.dragged() {
        let speed = if ui.input(|i| i.modifiers.shift) { 0.15 } else { 1.0 };
        setter.set_parameter(param, value(response.drag_delta() * speed));
    }
    if response.drag_stopped() {
        setter.end_set_parameter(param);
    }
    if response.double_clicked() {
        setter.begin_set_parameter(param);
        setter.set_parameter(param, param.default_plain_value());
        setter.end_set_parameter(param);
    }
    response
}

pub fn show(ui: &mut Ui, setter: &ParamSetter, p: &MultibandParams, size: Vec2) {
    let (rect, background) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    let map = Mapping { rect, range_db: RANGE_DB };
    let sr = p.display.sample_rate.load(Ordering::Relaxed);
    let View { columns, pre, post } = &mut *p.view.lock().unwrap();
    columns.update(&map, sr);
    draw_background(&painter, &map);

    let dt = ui.input(|i| i.stable_dt).clamp(0.001, 0.1);
    pre.update(&p.display.pre, sr, &columns.freqs, dt);
    post.update(&p.display.post, sr, &columns.freqs, dt);
    draw_spectrum(&painter, &map, &columns.xs, &pre.columns, false);
    draw_spectrum(&painter, &map, &columns.xs, &post.columns, true);

    // What each band does, and the total.
    let crossovers = [p.low_mid.value(), p.mid_high.value()];
    let edges = [F_MIN, crossovers[0], crossovers[1], F_MAX];
    let gains = std::array::from_fn(|b| {
        p.bands[b].gain.value() * util::db_to_gain(-p.display.meters[b].reduction_db.load(Ordering::Relaxed))
    });
    let ys: Vec<f32> =
        columns.freqs.iter().map(|&f| map.y(util::gain_to_db(response(f, sr, crossovers, gains)))).collect();
    let column = |freq: f32| columns.freqs.partition_point(|&f| f < freq).min(ys.len() - 1);
    for b in 0..BANDS {
        let band = column(edges[b])..=column(edges[b + 1]);
        let color = band_color(b);
        let (xs, ys) = (&columns.xs[band.clone()], &ys[band]);
        fill_to_baseline(&painter, xs, ys, map.y(0.0), with_alpha(color, 120), with_alpha(color, 6));
    }
    draw_curve(&painter, &columns.xs, &ys);

    let mut hovered = false;
    for param in [&p.low_mid, &p.mid_high] {
        let x = map.x(param.value());
        let area = Rect::from_x_y_ranges(x - 6.0..=x + 6.0, rect.y_range());
        let response = drag(ui, setter, param, area, CursorIcon::ResizeHorizontal, |d| map.freq(x + d.x));
        let active = response.hovered() || response.dragged();
        hovered |= active;
        let color = if active { TEXT } else { TEXT_DIM };
        painter.vline(x, rect.y_range(), Stroke::new(1.0, color));
        let label = pos2(x + 6.0, rect.bottom() - 22.0);
        painter.text(label, Align2::LEFT_BOTTOM, format_freq(param.value()), FontId::monospace(11.0), color);
    }

    for (b, name) in BAND_NAMES.iter().enumerate() {
        let gain = &p.bands[b].gain;
        let node = pos2(map.x((edges[b] * edges[b + 1]).sqrt()), map.y(util::gain_to_db(gain.value())));
        let area = Rect::from_center_size(node, vec2(22.0, 22.0));
        let response = drag(ui, setter, gain, area, CursorIcon::ResizeVertical, |d| {
            util::db_to_gain(map.db(node.y + d.y))
        });
        let active = response.hovered() || response.dragged();
        hovered |= active;
        painter.circle(node, 6.5, band_color(b), Stroke::new(if active { 2.0 } else { 1.2 }, Color32::WHITE));
        painter.text(node - vec2(0.0, 16.0), Align2::CENTER_CENTER, name, FontId::proportional(11.0), TEXT);
    }

    if let (false, Some(mouse)) = (hovered, background.hover_pos()) {
        draw_readout(&painter, &map, mouse);
    }
    draw_frame(&painter, &map);
}
