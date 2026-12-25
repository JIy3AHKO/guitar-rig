//! The synthesizer window. Everything that modulates is a colored chip, which can
//! be dragged onto the knobs.

use nih_plug::prelude::*;
use nih_plug_egui::create_egui_editor;
use nih_plug_egui::egui::{
    self, epaint::PathStroke, pos2, vec2, Align2, Color32, DragAndDrop, FontId, Frame, Id, LayerId, Order, Painter,
    Pos2, Rect, Response, RichText, Sense, Shape, Stroke, Ui, UiBuilder,
};
use pedal::presets::Presets;
use pedal::theme::{self, *};
use pedal::widgets::{edit, paint_arc, paint_knob};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use crate::factory::FACTORY;
use crate::modulation::{division, Source, StepShape};
use crate::params::*;
use crate::voice::warp;
use crate::wavetable::{FRAMES, LEVELS, TABLES};
use crate::Monitor;

pub const WIDTH: u32 = 1160;
pub const HEIGHT: u32 = 708;
const GAP: f32 = 8.0;
const KNOB: egui::Vec2 = vec2(52.0, 72.0);
const COLOR: Color32 = Color32::from_rgb(84, 205, 185);
/// Steps snap to this many levels. Over an octave, that is a semitone each.
const STEP_LEVELS: f32 = 12.0;

struct EditorState {
    params: Arc<SynthParams>,
    monitor: Arc<Monitor>,
    presets: Presets,
    tab: Tab,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Env(usize),
    Lfo(usize),
    Matrix,
}

/// What the widgets need.
struct Cx<'a> {
    setter: &'a ParamSetter<'a>,
    p: &'a SynthParams,
    monitor: &'a Monitor,
    dests: [&'a FloatParam; dest::COUNT],
}

pub fn create(params: Arc<SynthParams>, monitor: Arc<Monitor>) -> Option<Box<dyn Editor>> {
    let presets = Presets::new("pedanT Synth", &[]).with_factory(FACTORY);
    let state = EditorState { params: params.clone(), monitor, presets, tab: Tab::Env(0) };
    create_egui_editor(params.editor_state.clone(), state, |ctx, _| theme::apply(ctx), draw)
}

fn set<P: Param>(setter: &ParamSetter, param: &P, value: P::Plain) {
    setter.begin_set_parameter(param);
    setter.set_parameter(param, value);
    setter.end_set_parameter(param);
}

fn source(first: Source, i: usize) -> Source {
    Source::from_index(first as usize + i)
}

fn source_color(source: Source) -> Color32 {
    match source as usize {
        i if i < Source::Lfo1 as usize => Color32::from_rgb(244, 132, 112),
        i if i < Source::Macro1 as usize => Color32::from_rgb(172, 150, 255),
        i if i < Source::Velocity as usize => Color32::from_rgb(240, 204, 100),
        _ => Color32::from_rgb(140, 196, 240),
    }
}

/// Two letters at the most.
fn short_name(source: Source) -> String {
    let name = Source::variants()[source as usize];
    let digit = name.chars().last().filter(char::is_ascii_digit);
    name.chars().take(1).chain(digit).collect()
}

fn small(size: f32) -> FontId {
    FontId::proportional(size)
}

fn draw(ctx: &egui::Context, setter: &ParamSetter, st: &mut EditorState) {
    // The sound and automation change what is shown.
    ctx.request_repaint();
    let cx = &Cx { setter, p: &st.params, monitor: &st.monitor, dests: st.params.dests() };
    let p = cx.p;
    egui::CentralPanel::default().frame(Frame::new().fill(BG_TOP)).show(ctx, |ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let left = ui.max_rect().left() + 12.0;
        let top = ui.max_rect().top();
        let painter = ui.painter();
        let title = painter.text(pos2(left, top + 21.0), Align2::LEFT_CENTER, "pedanT Synth", small(18.0), COLOR);
        let hint = "Drag a colored tab onto a knob to modulate it, then drag the chip below the knob";
        painter.text(pos2(left + 1136.0, top + 21.0), Align2::RIGHT_CENTER, hint, small(12.0), TEXT_FAINT);
        let beside = Rect::from_min_size(pos2(title.right() + 16.0, top + 8.0), vec2(300.0, 26.0));
        ui.scope_builder(UiBuilder::new().max_rect(beside), |ui| st.presets.menu(ui, setter, p));

        // Every row is a list of widths, which add up to 1136 with the gaps.
        let mut y = top + 40.0;
        let mut row = |height: f32, widths: &[f32]| {
            let mut x = left;
            let rects: Vec<Rect> = widths.iter().map(|width| {
                let rect = Rect::from_min_size(pos2(x, y), vec2(*width, height));
                x += width + GAP;
                rect
            }).collect();
            y += height + GAP;
            rects
        };
        let split = |rect: Rect| {
            let (a, b) = rect.split_top_bottom_at_fraction(0.5);
            (a.with_max_y(a.bottom() - GAP / 2.0), b.with_min_y(b.top() + GAP / 2.0))
        };

        let rects = row(176.0, &[276.0, 276.0, 276.0, 284.0]);
        for (i, rect) in rects[..OSCS].iter().enumerate() {
            panel(ui, *rect, |ui| oscillator(ui, cx, i));
        }
        let (mod_osc, noise) = split(rects[3]);
        panel(ui, mod_osc, |ui| modulation_oscillator(ui, cx));
        panel(ui, noise, |ui| {
            ui.horizontal(|ui| {
                knob(ui, cx, &p.noise_amp, "Noise", None);
                knob(ui, cx, &p.noise_color, "Color", None);
                knob(ui, cx, &p.noise_route, "F1–F2", None);
                knob(ui, cx, &p.feedback_amp, "Feedback", None);
                knob(ui, cx, &p.feedback_route, "F1–F2", None);
            });
        });

        let rects = row(108.0, &[180.0, 180.0, 124.0, 190.0, 190.0, 232.0]);
        for (i, filter) in p.filter.iter().enumerate() {
            panel(ui, rects[i], |ui| {
                header(ui, &format!("FILTER {}", i + 1), |ui| choice(ui, cx, &filter.kind, 96.0));
                knobs(ui, cx, &[(&filter.cutoff, "Cutoff"), (&filter.resonance, "Reso"), (&filter.drive, "Drive")]);
            });
        }
        panel(ui, rects[2], |ui| {
            header(ui, "ROUTING", |_| {});
            knobs(ui, cx, &[(&p.series, "Series"), (&p.filter_mix, "F1–F2")]);
        });
        for (i, insert) in p.insert.iter().enumerate() {
            panel(ui, rects[3 + i], |ui| {
                header(ui, &format!("INSERT {}", i + 1), |ui| choice(ui, cx, &insert.kind, 106.0));
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(174.0 - 2.0 * KNOB.x);
                        ui.add_space(6.0);
                        options(ui, cx, &insert.place);
                    });
                    knob(ui, cx, &insert.amount, insert.kind.value().label(), None);
                    knob(ui, cx, &insert.mix, "Mix", None);
                });
            });
        }
        panel(ui, rects[5], |ui| {
            header(ui, "AMP", |_| {});
            ui.horizontal(|ui| {
                knob(ui, cx, &p.amp_level, "Level", None);
                knob(ui, cx, &p.pan, "Pan", None);
                knob(ui, cx, &p.amp_velocity, "Velocity", None);
                knob(ui, cx, &p.voice.bend, "Bend", None);
            });
        });

        let rects = row(250.0, &[640.0, 240.0, 240.0]);
        panel(ui, rects[0], |ui| modulators(ui, cx, &mut st.tab));
        let (fx1, fx2) = split(rects[1]);
        for ((i, fx), rect) in p.fx.iter().enumerate().zip([fx1, fx2]) {
            panel(ui, rect, |ui| {
                header(ui, &format!("FX {}", i + 1), |ui| choice(ui, cx, &fx.kind, 106.0));
                ui.add_space(8.0);
                let kind = fx.kind.value();
                let [a, b, c] = kind.labels();
                ui.horizontal(|ui| {
                    knob(ui, cx, &fx.a, a, kind.show_a(fx.a.value()));
                    knob(ui, cx, &fx.b, b, None);
                    knob(ui, cx, &fx.c, c, None);
                    knob(ui, cx, &fx.mix, "Mix", None);
                });
            });
        }
        let (voice, eq) = split(rects[2]);
        panel(ui, voice, |ui| {
            let v = &p.voice;
            header(ui, "VOICE", |ui| {
                choice(ui, cx, &v.mode, 66.0);
                ui.add_space(6.0);
                switch(ui, cx, &v.restart, "Restart").on_hover_text("Start the oscillators at the same phase in every note");
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                knob(ui, cx, &v.unison, "Unison", None);
                knob(ui, cx, &v.detune, "Detune", None);
                knob(ui, cx, &v.spread, "Spread", None);
                knob(ui, cx, &v.glide, "Glide", None);
            });
        });
        panel(ui, eq, |ui| {
            header(ui, "EQ", |_| {});
            ui.add_space(8.0);
            knobs(ui, cx, &[(&p.eq_low, "Low"), (&p.eq_freq, "Freq"), (&p.eq_peak, "Peak"), (&p.eq_high, "High")]);
        });

        let rects = row(102.0, &[640.0, 408.0, 72.0]);
        panel(ui, rects[0], |ui| {
            ui.horizontal(|ui| {
                for (i, m) in p.macros.iter().enumerate() {
                    ui.vertical(|ui| {
                        ui.set_width(78.0);
                        chip(ui, source(Source::Macro1, i), false, 70.0);
                        ui.horizontal(|ui| {
                            ui.add_space((70.0 - KNOB.x) / 2.0);
                            knob(ui, cx, &m.value, "", None);
                        });
                    });
                }
            });
        });
        panel(ui, rects[1], |ui| {
            header(ui, "PLAYING", |_| {});
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                for i in Source::Velocity as usize..=Source::Random as usize {
                    chip(ui, Source::from_index(i), false, 72.0);
                    ui.add_space(6.0);
                }
            });
        });
        panel(ui, rects[2], |ui| {
            ui.add_space(12.0);
            knob(ui, cx, &p.volume, "Volume", None);
        });

        if let (Some(source), Some(pos)) = (DragAndDrop::payload::<Source>(ctx), ctx.pointer_latest_pos()) {
            let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("dragged source")));
            paint_chip(&painter, Rect::from_center_size(pos, vec2(24.0, 16.0)), &short_name(*source), *source, true);
        }
    });
}

fn panel(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui)) {
    ui.painter().rect_filled(rect, 6.0, PANEL_BG);
    ui.scope_builder(UiBuilder::new().id_salt(rect.min.x as i32 * 10_000 + rect.min.y as i32).max_rect(rect.shrink2(vec2(8.0, 6.0))), add);
}

fn header<R>(ui: &mut Ui, title: &str, right: impl FnOnce(&mut Ui) -> R) {
    ui.horizontal(|ui| {
        ui.set_height(22.0);
        ui.label(RichText::new(title).size(12.0).strong().color(TEXT_DIM));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
}

fn choice<T: Enum + PartialEq + 'static>(ui: &mut Ui, cx: &Cx, param: &EnumParam<T>, width: f32) -> bool {
    let current = param.value().to_index();
    let mut changed = false;
    egui::ComboBox::from_id_salt(param.name())
        .selected_text(RichText::new(T::variants()[current]).size(12.0))
        .width(width)
        .height(400.0)
        .show_ui(ui, |ui| {
            for (i, name) in T::variants().iter().enumerate() {
                if ui.selectable_label(i == current, *name).clicked() {
                    set(cx.setter, param, T::from_index(i));
                    changed = true;
                }
            }
        });
    changed
}

/// All the choices below each other.
fn options<T: Enum + PartialEq + 'static>(ui: &mut Ui, cx: &Cx, param: &EnumParam<T>) {
    ui.spacing_mut().button_padding = vec2(4.0, 1.0);
    for (i, name) in T::variants().iter().enumerate() {
        if ui.selectable_label(param.value().to_index() == i, RichText::new(*name).size(11.0)).clicked() {
            set(cx.setter, param, T::from_index(i));
        }
    }
}

fn switch(ui: &mut Ui, cx: &Cx, param: &BoolParam, label: &str) -> Response {
    let response = ui.selectable_label(param.value(), RichText::new(label).size(12.0));
    if response.clicked() {
        set(cx.setter, param, !param.value());
    }
    response
}

fn paint_chip(painter: &Painter, rect: Rect, text: &str, source: Source, filled: bool) {
    let color = source_color(source);
    painter.rect_filled(rect, 3.0, if filled { color } else { with_alpha(color, 45) });
    let size = (rect.height() * 0.7).min(12.0);
    painter.text(rect.center(), Align2::CENTER_CENTER, text, small(size), if filled { BG_TOP } else { color });
}

/// A modulation source to drag onto knobs.
fn chip(ui: &mut Ui, source: Source, selected: bool, width: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click_and_drag());
    response.dnd_set_drag_payload(source);
    paint_chip(ui.painter(), rect, Source::variants()[source as usize], source, selected);
    response.on_hover_cursor(egui::CursorIcon::Grab)
}

fn connect(cx: &Cx, source: Source, dest: i32) {
    let slots = &cx.p.slots;
    let connected = slots.iter().any(|s| s.source.value() == source && s.dest.value() == dest);
    if let Some(slot) = slots.iter().find(|s| !s.used()).filter(|_| !connected) {
        set(cx.setter, &slot.source, source);
        set(cx.setter, &slot.via, Source::Off);
        set(cx.setter, &slot.amount, 0.25);
        set(cx.setter, &slot.dest, dest);
    }
}

fn disconnect(cx: &Cx, slot: &SlotParams) {
    set(cx.setter, &slot.source, Source::Off);
    set(cx.setter, &slot.via, Source::Off);
    set(cx.setter, &slot.dest, 0);
}

fn knobs(ui: &mut Ui, cx: &Cx, params: &[(&FloatParam, &str)]) {
    ui.horizontal(|ui| params.iter().for_each(|(param, label)| knob(ui, cx, *param, label, None)));
}

/// A knob with its modulations: a ring for the range and a chip for the amount of
/// each, and a dot where the newest voice is. `text` replaces the parameter's own.
fn knob<P: Param>(ui: &mut Ui, cx: &Cx, param: &P, label: &str, text: Option<String>) {
    let (rect, _) = ui.allocate_exact_size(KNOB, Sense::hover());
    let id = ui.id().with(param.name());
    let response = ui.interact(rect.with_max_y(rect.bottom() - 13.0), id, Sense::click_and_drag());
    edit(ui, cx.setter, param, &response);

    let center = pos2(rect.center().x, rect.top() + 25.0);
    let value = param.unmodulated_normalized_value();
    let painter = ui.painter();
    paint_knob(painter, center, 12.0, value, COLOR);

    let dest = cx.dests.iter().position(|d| std::ptr::addr_eq(*d, param));
    if let Some(dest) = dest {
        if response.dnd_hover_payload::<Source>().is_some() {
            painter.circle_stroke(center, 23.0, Stroke::new(1.5, Color32::WHITE));
        }
        if let Some(source) = response.dnd_release_payload::<Source>() {
            connect(cx, *source, dest as i32 + 1);
        }

        let slots = cx.p.slots.iter().filter(|s| s.used() && s.dest.value() == dest as i32 + 1);
        for (i, slot) in slots.enumerate() {
            let (source, amount) = (slot.source.value(), slot.amount.value());
            let two_sided = matches!(source, Source::Lfo1 | Source::Lfo2 | Source::Lfo3 | Source::Lfo4 | Source::Random)
                && !is_steps(cx.p, source);
            let from = if two_sided { value - amount } else { value };
            let radius = 20.5 + 2.5 * i.min(2) as f32;
            let stroke = PathStroke::new(2.0, source_color(source));
            paint_arc(painter, center, radius, from.clamp(0.0, 1.0), (value + amount).clamp(0.0, 1.0), stroke);
            // More than fit are in the matrix.
            if i < 3 {
                let at = pos2(rect.left() + 2.0 + 16.5 * i as f32, rect.bottom() - 12.0);
                slot_chip(ui, cx, slot, Rect::from_min_size(at, vec2(15.0, 11.0)));
            }
        }
        if cx.p.slots.iter().any(|s| s.used() && s.dest.value() == dest as i32 + 1) {
            let now = cx.dests[dest].preview_normalized(cx.monitor.values[dest].load(Ordering::Relaxed));
            paint_arc(painter, center, 17.0, now - 0.012, now + 0.012, PathStroke::new(5.0, Color32::WHITE));
        }
    }

    let active = response.hovered() || response.dragged();
    let shown = if active || label.is_empty() {
        text.unwrap_or_else(|| param.normalized_value_to_string(value, true))
    } else {
        label.to_owned()
    };
    let at = pos2(center.x, rect.bottom() - 20.0);
    painter.text(at, Align2::CENTER_CENTER, shown, small(11.0), if active { Color32::WHITE } else { TEXT_DIM });
}

fn is_steps(p: &SynthParams, source: Source) -> bool {
    let i = (source as usize).wrapping_sub(Source::Lfo1 as usize);
    p.lfo.get(i).is_some_and(|lfo| lfo.kind.value() == LfoKind::Steps)
}

fn slot_chip(ui: &Ui, cx: &Cx, slot: &SlotParams, rect: Rect) {
    let source = slot.source.value();
    let response = ui.interact(rect, ui.id().with(slot.amount.name()), Sense::click_and_drag());
    edit(ui, cx.setter, &slot.amount, &response);
    let active = response.hovered() || response.dragged();
    paint_chip(ui.painter(), rect, &short_name(source), source, active);
    if active {
        let via = match slot.via.value() {
            Source::Off => String::new(),
            via => format!(" × {}", Source::variants()[via as usize]),
        };
        let text = format!("{}{via}  {}", Source::variants()[source as usize], slot.amount);
        let painter = ui.ctx().layer_painter(LayerId::new(Order::Tooltip, Id::new("amount")));
        let galley = painter.layout_no_wrap(text, small(12.0), TEXT);
        let at = Align2::CENTER_TOP.anchor_size(rect.center_bottom() + vec2(0.0, 6.0), galley.size());
        let at = at.translate(vec2((at.left() - 8.0).min(0.0).abs(), 0.0));
        painter.rect_filled(at.expand(4.0), 4.0, BAR_BG);
        painter.galley(at.min, galley, TEXT);
    }
    response.context_menu(|ui| {
        ui.menu_button("Scale by…", |ui| {
            for (i, name) in Source::variants().iter().enumerate() {
                if ui.selectable_label(slot.via.value() as usize == i, *name).clicked() {
                    set(cx.setter, &slot.via, Source::from_index(i));
                    ui.close_menu();
                }
            }
        });
        if ui.button("Remove").clicked() {
            disconnect(cx, slot);
            ui.close_menu();
        }
    });
}

/// A dark area with a curve in it. `curve` gives a level (-1 to 1) for 0 to 1.
fn plot(ui: &mut Ui, size: egui::Vec2, color: Color32, curve: impl Fn(f32) -> f32) -> Rect {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, BAR_BG);
    painter.hline(rect.x_range(), rect.center().y, Stroke::new(1.0, GRID_MAJOR));
    let points: Vec<Pos2> = (0..=rect.width() as usize)
        .map(|x| {
            let level = curve(x as f32 / rect.width()).clamp(-1.0, 1.0);
            pos2(rect.left() + x as f32, rect.center().y - level * (rect.height() / 2.0 - 4.0))
        })
        .collect();
    painter.add(Shape::line(points, PathStroke::new(1.5, color)));
    rect
}

fn oscillator(ui: &mut Ui, cx: &Cx, i: usize) {
    let osc = &cx.p.osc[i];
    header(ui, &format!("OSC {}", i + 1), |ui| {
        if choice(ui, cx, &osc.mode, 80.0) {
            // Start with what leaves the wave as it is.
            let neutral = match osc.mode.value() {
                OscMode::Spectrum => 1.0,
                OscMode::Formant => 0.0,
                OscMode::Bend => 0.5,
            };
            set(cx.setter, &osc.intensity, neutral);
        }
        ui.add_space(6.0);
        choice(ui, cx, &osc.table, 70.0);
    });
    ui.add_space(4.0);

    // As the newest voice has it.
    let live: [f32; dest::COUNT] = std::array::from_fn(|i| cx.monitor.values[i].load(Ordering::Relaxed));
    let [_, position, intensity, amp, _] = dest::group(&live, dest::OSC + 5 * i);
    let mode = osc.mode.value();
    let last = (LEVELS - 1) as f32;
    let level = if mode == OscMode::Spectrum { last * (1.0 - intensity) } else { 0.0 };
    let color = if amp > 0.0 { COLOR } else { TEXT_FAINT };
    let table = &TABLES[osc.table.value() as usize];
    plot(ui, vec2(260.0, 58.0), color, |t| {
        table.read(level, position * (FRAMES - 1) as f32, warp(mode, intensity, t))
    });
    ui.add_space(2.0);
    knobs(ui, cx, &[
        (&osc.pitch, "Pitch"),
        (&osc.position, "Position"),
        (&osc.intensity, "Intensity"),
        (&osc.amp, "Amp"),
        (&osc.route, "F1–F2"),
    ]);
}

fn modulation_oscillator(ui: &mut Ui, cx: &Cx) {
    let p = &cx.p.mod_osc;
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(268.0 - 2.0 * KNOB.x);
            header(ui, "MOD OSC", |_| {});
            choice(ui, cx, &p.mode, 100.0);
            ui.add_space(3.0);
            ui.add_enabled_ui(p.mode.value() != ModOscMode::Filter, |ui| choice(ui, cx, &p.target, 100.0));
        });
        knobs(ui, cx, &[(&p.pitch, "Pitch"), (&p.amount, "Amount")]);
    });
}

fn modulators(ui: &mut Ui, cx: &Cx, tab: &mut Tab) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let envs = (0..ENVS).map(|i| (Tab::Env(i), source(Source::Env1, i)));
        let lfos = (0..LFOS).map(|i| (Tab::Lfo(i), source(Source::Lfo1, i)));
        for (this, source) in envs.chain(lfos) {
            if chip(ui, source, *tab == this, 64.0).clicked() {
                *tab = this;
            }
        }
        if ui.selectable_label(*tab == Tab::Matrix, "Matrix").clicked() {
            *tab = Tab::Matrix;
        }
    });
    ui.add_space(8.0);
    match *tab {
        Tab::Env(i) => envelope(ui, cx, i),
        Tab::Lfo(i) => lfo(ui, cx, i),
        Tab::Matrix => matrix(ui, cx),
    }
}

fn envelope(ui: &mut Ui, cx: &Cx, i: usize) {
    let env = &cx.p.env[i];
    // Every time has a fifth of the width at the most, and so has the sustain.
    let width = |param: &FloatParam| param.modulated_normalized_value() / 5.0;
    let (delay, attack, decay, release) = (width(&env.delay), width(&env.attack), width(&env.decay), width(&env.release));
    let sustain = env.sustain.value();
    let hold = if env.mode.value() == EnvMode::Gate { 0.2 } else { 0.0 };
    let fall = |t: f32, width: f32| if width > 0.0 { 0.001f32.powf(t / width) } else { 0.0 };
    let color = source_color(source(Source::Env1, i));
    let rect = plot(ui, vec2(624.0, 126.0), color, |x| {
        let level = |x: f32| match x - delay {
            t if t < 0.0 => 0.0,
            t if t < attack => t / attack,
            t => sustain + (1.0 - sustain) * fall(t - attack, decay),
        };
        let end = delay + attack + decay + hold;
        let y = if x < end { level(x) } else { level(end) * fall(x - end, release) };
        y * 2.0 - 1.0
    });
    if i == ENVS - 1 {
        let at = rect.right_top() + vec2(-8.0, 6.0);
        ui.painter().text(at, Align2::RIGHT_TOP, "also the level of the voice", small(11.0), TEXT_FAINT);
    }
    ui.add_space(6.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(90.0);
            ui.add_space(6.0);
            options(ui, cx, &env.mode);
        });
        knobs(ui, cx, &[
            (&env.delay, "Delay"),
            (&env.attack, "Attack"),
            (&env.decay, "Decay"),
            (&env.sustain, "Sustain"),
            (&env.release, "Release"),
        ]);
    });
}

fn lfo(ui: &mut Ui, cx: &Cx, i: usize) {
    let lfo = &cx.p.lfo[i];
    let color = source_color(source(Source::Lfo1, i));
    let pos = cx.monitor.lfo_pos[i].load(Ordering::Relaxed);
    let steps = lfo.kind.value() == LfoKind::Steps;
    if steps {
        step_editor(ui, cx, lfo, color, pos);
    } else {
        // Two cycles.
        let rect = plot(ui, vec2(624.0, 126.0), color, |x| lfo.at(x as f64 * 2.0, lfo.morph.value()));
        let x = rect.left() + pos.rem_euclid(2.0) / 2.0 * rect.width();
        ui.painter().vline(x, rect.y_range(), Stroke::new(1.0, TEXT_DIM));
    }
    ui.add_space(6.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(56.0);
            ui.add_space(6.0);
            options(ui, cx, &lfo.kind);
        });
        ui.vertical(|ui| {
            ui.set_width(66.0);
            ui.add_space(6.0);
            ui.spacing_mut().button_padding = vec2(4.0, 1.0);
            switch(ui, cx, &lfo.sync, "Sync").on_hover_text("The rate is a note length, in time with the song");
            switch(ui, cx, &lfo.restart, "Restart").on_hover_text("Every note starts its own");
        });
        let rate = lfo.sync.value().then(|| division(lfo.rate.value()).0.to_owned());
        knob(ui, cx, &lfo.rate, "Rate", rate);
        knob(ui, cx, &lfo.fade, "Fade-in", None);
        if steps {
            knob(ui, cx, &lfo.length, "Steps", None);
            knob(ui, cx, &lfo.glide, "Glide", None);
        } else {
            knob(ui, cx, &lfo.phase, "Phase", None);
            knob(ui, cx, &lfo.morph, "Morph", None);
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.add_space(8.0);
                for (label, shape) in [("From ", &lfo.shape_a), ("To ", &lfo.shape_b)] {
                    ui.horizontal(|ui| {
                        ui.add_sized(vec2(36.0, 20.0), egui::Label::new(RichText::new(label).size(11.0).color(TEXT_DIM)));
                        choice(ui, cx, shape, 90.0);
                    });
                    ui.add_space(3.0);
                }
            });
        }
    });
}

/// Draw the levels with the mouse. Below them, click to change a step's shape.
fn step_editor(ui: &mut Ui, cx: &Cx, lfo: &LfoParams, color: Color32, pos: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(624.0, 126.0), Sense::click_and_drag());
    let (bars, names) = rect.split_top_bottom_at_y(rect.bottom() - 18.0);
    let bars = bars.shrink2(vec2(0.0, 3.0));
    let width = rect.width() / STEPS as f32;
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, BAR_BG);

    let length = lfo.length.value();
    let playing = (pos.floor() as i32).rem_euclid(length) as usize;
    for (i, step) in lfo.steps.iter().enumerate() {
        let x = rect.left() + i as f32 * width;
        let shape = step.shape.value();
        let color = if i >= length as usize {
            TRACK
        } else if i == playing {
            Color32::WHITE
        } else {
            color
        };
        // As filled columns, which works for any shape.
        for column in 1..width as usize - 1 {
            let level = step.level.value() * shape.at(column as f32 / width);
            let x = x + column as f32 + 0.5;
            painter.vline(x, bars.bottom() - level * bars.height()..=bars.bottom() + 1.0, Stroke::new(1.0, with_alpha(color, 150)));
        }
        let name = StepShape::variants()[shape.to_index()];
        painter.text(pos2(x + width / 2.0, names.center().y), Align2::CENTER_CENTER, name, small(10.0), TEXT_DIM);
        if i % 4 == 0 && i > 0 {
            painter.vline(x, rect.y_range(), Stroke::new(1.0, GRID_MAJOR));
        }
    }

    let Some(at) = response.interact_pointer_pos() else { return };
    let step = &lfo.steps[(((at.x - rect.left()) / width).max(0.0) as usize).min(STEPS - 1)];
    let pressed_at = ui.input(|i| i.pointer.press_origin()).unwrap_or(at);
    if names.contains(pressed_at) {
        if response.clicked() {
            let next = (step.shape.value().to_index() + 1) % StepShape::variants().len();
            set(cx.setter, &step.shape, StepShape::from_index(next));
        }
        return;
    }
    let mut level = ((bars.bottom() - at.y) / bars.height()).clamp(0.0, 1.0);
    if !ui.input(|i| i.modifiers.shift) {
        level = (level * STEP_LEVELS).round() / STEP_LEVELS;
    }
    if level != step.level.value() {
        set(cx.setter, &step.level, level);
    }
}

/// All modulations as a list, with an empty one at the end.
fn matrix(ui: &mut Ui, cx: &Cx) {
    ui.horizontal(|ui| {
        for (name, width) in [("Source", 128.0), ("Scaled by", 128.0), ("Amount", 180.0), ("Destination", 100.0)] {
            ui.add_sized(vec2(width, 16.0), egui::Label::new(RichText::new(name).size(11.0).color(TEXT_FAINT)));
        }
    });
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        let empty = |s: &SlotParams| s.source.value() == Source::Off && s.dest.value() == 0;
        let first_empty = cx.p.slots.iter().position(empty);
        for (i, slot) in cx.p.slots.iter().enumerate() {
            if empty(slot) && Some(i) != first_empty {
                continue;
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                choice(ui, cx, &slot.source, 120.0);
                choice(ui, cx, &slot.via, 120.0);
                let mut amount = slot.amount.value() * 100.0;
                ui.spacing_mut().slider_width = 110.0;
                if ui.add(egui::Slider::new(&mut amount, -100.0..=100.0).suffix("%").fixed_decimals(1)).changed() {
                    set(cx.setter, &slot.amount, amount / 100.0);
                }
                let dest = slot.dest.value();
                egui::ComboBox::from_id_salt(slot.dest.name())
                    .selected_text(RichText::new(slot.dest.to_string()).size(12.0))
                    .width(150.0)
                    .height(400.0)
                    .show_ui(ui, |ui| {
                        for (i, param) in (1..).zip(&cx.dests) {
                            if ui.selectable_label(i == dest, param.name()).clicked() {
                                set(cx.setter, &slot.dest, i);
                            }
                        }
                    });
                if !empty(slot) && ui.small_button("×").clicked() {
                    disconnect(cx, slot);
                }
            });
        }
    });
}
