//! The window.

use nih_plug::prelude::*;
use nih_plug_egui::create_egui_editor;
use nih_plug_egui::egui::{self, Align, Color32, Frame, Layout, RichText};
use pedal::presets::Presets;
use pedal::theme::{self, BG_TOP};
use pedal::widgets::knob;
use std::sync::Arc;

use crate::factory::FACTORY;
use crate::EPianoParams;

pub const WIDTH: u32 = 700;
pub const HEIGHT: u32 = 200;
const COLOR: Color32 = Color32::from_rgb(222, 120, 84);

pub fn create(params: Arc<EPianoParams>) -> Option<Box<dyn Editor>> {
    create_egui_editor(
        params.editor_state.clone(),
        Presets::new("pedanT E-Piano", &[]).with_factory(FACTORY),
        |ctx, _| theme::apply(ctx),
        move |ctx, setter, presets| {
            // Automation changes what is shown: keep repainting.
            ctx.request_repaint();
            let p = &*params;
            egui::CentralPanel::default().frame(Frame::new().fill(BG_TOP).inner_margin(16.0)).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("pedanT E-Piano").size(18.0).strong().color(COLOR));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| presets.menu(ui, setter, p));
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    for (param, hint) in [
                        (&p.hammer, "Harder tips give a brighter attack"),
                        (&p.tine, "The bell-like ting of the attack"),
                        (&p.offset, "Of the tines from the middle of the pickups: at 0 % the octave is heard"),
                        (&p.distance, "Of the tines to the pickups: closer barks more"),
                        (&p.decay, "How long notes ring"),
                        (&p.tremolo_rate, "Speed of the tremolo"),
                        (&p.tremolo, "From side to side"),
                        (&p.gain, "Volume"),
                    ] {
                        knob(ui, setter, param, 64.0, COLOR).on_hover_text(hint);
                    }
                });
            });
        },
    )
}
