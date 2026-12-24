//! Vigil's look: colours, fonts, line icons and the small controls shared by the screens.
use super::*;
use egui::{epaint::RectShape, FontFamily, Painter, Response, Shape};

pub(super) const ACCENT: Color32 = Color32::from_rgb(0xD9, 0x77, 0x57);
/// Text on top of ACCENT.
pub(super) const ON_ACCENT: Color32 = Color32::from_rgb(0x1F, 0x13, 0x10);
/// Selected menu text on PINK.
pub(super) const ACCENT_INK: Color32 = Color32::from_rgb(0x9C, 0x42, 0x25);
/// Red is kept for trouble: offline cameras, alarms and errors.
pub(super) const BAD: Color32 = Color32::from_rgb(0xC0, 0x17, 0x24);
pub(super) const BG: Color32 = Color32::from_rgb(0xFA, 0xF9, 0xF5);
pub(super) const CARD: Color32 = Color32::WHITE;
pub(super) const TEXT: Color32 = Color32::from_rgb(0x14, 0x14, 0x13);
pub(super) const MUTED: Color32 = Color32::from_rgb(0x61, 0x5F, 0x58);
pub(super) const SOFT: Color32 = Color32::from_rgb(0xF3, 0xF1, 0xEA);
pub(super) const GREEN: Color32 = Color32::from_rgb(0x13, 0x7A, 0x3A);
pub(super) const DOT: Color32 = Color32::from_rgb(0x1F, 0xAE, 0x54);
pub(super) const BLUE: Color32 = Color32::from_rgb(0x21, 0x96, 0xF3);
pub(super) const ORANGE: Color32 = Color32::from_rgb(0xFF, 0x95, 0x2C);
pub(super) const PURPLE: Color32 = Color32::from_rgb(0x8E, 0x5C, 0xD9);
pub(super) const VIDEO_BG: Color32 = Color32::from_rgb(0x16, 0x18, 0x1D);
pub(super) const LINE: Color32 = Color32::from_rgb(0xE8, 0xE6, 0xDC);
pub(super) const PINK: Color32 = Color32::from_rgb(0xFB, 0xEA, 0xE2);

// The wall and the single camera view are always dark, so the pictures stand out.
pub(super) const NIGHT: Color32 = Color32::from_rgb(0x0F, 0x11, 0x14);
pub(super) const NIGHT_CARD: Color32 = Color32::from_rgb(0x1F, 0x22, 0x28);
pub(super) const NIGHT_HOVER: Color32 = Color32::from_rgb(0x2C, 0x30, 0x38);
pub(super) const NIGHT_LINE: Color32 = Color32::from_rgb(0x31, 0x35, 0x3E);
pub(super) const NIGHT_TEXT: Color32 = Color32::from_rgb(0xF2, 0xF2, 0xF0);
pub(super) const NIGHT_MUTED: Color32 = Color32::from_rgb(0xB8, 0xBC, 0xC5);
pub(super) const NIGHT_BAD: Color32 = Color32::from_rgb(0xFF, 0x6B, 0x75);

const SEMIBOLD: &str = "semibold";

/// Anuphan (Thai and Latin) ships with the app; egui's own fonts stay behind it for symbols.
pub(super) fn add_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let font = |b: &'static [u8]| Arc::new(egui::FontData::from_static(b));
    fonts.font_data.insert("anuphan".into(), font(include_bytes!("../../assets/Anuphan-Regular.ttf")));
    fonts.font_data.insert("anuphan-semibold".into(), font(include_bytes!("../../assets/Anuphan-SemiBold.ttf")));
    let mut bold = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    bold.insert(0, "anuphan-semibold".into());
    fonts.families.insert(FontFamily::Name(SEMIBOLD.into()), bold);
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "anuphan".into());
    fonts.families.entry(FontFamily::Monospace).or_default().push("anuphan".into());
    ctx.set_fonts(fonts);
}

pub(super) fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub(super) fn set_style(ctx: &egui::Context) {
    let mut v = egui::Visuals::light();
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = SOFT;
    v.selection.bg_fill = ACCENT;
    v.selection.stroke = Stroke::new(1.0_f32, ON_ACCENT);
    v.hyperlink_color = ACCENT_INK;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    v.widgets.noninteractive.fg_stroke.color = TEXT;
    v.widgets.inactive.fg_stroke.color = TEXT;
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(0xEC, 0xE9, 0xE0);
    v.widgets.inactive.bg_fill = Color32::from_rgb(0xE0, 0xDD, 0xD2);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0xE4, 0xE0, 0xD5);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = CornerRadius::same(9);
    }
    v.window_corner_radius = CornerRadius::same(16);
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(11.0, 6.0);
    });
}

pub(super) fn primary(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_string()).font(bold(14.0)).color(ON_ACCENT)).fill(ACCENT)
}

pub(super) fn icon(p: &Painter, lines: &[&[(f32, f32)]], center: Pos2, size: f32, color: Color32) {
    let k = size / 24.0;
    for l in lines {
        let pts = l.iter().map(|(x, y)| center + vec2((x - 12.0) * k, (y - 12.0) * k)).collect();
        p.add(Shape::line(pts, Stroke::new((1.8 * k).max(1.2), color)));
    }
}

/// Green dot = online, red ring = offline: the shape differs, not only the colour.
pub(super) fn status_dot(p: &Painter, c: Pos2, online: bool, dark: bool) {
    if online {
        p.circle_filled(c, 4.5, DOT);
    } else {
        p.circle_stroke(c, 4.0, Stroke::new(2.0_f32, if dark { NIGHT_BAD } else { BAD }));
    }
}

fn focus_ring(ui: &Ui, resp: &Response, rect: Rect, radius: f32) {
    if resp.has_focus() {
        ui.painter().rect_stroke(rect.expand(2.0), radius + 2.0, Stroke::new(2.0_f32, Color32::from_rgb(0x3B, 0x82, 0xF6)), StrokeKind::Outside);
    }
}

fn describe(resp: &Response, label: &str, selected: Option<bool>) {
    resp.widget_info(|| match selected {
        Some(on) => egui::WidgetInfo::selected(egui::WidgetType::Button, resp.enabled(), on, label),
        None => egui::WidgetInfo::labeled(egui::WidgetType::Button, resp.enabled(), label),
    });
}

/// A rounded filter button on a dark screen.
pub(super) fn chip(ui: &mut Ui, text: &str, on: bool) -> Response {
    let color = if on { NIGHT } else { NIGHT_MUTED };
    let g = ui.painter().layout_no_wrap(text.to_string(), bold(14.0), color);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 22.0, 36.0), Sense::click());
    let fill = if on { NIGHT_TEXT } else if resp.hovered() { NIGHT_HOVER } else { Color32::TRANSPARENT };
    ui.painter().rect(rect, 18.0, fill, Stroke::new(1.0_f32, if on { NIGHT_TEXT } else { NIGHT_LINE }), StrokeKind::Inside);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, color);
    focus_ring(ui, &resp, rect, 18.0);
    describe(&resp, text, Some(on));
    resp
}

/// A row of choices on a dark screen; returns the one clicked.
pub(super) fn segments<T: Copy + PartialEq>(ui: &mut Ui, current: T, items: &[(T, &str, &str)]) -> Option<T> {
    let mut picked = None;
    let names: Vec<_> = items
        .iter()
        .map(|(v, text, _)| ui.painter().layout_no_wrap(text.to_string(), bold(14.0), if *v == current { NIGHT } else { NIGHT_MUTED }))
        .collect();
    let widths: Vec<f32> = names.iter().map(|g| (g.size().x + 24.0).max(42.0)).collect();
    let total = widths.iter().sum::<f32>() + 2.0 * (items.len().max(1) - 1) as f32 + 8.0;
    let (bar, whole) = ui.allocate_exact_size(vec2(total, 44.0), Sense::hover());
    ui.painter().rect_filled(bar, 14.0, NIGHT_CARD);
    let mut x = bar.left() + 4.0;
    for (((v, text, hint), g), w) in items.iter().zip(names).zip(widths) {
        let on = *v == current;
        let rect = Rect::from_min_size(Pos2::new(x, bar.top() + 4.0), vec2(w, 36.0));
        x += w + 2.0;
        let resp = ui.interact(rect, whole.id.with(*text), Sense::click());
        if on || resp.hovered() {
            ui.painter().rect_filled(rect, 10.0, if on { NIGHT_TEXT } else { NIGHT_HOVER });
        }
        ui.painter().galley(rect.center() - g.size() / 2.0, g, if on { NIGHT } else { NIGHT_MUTED });
        focus_ring(ui, &resp, rect, 10.0);
        describe(&resp, hint, Some(on));
        if resp.on_hover_text(*hint).clicked() {
            picked = Some(*v);
        }
    }
    picked
}

/// Icon button on a dark screen, with a label beside the icon unless `label` is empty.
pub(super) fn dark_button(ui: &mut Ui, lines: &[&[(f32, f32)]], label: &str, hint: &str, enabled: bool, hot: bool) -> Response {
    let color = match (enabled, hot) {
        (false, _) => Color32::from_rgb(0x6B, 0x70, 0x7A),
        (_, true) => ON_ACCENT,
        _ => NIGHT_TEXT,
    };
    let g = ui.painter().layout_no_wrap(label.to_string(), bold(14.0), color);
    let w = if label.is_empty() { 44.0 } else { g.size().x + 54.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 44.0), if enabled { Sense::click() } else { Sense::hover() });
    let fill = if hot { ACCENT } else if enabled && resp.hovered() { NIGHT_HOVER } else { NIGHT_CARD };
    ui.painter().rect(rect, 12.0, fill, Stroke::new(1.0_f32, if hot { ACCENT } else { NIGHT_LINE }), StrokeKind::Inside);
    let ic = if label.is_empty() { rect.center() } else { rect.left_center() + vec2(24.0, 0.0) };
    icon(ui.painter(), lines, ic, 20.0, color);
    ui.painter().galley(Pos2::new(rect.left() + 40.0, rect.center().y - g.size().y / 2.0), g, color);
    focus_ring(ui, &resp, rect, 12.0);
    describe(&resp, if label.is_empty() { hint } else { label }, None);
    if hint.is_empty() { resp } else { resp.on_hover_text(hint) }
}

/// A white card floating over the map. Clicks on it don't reach the map.
pub(super) fn plate(ui: &mut Ui, id: &str, rect: Rect) {
    ui.interact(rect, Id::new(("plate", id)), Sense::click_and_drag());
    let shadow = egui::epaint::Shadow { offset: [0, 4], blur: 18, spread: 0, color: Color32::from_black_alpha(34) };
    ui.painter().add(shadow.as_shape(rect, CornerRadius::same(14)));
    ui.painter().rect_filled(rect, 14.0, CARD);
}

/// Button on a plate: icon, label or both. `on` = switched on.
pub(super) fn light_button(ui: &mut Ui, lines: &[&[(f32, f32)]], label: &str, hint: &str, on: bool) -> Response {
    let color = if on { Color32::WHITE } else { TEXT };
    let g = ui.painter().layout_no_wrap(label.to_string(), bold(14.0), color);
    let ic = if lines.is_empty() { 0.0 } else { 26.0 };
    let w = if label.is_empty() { 40.0 } else { g.size().x + ic + 24.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 40.0), Sense::click());
    let fill = if on { TEXT } else if resp.hovered() { SOFT } else { Color32::TRANSPARENT };
    ui.painter().rect_filled(rect, 10.0, fill);
    if ic > 0.0 {
        let c = if label.is_empty() { rect.center() } else { rect.left_center() + vec2(22.0, 0.0) };
        icon(ui.painter(), lines, c, 19.0, color);
    }
    ui.painter().galley(Pos2::new(rect.left() + 12.0 + ic, rect.center().y - g.size().y / 2.0), g, color);
    focus_ring(ui, &resp, rect, 10.0);
    describe(&resp, if label.is_empty() { hint } else { label }, Some(on));
    if hint.is_empty() { resp } else { resp.on_hover_text(hint) }
}

/// An on/off switch with its label on the left.
pub(super) fn switch(ui: &mut Ui, text: &str, on: &mut bool, color: Color32) -> Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(14.0), color);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(g.size().x + 54.0, 40.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    ui.painter().galley(Pos2::new(rect.left(), rect.center().y - g.size().y / 2.0), g, color);
    let track = Rect::from_center_size(rect.right_center() - vec2(21.0, 0.0), vec2(42.0, 25.0));
    ui.painter().rect_filled(track, 12.5, if *on { ACCENT } else { Color32::from_rgb(0x56, 0x5A, 0x64) });
    let x = if *on { track.right() - 12.5 } else { track.left() + 12.5 };
    ui.painter().circle_filled(Pos2::new(x, track.center().y), 9.5, Color32::WHITE);
    focus_ring(ui, &resp, rect, 8.0);
    describe(&resp, text, Some(*on));
    resp
}

/// The part of a picture that fills a box of another shape without stretching (like CSS `cover`).
pub(super) fn cover_uv(tex: [usize; 2], rect: Rect) -> Rect {
    let pic = tex[0].max(1) as f32 / tex[1].max(1) as f32;
    let cell = rect.width() / rect.height().max(1.0);
    let size = if cell > pic { vec2(1.0, pic / cell) } else { vec2(cell / pic, 1.0) };
    Rect::from_center_size(Pos2::new(0.5, 0.5), size)
}

pub(super) fn rounded_picture(p: &Painter, rect: Rect, radius: CornerRadius, tex: egui::TextureId, uv: Rect, tint: Color32) {
    p.add(RectShape::filled(rect, radius, tint).with_texture(tex, uv));
}

/// Name cut to fit `width`, with "…" at the end.
pub(super) fn fitted(p: &Painter, text: &str, font: FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
    p.layout_job(job)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_crops_the_long_side() {
        let wide = cover_uv([640, 360], Rect::from_min_size(Pos2::ZERO, vec2(320.0, 90.0)));
        assert_eq!((wide.width(), wide.height()), (1.0, 0.5));
        let tall = cover_uv([640, 360], Rect::from_min_size(Pos2::ZERO, vec2(160.0, 180.0)));
        assert_eq!((tall.width(), tall.height()), (0.5, 1.0));
    }
}
