//! The floating band editor panel and small parameter widgets.

use nih_plug::prelude::*;
use nih_plug_egui::egui::{
    self, epaint::PathStroke, pos2, vec2, Align, Align2, Color32, FontId, Layout, Pos2, Rect,
    Response, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder,
};
use std::f32::consts::PI;
use std::sync::atomic::Ordering;

use pedal::theme::*;

use super::{remove_band, set_param, EditorState};
use crate::filter::{FilterType, Placement, Slope};

const START: f32 = PI * 0.75;
const SWEEP: f32 = PI * 1.5;

fn polar(c: Pos2, r: f32, a: f32) -> Pos2 {
    pos2(c.x + r * a.cos(), c.y + r * a.sin())
}

fn arc(c: Pos2, r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    let n = ((a1 - a0).abs() * r / 3.0).ceil().max(2.0) as usize;
    (0..=n).map(|i| polar(c, r, a0 + (a1 - a0) * i as f32 / n as f32)).collect()
}

/// Rotary knob bound to a parameter. Bipolar knobs draw their arc from the centre.
pub fn knob<P: Param>(
    ui: &mut Ui,
    setter: &ParamSetter,
    param: &P,
    label: &str,
    color: Color32,
    enabled: bool,
    bipolar: bool,
) -> Response {
    let d = 50.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(74.0, d + 34.0), if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let drag_id = resp.id.with("v");
    if resp.drag_started() {
        setter.begin_set_parameter(param);
        ui.memory_mut(|m| m.data.insert_temp(drag_id, param.unmodulated_normalized_value()));
    }
    if resp.dragged() {
        let speed = if ui.input(|i| i.modifiers.shift) { 0.0008 } else { 0.005 };
        let start: f32 = ui.memory(|m| m.data.get_temp(drag_id)).unwrap_or(param.unmodulated_normalized_value());
        let v = (start - (resp.drag_delta().y - resp.drag_delta().x * 0.5) * speed).clamp(0.0, 1.0);
        ui.memory_mut(|m| m.data.insert_temp(drag_id, v));
        setter.set_parameter_normalized(param, v);
    }
    if resp.drag_stopped() {
        setter.end_set_parameter(param);
    }
    if resp.double_clicked() {
        set_param(setter, param, param.default_plain_value());
    }
    if enabled && resp.hovered() {
        let s = ui.input(|i| i.smooth_scroll_delta.y);
        if s != 0.0 {
            setter.begin_set_parameter(param);
            setter.set_parameter_normalized(param, (param.unmodulated_normalized_value() + s * 0.0012).clamp(0.0, 1.0));
            setter.end_set_parameter(param);
        }
    }

    let painter = ui.painter();
    let c = pos2(rect.center().x, rect.top() + d / 2.0 + 2.0);
    let r = d / 2.0 - 5.0;
    let v = param.unmodulated_normalized_value();
    let color = if enabled { color } else { Color32::from_gray(70) };
    let a = START + SWEEP * v;
    painter.add(Shape::line(arc(c, r + 4.0, START, START + SWEEP), PathStroke::new(3.0, TRACK)));
    let from = if bipolar { START + SWEEP * 0.5 } else { START };
    if (a - from).abs() > 0.01 {
        let (a0, a1) = if a > from { (from, a) } else { (a, from) };
        painter.add(Shape::line(arc(c, r + 4.0, a0, a1), PathStroke::new(3.0, color)));
    }
    painter.circle_filled(c + vec2(0.0, 2.0), r, Color32::from_black_alpha(100));
    painter.circle_filled(c, r, KNOB_BG);
    painter.circle_stroke(c, r, Stroke::new(1.0, Color32::from_rgb(62, 66, 86)));
    painter.line_segment([polar(c, r * 0.3, a), polar(c, r * 0.82, a)], Stroke::new(2.2, if enabled { Color32::WHITE } else { TEXT_FAINT }));

    let hot = resp.hovered() || resp.dragged();
    painter.text(pos2(c.x, rect.bottom() - 22.0), Align2::CENTER_CENTER, label, FontId::proportional(10.5), if enabled { TEXT_DIM } else { TEXT_FAINT });
    let value = if enabled { param.normalized_value_to_string(v, true) } else { "—".to_owned() };
    painter.text(pos2(c.x, rect.bottom() - 8.0), Align2::CENTER_CENTER, value, FontId::monospace(11.0), if hot { TEXT } else { with_alpha(TEXT, 200) });
    resp
}

/// Horizontal "label: value" field changed by dragging, for the bottom bar.
pub fn value_drag(ui: &mut Ui, setter: &ParamSetter, param: &FloatParam, label: &str) -> Response {
    let text = format!("{label}  {}", param.normalized_value_to_string(param.unmodulated_normalized_value(), true));
    let galley = ui.painter().layout_no_wrap(text, FontId::proportional(12.0), TEXT);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + vec2(16.0, 8.0), Sense::click_and_drag());
    if resp.drag_started() {
        setter.begin_set_parameter(param);
    }
    if resp.dragged() {
        let speed = if ui.input(|i| i.modifiers.shift) { 0.0005 } else { 0.003 };
        let v = param.unmodulated_normalized_value() + (resp.drag_delta().x - resp.drag_delta().y) * speed;
        setter.set_parameter_normalized(param, v.clamp(0.0, 1.0));
    }
    if resp.drag_stopped() {
        setter.end_set_parameter(param);
    }
    if resp.double_clicked() {
        set_param(setter, param, param.default_plain_value());
    }
    let bg = if resp.hovered() || resp.dragged() { Color32::from_rgb(40, 43, 58) } else { Color32::from_rgb(27, 29, 40) };
    ui.painter().rect_filled(rect, 5.0, bg);
    ui.painter().galley(rect.min + vec2(8.0, 4.0), galley, TEXT);
    resp.on_hover_text("Drag to change · double-click to reset")
}

/// Toggle button for a boolean parameter.
pub fn param_toggle(ui: &mut Ui, setter: &ParamSetter, param: &BoolParam, label: &str, on_color: Color32) -> Response {
    let on = param.value();
    let text = egui::RichText::new(label).size(12.0).color(if on { Color32::BLACK } else { TEXT });
    let mut b = egui::Button::new(text);
    if on {
        b = b.fill(on_color);
    }
    let resp = ui.add(b);
    if resp.clicked() {
        set_param(setter, param, !on);
    }
    resp
}

/// Dropdown for an enum parameter.
fn enum_combo<T: Enum + PartialEq + Copy + 'static>(
    ui: &mut Ui,
    setter: &ParamSetter,
    id: impl std::hash::Hash,
    param: &EnumParam<T>,
    options: &[T],
    name: fn(T) -> &'static str,
    width: f32,
) {
    let current = param.value();
    egui::ComboBox::from_id_salt(id).width(width).selected_text(name(current)).show_ui(ui, |ui| {
        for &o in options {
            if ui.selectable_label(o == current, name(o)).clicked() {
                set_param(setter, param, o);
            }
        }
    });
}

/// A round power button.
fn power_button(ui: &mut Ui, on: bool, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let p = ui.painter();
    let c = rect.center();
    let col = if on { color } else { TEXT_FAINT };
    p.circle_filled(c, 11.0, if resp.hovered() { Color32::from_rgb(44, 47, 62) } else { Color32::from_rgb(32, 34, 46) });
    p.add(Shape::line(arc(c, 6.0, -PI * 0.5 + 0.7, PI * 1.5 - 0.7), PathStroke::new(1.6, col)));
    p.line_segment([c + vec2(0.0, -8.0), c + vec2(0.0, -2.0)], Stroke::new(1.6, col));
    resp.on_hover_text(if on { "Bypass band" } else { "Enable band" })
}

fn next_used(st: &EditorState, from: usize, forward: bool) -> Option<usize> {
    let n = st.params.bands.len();
    (1..n)
        .map(|k| if forward { (from + k) % n } else { (from + n - k) % n })
        .find(|&i| st.params.bands[i].used.value())
}

/// The editor panel for the selected band, floating at the bottom of the plot.
pub fn show(ui: &mut Ui, setter: &ParamSetter, st: &mut EditorState, plot: Rect) {
    let Some(i) = st.selected else { return };
    let params = st.params.clone();
    let bp = &params.bands[i];
    if !bp.used.value() {
        st.selected = None;
        return;
    }
    let color = band_color(i);
    let ft = bp.filter_type.value();

    let w = 640.0f32.min(plot.width() - 20.0);
    let h = 112.0;
    let rect = Rect::from_min_size(pos2(plot.center().x - w / 2.0, plot.bottom() - h - 12.0), vec2(w, h));

    // Swallow clicks so they don't reach the graph below.
    ui.interact(rect, ui.id().with("panel-bg"), Sense::click_and_drag());

    let p = ui.painter();
    p.rect_filled(rect.translate(vec2(0.0, 6.0)).expand(2.0), 14.0, Color32::from_black_alpha(70));
    p.rect_filled(rect, 12.0, PANEL_BG);
    p.rect_stroke(rect, 12.0, Stroke::new(1.0, with_alpha(color, 110)), StrokeKind::Inside);
    p.line_segment(
        [pos2(rect.left() + 24.0, rect.top() + 0.5), pos2(rect.right() - 24.0, rect.top() + 0.5)],
        Stroke::new(2.0, with_alpha(color, 200)),
    );

    let mut ui = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(14.0, 10.0))).layout(Layout::left_to_right(Align::Center)));
    let ui = &mut ui;

    // Left column: power, band navigation, shape, slope.
    ui.vertical(|ui| {
        ui.set_width(150.0);
        ui.horizontal(|ui| {
            if power_button(ui, bp.enabled.value(), color).clicked() {
                set_param(setter, &bp.enabled, !bp.enabled.value());
            }
            if ui.small_button("◀").clicked() {
                st.selected = next_used(st, i, false).or(Some(i));
            }
            ui.label(egui::RichText::new(format!("Band {}", i + 1)).color(color).strong());
            if ui.small_button("▶").clicked() {
                st.selected = next_used(st, i, true).or(Some(i));
            }
        });
        enum_combo(ui, setter, ("type", i), &bp.filter_type, &FilterType::ALL, FilterType::name, 130.0);
        if ft.has_slope() {
            enum_combo(ui, setter, ("slope", i), &bp.slope, &Slope::ALL, Slope::name, 130.0);
        } else {
            ui.add_space(22.0);
        }
    });

    ui.add_space(8.0);
    knob(ui, setter, &bp.freq, "FREQ", color, true, false);
    knob(ui, setter, &bp.gain, "GAIN", color, ft.has_gain(), true);
    knob(ui, setter, &bp.q, if ft.has_slope() { "RESO" } else { "Q" }, color, ft.has_q(), false);
    ui.add_space(8.0);

    // Right column: placement, solo, delete.
    ui.vertical(|ui| {
        enum_combo(ui, setter, ("place", i), &bp.placement, &Placement::ALL, Placement::name, 100.0);
        ui.horizontal(|ui| {
            let solo = ui
                .add(egui::Button::new(egui::RichText::new("Solo").size(12.0)).selected(st.solo_held))
                .on_hover_text("Hold to listen to just this band's frequency range");
            if solo.is_pointer_button_down_on() {
                st.shared.solo_band.store(i as i32, Ordering::Relaxed);
                st.solo_held = true;
            }
            if ui.button(egui::RichText::new("Delete").size(12.0)).on_hover_text("Remove this band (or double-click its node)").clicked() {
                remove_band(setter, &params, i);
                st.selected = None;
            }
        });
    });
}
