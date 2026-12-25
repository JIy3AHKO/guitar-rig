//! The sampler window.

use nih_plug::prelude::*;
use nih_plug_egui::create_egui_editor;
use nih_plug_egui::egui::{
    self, pos2, vec2, Align, Align2, Color32, CursorIcon, FontId, Frame, Layout, Mesh, Rect, RichText, Sense, Stroke, Ui,
};
use pedal::presets::Presets;
use pedal::theme::{self, *};
use pedal::widgets::knob;
use std::sync::Arc;
use std::thread::JoinHandle;

use crate::engine::Region;
use crate::sample::{Sample, COLUMNS, EXTENSIONS};
use crate::{Mode, SamplerParams, Shared};

const MARGIN: f32 = 16.0;
pub const WIDTH: u32 = COLUMNS as u32 + 2 * MARGIN as u32;
pub const HEIGHT: u32 = 390;
const WAVEFORM_HEIGHT: f32 = 200.0;
const KNOB: f32 = 60.0;
const COLOR: Color32 = Color32::from_rgb(236, 128, 160);

struct EditorState {
    params: Arc<SamplerParams>,
    shared: Arc<Shared>,
    /// Asks for a file and loads it. Gives `None` if cancelled.
    loading: Option<JoinHandle<Option<Result<Sample, String>>>>,
    /// What is loading belongs to a preset, which has the other settings too.
    from_preset: bool,
    presets: Presets,
    /// Where the marker being dragged is. The parameter follows with a delay.
    dragged: f32,
}

pub fn create(params: Arc<SamplerParams>, shared: Arc<Shared>) -> Option<Box<dyn Editor>> {
    let presets = Presets::new("pedanT Sampler", &["sample"]);
    let state = EditorState { params: params.clone(), shared, loading: None, from_preset: false, presets, dragged: 0.0 };
    create_egui_editor(params.editor_state.clone(), state, |ctx, _| theme::apply(ctx), draw)
}

fn set<P: Param>(setter: &ParamSetter, param: &P, value: P::Plain) {
    setter.begin_set_parameter(param);
    setter.set_parameter(param, value);
    setter.end_set_parameter(param);
}

fn draw(ctx: &egui::Context, setter: &ParamSetter, st: &mut EditorState) {
    ctx.request_repaint();
    if st.loading.as_ref().is_some_and(JoinHandle::is_finished) {
        match st.loading.take().unwrap().join() {
            Ok(Some(Ok(sample))) if st.from_preset => st.shared.publish(sample),
            Ok(Some(Ok(sample))) => install(setter, st, sample),
            Ok(Some(Err(error))) => {
                if st.from_preset {
                    st.shared.publish(Sample::default());
                }
                *st.shared.error.lock().unwrap() = error;
            }
            Ok(None) => {}
            Err(_) => *st.shared.error.lock().unwrap() = "Can't load this file".to_owned(),
        }
    }

    egui::CentralPanel::default().frame(Frame::new().fill(BG_TOP).inner_margin(MARGIN)).show(ctx, |ui| {
        let sample = st.shared.sample.lock().unwrap().clone();
        header(ui, setter, st, &sample);
        ui.add_space(8.0);
        waveform(ui, setter, st, &sample);
        ui.add_space(10.0);
        controls(ui, setter, &st.params);
    });
}

/// Starts using a sample the user has chosen.
fn install(setter: &ParamSetter, st: &EditorState, sample: Sample) {
    let p = &st.params;
    let note = sample.note.unwrap_or(p.root.default_plain_value() as f32);
    set(setter, &p.root, note.round() as i32);
    set(setter, &p.tune, (note.round() - note) * 100.0);
    set(setter, &p.start, 0.0);
    set(setter, &p.end, 1.0);
    set(setter, &p.loop_start, sample.snap_loop_start(p.loop_start.default_plain_value(), 1.0));
    *p.path.lock().unwrap() = sample.path.clone();
    st.shared.publish(sample);
}

fn choose_file(st: &mut EditorState) {
    let mut dialog = rfd::AsyncFileDialog::new().add_filter("Audio", &EXTENSIONS);
    if let Some(folder) = st.params.path.lock().unwrap().parent() {
        dialog = dialog.set_directory(folder);
    }
    // macOS wants the dialog opened from this thread, but it can be awaited elsewhere.
    let file = dialog.pick_file();
    st.from_preset = false;
    st.loading = Some(std::thread::spawn(|| pollster::block_on(file).map(|file| Sample::load(file.path()))));
}

/// Gets the file that a preset asks for.
fn load_from_preset(st: &mut EditorState, sample: &Sample) {
    let path = st.params.path.lock().unwrap().clone();
    if path.as_os_str().is_empty() {
        st.shared.publish(Sample::default());
    } else if path != sample.path {
        st.from_preset = true;
        st.loading = Some(std::thread::spawn(move || Some(Sample::load(&path))));
    }
}

fn header(ui: &mut Ui, setter: &ParamSetter, st: &mut EditorState, sample: &Sample) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("pedanT Sampler").size(18.0).strong().color(COLOR));
        let menu = ui.add_enabled_ui(st.loading.is_none(), |ui| st.presets.menu(ui, setter, &*st.params));
        if menu.inner {
            load_from_preset(st, sample);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add_enabled(st.loading.is_none(), egui::Button::new("Load sample…")).clicked() {
                choose_file(st);
            }
            let error = st.shared.error.lock().unwrap();
            let text = if !error.is_empty() {
                RichText::new(error.as_str()).color(Color32::from_rgb(240, 110, 90))
            } else if let Some(name) = sample.path.file_name() {
                let seconds = sample.len() as f32 / sample.sr;
                RichText::new(format!("{} · {seconds:.2} s", name.to_string_lossy())).color(TEXT_DIM)
            } else {
                return;
            };
            ui.add(egui::Label::new(text).truncate());
        });
    });
}

fn waveform(ui: &mut Ui, setter: &ParamSetter, st: &mut EditorState, sample: &Sample) {
    let (rect, _) = ui.allocate_exact_size(vec2(COLUMNS as f32, WAVEFORM_HEIGHT), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, BAR_BG);
    if sample.len() == 0 {
        let hint = "Load a WAV, AIFF, FLAC, MP3 or OGG file";
        painter.text(rect.center(), Align2::CENTER_CENTER, hint, FontId::proportional(15.0), TEXT_DIM);
        return;
    }

    let params = st.params.clone();
    let p = &*params;
    let region = Region::new(p, sample);
    let x = |frame: f64| rect.left() + (frame / sample.len() as f64) as f32 * rect.width();
    let looped = p.mode.value() == Mode::Loop;
    if looped {
        // The end fades out while what comes before the loop start fades in.
        let mut shade = Mesh::default();
        let edges = [(region.loop_start - region.fade, 0), (region.loop_start, 10), (region.end - region.fade, 10), (region.end, 0)];
        for (i, (frame, alpha)) in (0..).zip(edges) {
            for y in [rect.top(), rect.bottom()] {
                shade.colored_vertex(pos2(x(frame), y), with_alpha(COLOR, alpha));
            }
            if i > 0 {
                shade.add_triangle(2 * i - 2, 2 * i - 1, 2 * i);
                shade.add_triangle(2 * i - 1, 2 * i, 2 * i + 1);
            }
        }
        painter.add(shade);
    }
    let played = x(region.start)..=x(region.end);
    let scale = rect.height() / 2.0 - 4.0;
    for (column, (low, high)) in sample.overview.iter().enumerate() {
        let x = rect.left() + column as f32 + 0.5;
        let y = |value: f32| rect.center().y - value.clamp(-1.0, 1.0) * scale;
        let color = if played.contains(&x) { COLOR } else { TRACK };
        painter.vline(x, y(*high) - 0.5..=y(*low) + 0.5, Stroke::new(1.0, color));
    }

    // Start and loop start are often in the same place: each has half the height.
    let (top, bottom) = rect.split_top_bottom_at_fraction(0.5);
    let (start, loop_start, end) = (p.start.value(), p.loop_start.value(), p.end.value());
    marker(ui, setter, &p.start, "START", bottom, 0.0..=end, &mut st.dragged);
    let moved_end = marker(ui, setter, &p.end, "END", rect, start..=1.0, &mut st.dragged);
    let moved_loop = if looped {
        marker(ui, setter, &p.loop_start, "LOOP", top, 0.0..=end, &mut st.dragged)
    } else {
        None
    };
    if moved_end.is_some() || moved_loop.is_some() {
        let snapped = sample.snap_loop_start(moved_loop.unwrap_or(loop_start), moved_end.unwrap_or(end));
        set(setter, &p.loop_start, snapped);
    }
}

/// A position that can be dragged. Returns where it ended up after a move.
fn marker(
    ui: &Ui,
    setter: &ParamSetter,
    param: &FloatParam,
    label: &str,
    area: Rect,
    range: std::ops::RangeInclusive<f32>,
    dragged: &mut f32,
) -> Option<f32> {
    let x = area.left() + param.value() * area.width();
    let handle = Rect::from_x_y_ranges(x - 6.0..=x + 6.0, area.y_range());
    let response = ui
        .interact(handle, ui.id().with(label), Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::ResizeHorizontal);

    let mut moved_to = None;
    if response.drag_started() {
        setter.begin_set_parameter(param);
        *dragged = param.value();
    }
    if response.dragged() {
        let speed = if ui.input(|i| i.modifiers.shift) { 0.1 } else { 1.0 };
        let delta = response.drag_delta().x * speed / area.width();
        *dragged = (*dragged + delta).clamp(*range.start(), *range.end());
        setter.set_parameter(param, *dragged);
    }
    if response.drag_stopped() {
        setter.end_set_parameter(param);
        moved_to = Some(*dragged);
    }
    if response.double_clicked() {
        set(setter, param, param.default_plain_value());
        moved_to = Some(param.default_plain_value());
    }

    let color = if response.hovered() || response.dragged() { Color32::WHITE } else { TEXT };
    let painter = ui.painter();
    painter.vline(x, area.y_range(), Stroke::new(1.5, color));
    // Labels stay inside: on the left of the marker in the right half.
    let (align, offset) = if param.value() > 0.5 { (Align2::RIGHT_BOTTOM, -5.0) } else { (Align2::LEFT_BOTTOM, 5.0) };
    let y = if label == "LOOP" { area.top() + 16.0 } else { area.bottom() - 4.0 };
    painter.text(pos2(x + offset, y), align, label, FontId::proportional(10.0), color);
    moved_to
}

fn controls(ui: &mut Ui, setter: &ParamSetter, p: &SamplerParams) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.vertical(|ui| {
            ui.set_width(80.0);
            ui.add_space(8.0);
            for mode in [Mode::OneShot, Mode::Gate, Mode::Loop] {
                let name = Mode::variants()[mode.to_index()];
                if ui.selectable_label(p.mode.value() == mode, name).clicked() {
                    set(setter, &p.mode, mode);
                }
            }
        });
        ui.add_enabled_ui(p.mode.value() == Mode::Loop, |ui| knob(ui, setter, &p.crossfade, KNOB, COLOR));
        knob(ui, setter, &p.root, KNOB, COLOR);
        knob(ui, setter, &p.tune, KNOB, COLOR);
        for param in [&p.attack, &p.decay, &p.sustain, &p.release, &p.gain] {
            knob(ui, setter, param, KNOB, COLOR);
        }
    });
}
