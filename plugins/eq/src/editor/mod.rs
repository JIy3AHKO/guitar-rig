//! The EQ window.

mod graph;
mod panel;

use nih_plug::prelude::*;
use nih_plug_egui::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Layout, Mesh, Pos2, Rect, Shape, Stroke, Ui, UiBuilder,
};
use nih_plug_egui::resizable_window::ResizableWindow;
use nih_plug_egui::{create_egui_editor, egui::Context};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use crate::filter::{FilterType, Placement, Slope, Trig};
use crate::params::{AnalyzerMode, EqParams, DISPLAY_RANGES, MAX_GAIN_DB};
use crate::shared::Shared;
use pedal::analyzer::Spectrum;
use pedal::graph::{Columns, F_MAX, F_MIN};
use pedal::presets::Presets;
use pedal::theme::{self, *};

const HEADER_H: f32 = 44.0;
const FOOTER_H: f32 = 38.0;
const METER_W: f32 = 30.0;
const PIANO_H: f32 = 20.0;

pub struct EditorState {
    params: Arc<EqParams>,
    shared: Arc<Shared>,
    selected: Option<usize>,
    hovered: Option<usize>,
    dragging: Option<usize>,
    menu_pos: Option<Pos2>,
    solo_held: bool,
    columns: Columns,
    trig: Vec<Trig>,
    pre: Spectrum,
    post: Spectrum,
    presets: Presets,
}

pub fn create(params: Arc<EqParams>, shared: Arc<Shared>) -> Option<Box<dyn Editor>> {
    let state = EditorState {
        params: params.clone(),
        shared,
        selected: None,
        hovered: None,
        dragging: None,
        menu_pos: None,
        solo_held: false,
        columns: Columns::default(),
        trig: Vec::new(),
        pre: Spectrum::default(),
        post: Spectrum::default(),
        presets: Presets::new("pedanT EQ", &[]),
    };
    create_egui_editor(params.editor_state.clone(), state, |ctx, _| theme::apply(ctx), draw)
}

pub(crate) fn set_param<P: Param>(setter: &ParamSetter, param: &P, value: P::Plain) {
    setter.begin_set_parameter(param);
    setter.set_parameter(param, value);
    setter.end_set_parameter(param);
}

/// Create a band in the first free slot. Returns its index.
pub(crate) fn create_band(
    setter: &ParamSetter,
    params: &EqParams,
    filter_type: Option<FilterType>,
    freq: f32,
    gain_db: f32,
) -> Option<usize> {
    let i = params.bands.iter().position(|b| !b.used.value())?;
    let bp = &params.bands[i];
    let ft = filter_type.unwrap_or(if freq < 35.0 {
        FilterType::LowCut
    } else if freq > 16_000.0 {
        FilterType::HighCut
    } else {
        FilterType::Bell
    });
    set_param(setter, &bp.filter_type, ft);
    set_param(setter, &bp.freq, freq.clamp(F_MIN, F_MAX));
    set_param(setter, &bp.gain, if ft.has_gain() { gain_db.clamp(-MAX_GAIN_DB, MAX_GAIN_DB) } else { 0.0 });
    set_param(setter, &bp.q, if ft.has_slope() { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 });
    set_param(setter, &bp.slope, Slope::Db24);
    set_param(setter, &bp.placement, Placement::Stereo);
    set_param(setter, &bp.enabled, true);
    set_param(setter, &bp.used, true);
    Some(i)
}

pub(crate) fn remove_band(setter: &ParamSetter, params: &EqParams, i: usize) {
    set_param(setter, &params.bands[i].used, false);
}

/// Right-click menu for a band node.
pub(crate) fn band_menu(ui: &mut Ui, setter: &ParamSetter, st: &mut EditorState, i: usize) {
    let params = st.params.clone();
    let bp = &params.bands[i];
    ui.label(egui::RichText::new(format!("Band {}", i + 1)).color(band_color(i)).strong());
    if ui.button(if bp.enabled.value() { "Bypass" } else { "Enable" }).clicked() {
        set_param(setter, &bp.enabled, !bp.enabled.value());
        ui.close_menu();
    }
    ui.menu_button("Shape", |ui| {
        for t in FilterType::ALL {
            if ui.selectable_label(bp.filter_type.value() == t, t.name()).clicked() {
                set_param(setter, &bp.filter_type, t);
                ui.close_menu();
            }
        }
    });
    if bp.filter_type.value().has_slope() {
        ui.menu_button("Slope", |ui| {
            for s in Slope::ALL {
                if ui.selectable_label(bp.slope.value() == s, s.name()).clicked() {
                    set_param(setter, &bp.slope, s);
                    ui.close_menu();
                }
            }
        });
    }
    ui.menu_button("Stereo placement", |ui| {
        for p in Placement::ALL {
            if ui.selectable_label(bp.placement.value() == p, p.name()).clicked() {
                set_param(setter, &bp.placement, p);
                ui.close_menu();
            }
        }
    });
    ui.separator();
    if ui.button("Delete band").clicked() {
        remove_band(setter, &params, i);
        if st.selected == Some(i) {
            st.selected = None;
        }
        ui.close_menu();
    }
}

fn draw(ctx: &Context, setter: &ParamSetter, st: &mut EditorState) {
    ctx.request_repaint();
    let params = st.params.clone();
    ResizableWindow::new("eq-window")
        .min_size(vec2(780.0, 460.0))
        .show(ctx, &params.editor_state.clone(), |ui| {
            let full = ui.max_rect();
            let header = Rect::from_min_size(full.min, vec2(full.width(), HEADER_H));
            let footer = Rect::from_min_max(pos2(full.left(), full.bottom() - FOOTER_H), full.max);
            let meters = Rect::from_min_max(pos2(full.right() - METER_W, header.bottom()), pos2(full.right(), footer.top()));
            let area = Rect::from_min_max(pos2(full.left(), header.bottom()), pos2(meters.left(), footer.top()));
            let show_piano = params.show_piano.load(Ordering::Relaxed) != 0;
            let (plot, piano) = if show_piano {
                (
                    Rect::from_min_max(area.min, pos2(area.right(), area.bottom() - PIANO_H)),
                    Some(Rect::from_min_max(pos2(area.left(), area.bottom() - PIANO_H), area.max)),
                )
            } else {
                (area, None)
            };

            graph::show(ui, setter, st, plot, piano);
            panel::show(ui, setter, st, plot);
            draw_header(ui, setter, st, header, plot);
            draw_meters(ui, st, meters);
            draw_footer(ui, setter, st, footer);
        });

    // Solo is momentary: release when the mouse button goes up.
    if st.solo_held && !ctx.input(|i| i.pointer.primary_down()) {
        st.shared.solo_band.store(-1, Ordering::Relaxed);
        st.solo_held = false;
    }
}

fn draw_header(ui: &mut Ui, setter: &ParamSetter, st: &mut EditorState, rect: Rect, plot: Rect) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, BAR_BG);
    painter.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, Color32::from_rgb(34, 36, 48)));
    let name = painter.text(pos2(rect.left() + 14.0, rect.center().y), Align2::LEFT_CENTER, "pedanT", FontId::proportional(17.0), TEXT);
    let name = painter.text(pos2(name.right() + 6.0, rect.center().y), Align2::LEFT_CENTER, "EQ", FontId::proportional(17.0), ACCENT);
    let left = rect.shrink2(vec2(0.0, 8.0)).with_min_x(name.right() + 16.0);
    let mut child = ui.new_child(UiBuilder::new().max_rect(left).layout(Layout::left_to_right(Align::Center)));
    st.presets.menu(&mut child, setter, &*st.params);

    let used = st.params.bands.iter().filter(|b| b.used.value()).count();
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        format!("{used} / {} bands", st.params.bands.len()),
        FontId::proportional(12.0),
        TEXT_DIM,
    );

    // Display range selector (top right of the plot).
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(12.0, 8.0))).layout(Layout::right_to_left(Align::Center)));
    let range = st.params.display_range_db();
    egui::ComboBox::from_id_salt("range")
        .width(70.0)
        .selected_text(format!("± {range:.0} dB"))
        .show_ui(&mut child, |ui| {
            for (k, r) in DISPLAY_RANGES.iter().enumerate() {
                if ui.selectable_label(*r == range, format!("± {r:.0} dB")).clicked() {
                    st.params.display_range.store(k as u8, Ordering::Relaxed);
                }
            }
        });
    child.label(egui::RichText::new("Display").color(TEXT_DIM).size(12.0));
    let _ = plot;
}

fn draw_meters(ui: &mut Ui, st: &EditorState, rect: Rect) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, BAR_BG);
    let inner = rect.shrink2(vec2(6.0, 12.0));
    let db_to_frac = |db: f32| ((db + 60.0) / 66.0).clamp(0.0, 1.0);
    let bar_w = (inner.width() - 3.0) / 2.0;
    for (k, peak) in [st.shared.meter_l.get(), st.shared.meter_r.get()].iter().enumerate() {
        let x0 = inner.left() + k as f32 * (bar_w + 3.0);
        let bar = Rect::from_min_size(pos2(x0, inner.top()), vec2(bar_w, inner.height()));
        painter.rect_filled(bar, 2.0, Color32::from_rgb(24, 26, 36));
        let db = util::gain_to_db(peak.max(1e-6));
        let frac = db_to_frac(db);
        if frac > 0.0 {
            // Green → amber → red gradient, clipped to the current level.
            let lvl = Rect::from_min_max(pos2(bar.left(), bar.bottom() - bar.height() * frac), bar.max);
            let mut mesh = Mesh::default();
            let top_col = if db > -0.1 {
                Color32::from_rgb(255, 80, 70)
            } else if db > -12.0 {
                Color32::from_rgb(240, 200, 90)
            } else {
                Color32::from_rgb(120, 220, 140)
            };
            let bot = Color32::from_rgb(60, 160, 110);
            mesh.colored_vertex(lvl.left_top(), top_col);
            mesh.colored_vertex(lvl.right_top(), top_col);
            mesh.colored_vertex(lvl.left_bottom(), bot);
            mesh.colored_vertex(lvl.right_bottom(), bot);
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(1, 3, 2);
            painter.add(Shape::mesh(mesh));
        }
    }
    for db in [0.0, -12.0, -24.0, -48.0] {
        let y = inner.bottom() - inner.height() * db_to_frac(db);
        painter.line_segment([pos2(inner.left() - 3.0, y), pos2(inner.left() - 1.0, y)], Stroke::new(1.0, TEXT_FAINT));
    }
}

fn draw_footer(ui: &mut Ui, setter: &ParamSetter, st: &mut EditorState, rect: Rect) {
    ui.painter().rect_filled(rect, 0.0, BAR_BG);
    ui.painter().line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0, Color32::from_rgb(34, 36, 48)));
    let params = st.params.clone();
    let mut bar = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(12.0, 5.0))).layout(Layout::left_to_right(Align::Center)));

    bar.label(egui::RichText::new("Analyzer").color(TEXT_DIM).size(12.0));
    let mode = params.analyzer_mode();
    egui::ComboBox::from_id_salt("analyzer").width(90.0).selected_text(mode.name()).show_ui(&mut bar, |ui| {
        for m in AnalyzerMode::ALL {
            if ui.selectable_label(m == mode, m.name()).clicked() {
                params.set_analyzer_mode(m);
            }
        }
    });
    let piano_on = params.show_piano.load(Ordering::Relaxed) != 0;
    if bar.selectable_label(piano_on, "🎹 Piano").clicked() {
        params.show_piano.store(u8::from(!piano_on), Ordering::Relaxed);
    }
    bar.add_space(10.0);
    bar.label(egui::RichText::new("Shift: fine · Scroll on band: Q · Double-click band: delete").color(TEXT_FAINT).size(11.0));

    bar.with_layout(Layout::right_to_left(Align::Center), |ui| {
        panel::param_toggle(ui, setter, &params.bypass, "Bypass", Color32::from_rgb(240, 110, 90));
        panel::value_drag(ui, setter, &params.output_gain, "Output");
        panel::value_drag(ui, setter, &params.gain_scale, "Gain scale");
        panel::param_toggle(ui, setter, &params.delta, "Δ Delta", ACCENT)
            .on_hover_text("Listen to only what the EQ changes (output − input)");
    });
}
