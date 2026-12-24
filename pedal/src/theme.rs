//! Colours and styling.

use nih_plug_egui::egui::{self, ecolor::Hsva, Color32, CornerRadius, Stroke};

pub const BG_TOP: Color32 = Color32::from_rgb(17, 19, 27);
pub const BG_BOTTOM: Color32 = Color32::from_rgb(27, 29, 41);
pub const BAR_BG: Color32 = Color32::from_rgb(13, 14, 20);
pub const GRID: Color32 = Color32::from_rgba_premultiplied(9, 9, 11, 11);
pub const GRID_MAJOR: Color32 = Color32::from_rgba_premultiplied(18, 18, 22, 22);
pub const ZERO_LINE: Color32 = Color32::from_rgba_premultiplied(48, 50, 58, 58);
pub const TEXT: Color32 = Color32::from_rgb(222, 224, 232);
pub const TEXT_DIM: Color32 = Color32::from_rgb(128, 132, 148);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(78, 82, 98);
pub const EQ_LABEL: Color32 = Color32::from_rgb(242, 196, 120);
pub const CURVE: Color32 = Color32::from_rgb(255, 236, 200);
pub const ACCENT: Color32 = Color32::from_rgb(120, 200, 255);
pub const PANEL_BG: Color32 = Color32::from_rgba_premultiplied(20, 22, 31, 238);
pub const KNOB_BG: Color32 = Color32::from_rgb(30, 32, 44);
pub const TRACK: Color32 = Color32::from_rgb(52, 55, 70);

/// Distinct, evenly spread hues for the bands (golden-ratio hue stepping).
pub fn band_color(index: usize) -> Color32 {
    let hue = (0.58 + index as f32 * 0.618_034) % 1.0;
    Hsva::new(hue, 0.62, 0.98, 1.0).into()
}

pub fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

pub fn apply(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG_TOP;
    v.window_fill = Color32::from_rgb(26, 28, 38);
    v.window_stroke = Stroke::new(1.0, Color32::from_rgb(55, 58, 75));
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(8);
    v.selection.bg_fill = Color32::from_rgb(54, 92, 140);
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.extreme_bg_color = Color32::from_rgb(14, 15, 21);
    let r = CornerRadius::same(6);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = r;
    }
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(34, 36, 50);
    v.widgets.inactive.bg_fill = Color32::from_rgb(34, 36, 50);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(46, 49, 66);
    v.widgets.hovered.bg_fill = Color32::from_rgb(46, 49, 66);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(58, 62, 84);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_DIM);
    ctx.set_visuals(v);

    ctx.style_mut(|s| {
        s.spacing.button_padding = egui::vec2(8.0, 4.0);
        s.spacing.item_spacing = egui::vec2(6.0, 5.0);
        s.interaction.tooltip_delay = 0.4;
    });
}
