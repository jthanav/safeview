//! The store map: camera pins on a 3D or flat model of the shop, and editing where cameras hang.
use super::look::*;
use super::*;
use crate::map3d::{light_at, Eye, Marks, Model, Picture, Renderer};
use egui::{Key, PointerButton, Slider};

/// Pins float this far above their camera.
const PIN_LIFT: f32 = 3.2;
const PIN_R: f32 = 16.0;
const INSET: f32 = 16.0;
const PANEL_W: f32 = 316.0;
const PEEK_W: f32 = 344.0;
const FLAT_PITCH: f32 = 1.5706;

/// Where the map is seen from. Metres and radians, `fov` in degrees.
#[derive(Clone, Copy, PartialEq)]
struct View {
    x: f32,
    z: f32,
    yaw: f32,
    pitch: f32,
    dist: f32,
    fov: f32,
}

impl View {
    fn home(model: &Model) -> View {
        let size = model.details.width.max(model.details.depth);
        View { x: 0.0, z: 3.0, yaw: 0.52, pitch: 0.66, dist: 122.0 * size / 68.0, fov: 32.0 }
    }

    fn flat(self) -> View {
        View { yaw: 0.0, pitch: FLAT_PITCH, fov: 5.0, ..self }
    }

    /// `free` = the part of the map not under cards.
    fn eye(self, rect: Rect, free: Rect) -> Eye {
        let fit = (1.5 / (free.width() / free.height()).max(0.4)).max(1.0);
        // The same size on screen whatever the lens.
        let dist = self.dist * fit * 16f32.to_radians().tan() / (self.fov.to_radians() / 2.0).tan();
        let shift = (free.center() - rect.center()) / (rect.size() * 0.5);
        Eye::orbit(self.x, self.z, self.yaw, self.pitch, dist, self.fov, rect.width() / rect.height(), [shift.x, -shift.y])
    }

    fn toward(self, goal: View, k: f32) -> View {
        let e = |a: f32, b: f32| if (b - a).abs() < 1e-4 { b } else { a + (b - a) * k };
        View { x: e(self.x, goal.x), z: e(self.z, goal.z), yaw: e(self.yaw, goal.yaw), pitch: e(self.pitch, goal.pitch), dist: e(self.dist, goal.dist), fov: e(self.fov, goal.fov) }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Show {
    All,
    Online,
    Offline,
}

pub(super) struct MapView {
    draw: Renderer,
    model: Arc<Model>,
    imported: bool,
    now: View,
    goal: View,
    flat: bool,
    roof: bool,
    cover: bool,
    pan: bool,
    panel: bool,
    query: String,
    show: Show,
    sel: Option<u32>,
    edit: bool,
    /// The next click on the ground puts this camera there.
    placing: Option<u32>,
    /// Room taken by the cards at the left and right, eased like the view.
    pad: [f32; 2],
    /// From the pointer to the pin, when a drag began.
    grab: Vec2,
    /// A slider is being dragged, and its undo step is already kept.
    sliding: bool,
    /// Earlier places of cameras changed in this edit, newest last.
    undo: Vec<(u32, Option<Pin>)>,
}

impl Default for MapView {
    fn default() -> Self {
        let model = Arc::new(Model::blank());
        let home = View::home(&model);
        MapView { draw: Renderer::default(), model, imported: false, now: home, goal: home, flat: false, roof: false, cover: false, pan: false, panel: true, query: String::new(), show: Show::All, sel: None, edit: false, placing: None, pad: [0.0, PANEL_W + INSET], grab: Vec2::ZERO, sliding: false, undo: Vec::new() }
    }
}

impl MapView {
    /// The camera whose picture is open on the map.
    pub(super) fn selected(&self) -> Option<u32> {
        self.sel
    }

    fn fit(&mut self) {
        let home = View::home(&self.model);
        self.goal = if self.flat { home.flat() } else { home };
    }

    /// The part of the map not covered by cards at the sides.
    fn make_room(&mut self, ui: &Ui, rect: Rect, goal: [f32; 2]) -> Rect {
        let k = ease(ui);
        for (p, g) in self.pad.iter_mut().zip(goal) {
            *p = if (g - *p).abs() < 0.5 { g } else { *p + (g - *p) * k };
        }
        if self.pad != goal {
            ui.ctx().request_repaint();
        }
        Rect::from_min_max(rect.min + vec2(self.pad[0], 0.0), rect.max - vec2(self.pad[1], 0.0))
    }

    fn set_flat(&mut self, flat: bool) {
        self.flat = flat;
        let home = View::home(&self.model);
        self.goal = if flat { self.goal.flat() } else { View { yaw: home.yaw, pitch: home.pitch, fov: home.fov, ..self.goal } };
    }

    fn keep_inside(&mut self) {
        let (w, d) = (self.model.details.width / 2.0 + 2.0, self.model.details.depth / 2.0 + 4.0);
        let far = 210.0 * w.max(d) / 38.0;
        for v in [&mut self.goal, &mut self.now] {
            v.x = v.x.clamp(-w, w);
            v.z = v.z.clamp(-d, d);
            v.dist = v.dist.clamp(16.0, far.max(20.0));
        }
    }
}

/// How far to move toward a goal in this frame: the same speed whatever the frame rate.
fn ease(ui: &Ui) -> f32 {
    1.0 - 0.86f32.powf(ui.input(|i| i.stable_dt).min(0.1) * 60.0)
}

/// Clockwise from the bottom of the map, 0 to 359.
fn heading(dx: f32, dz: f32) -> f32 {
    dx.atan2(dz).to_degrees().rem_euclid(360.0).round() % 360.0
}

/// Labels that fit without covering a pin or each other; earlier ones win.
fn free_labels(labels: &[(Rect, bool)], pins: &[Pos2]) -> Vec<bool> {
    let mut used: Vec<Rect> = Vec::new();
    labels
        .iter()
        .enumerate()
        .map(|(i, (r, must))| {
            let clear = pins.iter().enumerate().all(|(j, p)| i == j || r.distance_to_pos(*p) > PIN_R) && used.iter().all(|u| !u.expand(4.0).intersects(*r));
            if clear || *must {
                used.push(*r);
            }
            clear || *must
        })
        .collect()
}

fn map_file() -> PathBuf {
    data_dir().join("maps").join("map.vigilmap")
}

fn open_model(path: &std::path::Path) -> Result<Model, String> {
    const MAX: u64 = 64 << 20;
    match std::fs::metadata(path) {
        Ok(m) if m.len() > MAX => return Err("This file is too large to be a Vigil map.".into()),
        Ok(_) => {}
        Err(e) => return Err(format!("Could not open the map: {e}")),
    }
    Model::read(&std::fs::read(path).map_err(|e| format!("Could not open the map: {e}"))?)
}

impl App {
    /// Opens the map imported earlier, or a map file the app was started with.
    pub(super) fn load_map(&mut self) {
        let given = std::env::args_os().nth(1).map(PathBuf::from).filter(|p| p.extension().is_some_and(|e| e == "vigilmap"));
        // Behind the lock screen nothing may change.
        if let Some(path) = given.filter(|_| !self.lock.locked) {
            self.tab = Tab::Map;
            self.import_map(&path);
            if self.map.imported {
                return;
            }
        }
        if self.screenshot.is_some() || !map_file().exists() {
            return;
        }
        match open_model(&map_file()) {
            Ok(m) => self.use_model(m),
            Err(e) => self.toast(e, BAD),
        }
    }

    fn use_model(&mut self, m: Model) {
        self.map.model = Arc::new(m);
        self.map.imported = true;
        self.map.fit();
        self.map.now = self.map.goal;
    }

    fn import_map(&mut self, path: &std::path::Path) {
        let saved = open_model(path).and_then(|m| {
            let to = map_file();
            let copy = || {
                std::fs::create_dir_all(to.parent().expect("inside the data folder"))?;
                // Copied beside it first, so a failed copy never replaces a good map.
                let tmp = to.with_extension("tmp");
                std::fs::copy(path, &tmp)?;
                std::fs::rename(tmp, &to)
            };
            copy().map(|_| m).map_err(|e| format!("Could not keep a copy of the map: {e}"))
        });
        match saved {
            Ok(m) => {
                let name = if m.details.name.is_empty() { "Map".into() } else { m.details.name.clone() };
                let placed = self.saved.place_from_plan(&m.details.cameras);
                self.use_model(m);
                self.dirty = true;
                let more = if placed > 0 { format!(" {placed} cameras were placed by channel number. Check them in Edit cameras.") } else { String::new() };
                self.toast(format!("{name} imported.{more}"), GREEN);
            }
            Err(e) => self.toast(e, BAD),
        }
    }

    fn pick_map(&mut self) {
        if let Some(path) = rfd::FileDialog::new().set_title("Import map").add_filter("Vigil map", &["vigilmap"]).pick_file() {
            self.import_map(&path);
        }
    }

    pub(super) fn show_on_map(&mut self, id: u32) {
        self.tab = Tab::Map;
        self.map.edit = false;
        self.map.placing = None;
        self.select_on_map(Some(id));
    }

    fn select_on_map(&mut self, id: Option<u32>) {
        self.map.sel = id;
        let Some(p) = id.and_then(|id| self.saved.pin(id)) else { return };
        let (s, c) = p.dir.to_radians().sin_cos();
        let g = &mut self.map.goal;
        (g.x, g.z, g.dist) = (p.x + s * 4.0, p.z + c * 4.0, g.dist.min(46.0));
        self.map.roof = false;
    }

    /// Changes where a camera hangs; `step` = this can be undone on its own.
    fn set_pin(&mut self, id: u32, pin: Option<Pin>, step: bool) {
        if step {
            self.map.undo.push((id, self.saved.pin(id)));
        }
        self.saved.places.entry(id).or_default().pin = pin;
        self.dirty = true;
    }

    fn undo_pin(&mut self) {
        if let Some((id, pin)) = self.map.undo.pop() {
            if self.device(id).is_some() {
                self.set_pin(id, pin, false);
                self.map.sel = Some(id);
            }
        }
    }

    // ------------------------------------------------------------ the screen

    pub(super) fn ui_map(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        if self.map.sel.is_some_and(|id| self.device(id).is_none()) {
            self.map.sel = None;
        }
        if let Some(f) = ui.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone())) {
            self.import_map(&f);
        }
        // A small window has no room for the list beside an open camera.
        let narrow = rect.width() < PANEL_W + PEEK_W + 2.0 * INSET + 300.0;
        let open = self.map.edit || (self.map.panel && !(narrow && self.map.sel.is_some()));
        let free = if open { rect.with_max_x(rect.right() - PANEL_W - INSET) } else { rect };

        // Look at the part that no card covers, unless the window is too narrow for that.
        let peek = !self.map.edit && self.map.sel.is_some() && free.width() - PEEK_W - INSET > 300.0;
        let clear = self.map.make_room(ui, rect, [if peek { PEEK_W + INSET } else { 0.0 }, rect.right() - free.right()]);

        let back = ui.interact(rect, Id::new("map"), Sense::click_and_drag());
        self.steer(ui, &back, rect, clear);
        let eye = self.map.now.eye(rect, clear);
        self.paint_map(ui, rect, eye);
        if let Some(e) = self.map.draw.error() {
            ui.painter().rect_filled(rect, 0.0, SOFT);
            ui.painter().text(free.center(), Align2::CENTER_CENTER, format!("The map cannot be drawn on this computer.\n{e}"), FontId::proportional(15.0), MUTED);
        }
        let on_pin = self.ui_pins(ui, rect, free, &eye);
        if back.clicked() && !on_pin {
            self.click_ground(&eye, rect, back.interact_pointer_pos());
        }

        self.ui_map_header(ui, rect);
        self.ui_map_tools(ui, free);
        self.ui_map_actions(ui, rect);
        if open {
            let r = Rect::from_min_max(Pos2::new(rect.right() - PANEL_W - INSET, rect.top() + 78.0), rect.max - Vec2::splat(INSET));
            plate(ui, "panel", r);
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(r.shrink(14.0)), |ui| {
                ui.set_clip_rect(r.shrink(6.0));
                if self.map.edit { self.ui_edit_panel(ui) } else { self.ui_camera_list(ui) }
            });
        }
        if self.map.edit {
            self.ui_edit_hint(ui, free);
        } else if let Some(d) = self.map.sel.and_then(|id| self.device(id)).cloned() {
            self.ui_peek(ui, &d, rect);
        } else if !self.map.imported && self.saved.places.values().all(|p| p.pin.is_none()) {
            self.ui_no_map(ui, free);
        }
        self.map_keys(ui);
        ui.allocate_rect(rect, Sense::hover());
    }

    /// Turns, moves and zooms the view with the mouse.
    fn steer(&mut self, ui: &Ui, back: &egui::Response, rect: Rect, free: Rect) {
        let m = &mut self.map;
        let unit = |p: Pos2| [(p.x - rect.center().x) / rect.width() * 2.0, (rect.center().y - p.y) / rect.height() * 2.0];
        let (shift, space, scroll, pinch) = ui.input(|i| (i.modifiers.shift, i.key_down(Key::Space), i.smooth_scroll_delta.y, i.zoom_delta()));
        let over = back.hovered();
        if let (true, Some(at)) = (over && (scroll != 0.0 || pinch != 1.0), back.hover_pos()) {
            // The spot under the pointer stays under it.
            let before = m.goal.eye(rect, free).ground(unit(at), 0.0);
            // Pinching also reports as scrolling with Ctrl; it must not count twice.
            let k = if pinch != 1.0 { 1.0 / pinch } else { (-scroll * 0.0032).exp() };
            m.goal.dist *= k;
            m.keep_inside();
            let after = m.goal.eye(rect, free).ground(unit(at), 0.0);
            if let (Some(a), Some(b)) = (before, after) {
                m.goal.x += a[0] - b[0];
                m.goal.z += a[1] - b[1];
            }
        }
        if back.dragged() {
            let d = back.drag_delta();
            let middle = back.dragged_by(PointerButton::Middle);
            let pan = !middle && (m.flat || m.pan || shift || space || back.dragged_by(PointerButton::Secondary));
            if pan {
                if let Some(at) = back.interact_pointer_pos() {
                    let eye = m.now.eye(rect, free);
                    if let (Some(a), Some(b)) = (eye.ground(unit(at - d), 0.0), eye.ground(unit(at), 0.0)) {
                        // Near the horizon a pixel is a long way; don't jump.
                        let (dx, dz) = ((a[0] - b[0]).clamp(-8.0, 8.0), (a[1] - b[1]).clamp(-8.0, 8.0));
                        for v in [&mut m.now, &mut m.goal] {
                            v.x += dx;
                            v.z += dz;
                        }
                    }
                }
            } else if !m.flat {
                for v in [&mut m.now, &mut m.goal] {
                    v.yaw -= d.x * 0.007;
                    v.pitch = (v.pitch + d.y * 0.005).clamp(0.28, 1.4);
                }
            }
        }
        m.keep_inside();
        m.now = m.now.toward(m.goal, ease(ui));
        if m.now != m.goal {
            ui.ctx().request_repaint();
        }
        if over {
            let hand = if m.placing.is_some() { egui::CursorIcon::Crosshair } else if back.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Default };
            ui.ctx().set_cursor_icon(hand);
        }
    }

    fn map_keys(&mut self, ui: &Ui) {
        if self.add.is_some() || self.dev_form.is_some() || ui.ctx().wants_keyboard_input() {
            return;
        }
        let (roof, home, esc, undo) = ui.input(|i| (i.key_pressed(Key::O), i.key_pressed(Key::H), i.key_pressed(Key::Escape), i.modifiers.command && i.key_pressed(Key::Z)));
        let (dx, dy) = ui.input(|i| {
            let k = |a, b| i.key_down(b) as i32 as f32 - i.key_down(a) as i32 as f32;
            (k(Key::ArrowLeft, Key::ArrowRight), k(Key::ArrowUp, Key::ArrowDown))
        });
        let m = &mut self.map;
        m.roof ^= roof;
        if home {
            m.fit();
        }
        if dx != 0.0 || dy != 0.0 {
            let (s, c) = m.goal.yaw.sin_cos();
            let by = m.goal.dist * 0.6 * ui.input(|i| i.stable_dt).min(0.1);
            m.goal.x += (dx * c + dy * s) * by;
            m.goal.z += (dy * c - dx * s) * by;
        }
        if esc {
            if m.placing.is_some() {
                m.placing = None;
            } else if m.sel.is_some() {
                m.sel = None;
            } else {
                m.edit = false;
            }
        }
        if undo && m.edit {
            self.undo_pin();
        }
    }

    fn hour(&self) -> f32 {
        // By the minute, so an idle map is not drawn again and again.
        ((self.now as i64).rem_euclid(86400) / 60) as f32 / 60.0
    }

    fn paint_map(&self, ui: &Ui, rect: Rect, eye: Eye) {
        let mut marks = Marks::default();
        for d in self.saved.devices.iter().filter(|d| d.is_camera()) {
            let Some(p) = self.saved.pin(d.id) else { continue };
            let sel = self.map.sel == Some(d.id);
            if sel || self.map.cover {
                let [r, g, b, _] = ACCENT.to_array();
                marks.cone(p.x, p.z, p.dir, p.fov, p.range, 0.3, if sel { [r, g, b, 120] } else { [0x2E, 0x6F, 0xA8, 46] });
            }
            marks.pole(p.x, p.z, p.height + PIN_LIFT, [255, 255, 255, 170]);
        }
        let f = Picture { model: self.map.model.clone(), eye, light: light_at(self.hour()), roof: self.map.roof, marks };
        ui.painter().add(self.map.draw.paint(rect, 0, f));
    }

    // ------------------------------------------------------------ pins

    /// Draws the pins; true when the pointer is on one.
    fn ui_pins(&mut self, ui: &mut Ui, rect: Rect, free: Rect, eye: &Eye) -> bool {
        let at = |p: [f32; 3]| eye.project(p).map(|[x, y]| rect.center() + vec2(x * rect.width(), -y * rect.height()) * 0.5);
        let mut pins: Vec<(Device, Pin, Pos2)> = Vec::new();
        for d in self.saved.devices.iter().filter(|d| d.is_camera()) {
            let Some(p) = self.saved.pin(d.id) else { continue };
            if let Some(pos) = at([p.x, p.height + PIN_LIFT, p.z]).filter(|p| rect.expand(20.0).contains(*p)) {
                pins.push((d.clone(), p, pos));
            }
        }
        // The nearest pin is drawn last, on top; the selected one above all.
        pins.sort_by_key(|(d, _, pos)| (self.map.sel == Some(d.id), pos.y as i32));
        let unit = |p: Pos2| [(p.x - rect.center().x) / rect.width() * 2.0, (rect.center().y - p.y) / rect.height() * 2.0];
        let mut on_pin = false;
        let mut hovered = None;
        for (d, pin, pos) in &pins {
            let sense = if self.map.edit { Sense::click_and_drag() } else { Sense::click() };
            let r = ui.interact(Rect::from_center_size(*pos, Vec2::splat(PIN_R * 2.0 + 4.0)), Id::new(("pin", d.id)), sense);
            r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, self.map.sel == Some(d.id), &d.name));
            if r.hovered() || r.has_focus() {
                hovered = Some(d.id);
            }
            on_pin |= r.hovered();
            if self.map.edit {
                if r.drag_started() {
                    self.map.sel = Some(d.id);
                    self.map.grab = r.interact_pointer_pos().map_or(Vec2::ZERO, |p| *pos - p);
                    self.set_pin(d.id, Some(*pin), true);
                }
                if let (true, Some(p)) = (r.dragged(), r.interact_pointer_pos()) {
                    if let Some([x, z]) = eye.ground(unit(p + self.map.grab), pin.height + PIN_LIFT) {
                        let (x, z) = self.on_site(x, z);
                        self.set_pin(d.id, Some(Pin { x, z, ..*pin }), false);
                    }
                }
                if r.clicked() {
                    self.map.sel = Some(d.id);
                }
                r.on_hover_cursor(egui::CursorIcon::Move);
            } else if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                let id = (self.map.sel != Some(d.id)).then_some(d.id);
                self.select_on_map(id);
            }
        }
        self.ui_turn_handle(ui, eye, &at, &unit);

        let p = ui.painter_at(rect);
        // Labels are dealt out from the front pin backward.
        let front: Vec<_> = pins.iter().rev().collect();
        let names: Vec<_> = front.iter().map(|(d, ..)| fitted(&p, &d.name, bold(13.0), TEXT, 150.0)).collect();
        let boxes: Vec<(Rect, bool)> = front.iter().zip(&names).map(|((d, _, pos), g)| (Rect::from_center_size(*pos + vec2(0.0, PIN_R + 17.0), g.size() + vec2(16.0, 8.0)), hovered == Some(d.id) || self.map.sel == Some(d.id))).collect();
        let spots: Vec<Pos2> = front.iter().map(|(_, _, pos)| *pos).collect();
        let shown = free_labels(&boxes, &spots);
        for (d, _, pos) in &pins {
            let (online, _) = self.status_of(d);
            let sel = self.map.sel == Some(d.id);
            let fill = if sel { ACCENT } else if online { TEXT } else { CARD };
            let ink = if sel { ON_ACCENT } else if online { Color32::WHITE } else { BAD };
            let ring = if online || sel { Color32::WHITE } else { BAD };
            let r = if hovered == Some(d.id) || sel { PIN_R + 2.0 } else { PIN_R };
            p.circle_filled(*pos + vec2(0.0, 2.0), r + 1.5, Color32::from_black_alpha(40));
            p.circle(*pos, r, fill, Stroke::new(2.0_f32, ring));
            icon(&p, if online { icons::CAM } else { icons::OFF }, *pos, 17.0, ink);
        }
        for ((r, must), (g, show)) in boxes.iter().zip(names.into_iter().zip(shown)) {
            if show && (*must || free.contains_rect(*r)) {
                p.rect(*r, 7.0, CARD, Stroke::new(1.0_f32, LINE), StrokeKind::Outside);
                p.galley(r.min + vec2(8.0, 4.0), g, TEXT);
            }
        }
        on_pin
    }

    /// The round handle in front of the selected camera that turns it.
    fn ui_turn_handle(&mut self, ui: &mut Ui, eye: &Eye, at: &impl Fn([f32; 3]) -> Option<Pos2>, unit: &impl Fn(Pos2) -> [f32; 2]) {
        let Some((id, pin)) = self.map.sel.filter(|_| self.map.edit).and_then(|id| Some((id, self.saved.pin(id)?))) else { return };
        const LEVEL: f32 = 0.3;
        let (s, c) = pin.dir.to_radians().sin_cos();
        let (Some(foot), Some(head)) = (at([pin.x, LEVEL, pin.z]), at([pin.x, pin.height + PIN_LIFT, pin.z])) else { return };
        // Far enough out to stay clear of the pin itself, also when seen from afar.
        let reach = pin.range.clamp(5.0, 9.0);
        let spot = |k: f32| at([pin.x + s * reach * k, LEVEL, pin.z + c * reach * k]);
        let clear = |t: &Pos2| t.distance(head) > PIN_R + 18.0 && t.distance(foot) > 30.0;
        let Some(tip) = [1.0, 1.5, 2.0, 3.0, 4.0].into_iter().filter_map(spot).find(clear).or_else(|| spot(1.0)) else { return };
        let r = ui.interact(Rect::from_center_size(tip, Vec2::splat(32.0)), Id::new("turn"), Sense::drag());
        if r.drag_started() {
            self.set_pin(id, Some(pin), true);
        }
        if let (true, Some(p)) = (r.dragged(), r.interact_pointer_pos()) {
            if let Some([x, z]) = eye.ground(unit(p), LEVEL) {
                self.set_pin(id, Some(Pin { dir: heading(x - pin.x, z - pin.z), ..pin }), false);
            }
        }
        let p = ui.painter();
        p.line_segment([foot, tip], Stroke::new(2.0_f32, Color32::WHITE));
        p.circle(tip, if r.hovered() || r.dragged() { 13.0 } else { 11.0 }, ACCENT, Stroke::new(2.0_f32, Color32::WHITE));
        icon(p, icons::ROT, tip, 13.0, ON_ACCENT);
        r.on_hover_cursor(egui::CursorIcon::Grab).on_hover_text("Drag to turn the camera");
    }

    fn on_site(&self, x: f32, z: f32) -> (f32, f32) {
        let d = &self.map.model.details;
        (x.clamp(-d.width / 2.0, d.width / 2.0), z.clamp(-d.depth / 2.0, d.depth / 2.0))
    }

    fn click_ground(&mut self, eye: &Eye, rect: Rect, pos: Option<Pos2>) {
        let Some(id) = self.map.placing else {
            self.map.sel = None;
            return;
        };
        let Some([x, z]) = pos.and_then(|p| eye.ground([(p.x - rect.center().x) / rect.width() * 2.0, (rect.center().y - p.y) / rect.height() * 2.0], 0.0)) else { return };
        let (x, z) = self.on_site(x, z);
        // Most cameras look inward.
        self.set_pin(id, Some(Pin { x, z, height: 4.0, dir: heading(-x, -z), fov: 90.0, range: 12.0 }), true);
        self.map.placing = None;
        self.map.sel = Some(id);
    }

    // ------------------------------------------------------------ plates over the map

    fn ui_map_header(&mut self, ui: &mut Ui, rect: Rect) {
        let cams: Vec<Device> = self.saved.devices.iter().filter(|d| d.is_camera()).cloned().collect();
        let online = cams.iter().filter(|d| self.status_of(d).0).count();
        let name = match (self.map.imported, self.map.model.details.name.as_str()) {
            (true, n) if !n.is_empty() => n.to_string(),
            _ => "Map".into(),
        };
        let p = ui.painter();
        let title = fitted(p, &name, bold(21.0), TEXT, 260.0);
        let sub = p.layout_no_wrap(format!("{online} of {} cameras online", cams.len()), FontId::proportional(14.0), MUTED);
        let r = Rect::from_min_size(rect.min + Vec2::splat(INSET), vec2(title.size().x.max(sub.size().x) + 32.0, 62.0));
        plate(ui, "header", r);
        ui.painter().galley(r.min + vec2(16.0, 7.0), title, TEXT);
        ui.painter().galley(r.min + vec2(16.0, 35.0), sub, MUTED);
    }

    fn row(ui: &mut Ui, id: &str, rect: Rect, add: impl FnOnce(&mut Ui)) {
        plate(ui, id, rect);
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(rect.shrink(4.0)).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            add(ui);
        });
    }

    fn ui_map_actions(&mut self, ui: &mut Ui, rect: Rect) {
        let top = rect.top() + INSET;
        let right = rect.right() - INSET;
        let edit = self.map.edit;
        let r = Rect::from_min_max(Pos2::new(right - PANEL_W, top), Pos2::new(right, top + 48.0));
        Self::row(ui, "actions", r, |ui| {
            for (flat, name, hint) in [(true, "2D", "Flat plan from above"), (false, "3D", "Model you can turn")] {
                if light_button(ui, &[], name, hint, self.map.flat == flat).clicked() {
                    self.map.set_flat(flat);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !edit && light_button(ui, icons::CAM, "List", "Show or hide the camera list", self.map.panel).clicked() {
                    self.map.panel = !self.map.panel;
                }
                let (lines, name) = if edit { (icons::CHECK, "Done") } else { (icons::PEN, "Edit cameras") };
                if light_button(ui, lines, name, if edit { "Finish editing" } else { "Place, move and turn cameras" }, edit).clicked() {
                    self.map.edit = !edit;
                    self.map.placing = None;
                    self.map.undo.clear();
                }
            });
        });
    }

    fn ui_map_tools(&mut self, ui: &mut Ui, free: Rect) {
        let y = free.bottom() - INSET - 48.0;
        let wide = if self.map.flat { 210.0 } else { 372.0 };
        let mut x = free.left() + INSET;
        Self::row(ui, "tools", Rect::from_min_size(Pos2::new(x, y), vec2(wide, 48.0)), |ui| {
            if light_button(ui, icons::ROOF, "Roof", "Show the roof (O)", self.map.roof).clicked() {
                self.map.roof = !self.map.roof;
            }
            if light_button(ui, icons::CONE, "Coverage", "Show what each camera sees", self.map.cover).clicked() {
                self.map.cover = !self.map.cover;
            }
            if !self.map.flat {
                if light_button(ui, icons::ORBIT, "Orbit", "Drag turns the map", !self.map.pan).clicked() {
                    self.map.pan = false;
                }
                if light_button(ui, icons::HAND, "Pan", "Drag moves the map (or hold Shift)", self.map.pan).clicked() {
                    self.map.pan = true;
                }
            }
        });
        x += wide + 8.0;
        // On a small window the zoom buttons go above the tools.
        let (x, y) = if x + 132.0 > free.right() - INSET { (free.left() + INSET, y - 56.0) } else { (x, y) };
        Self::row(ui, "zoom", Rect::from_min_size(Pos2::new(x, y), vec2(132.0, 48.0)), |ui| {
            if light_button(ui, icons::PLUS, "", "Zoom in", false).clicked() {
                self.map.goal.dist *= 0.75;
            }
            if light_button(ui, icons::MINUS, "", "Zoom out", false).clicked() {
                self.map.goal.dist /= 0.75;
            }
            if light_button(ui, icons::FIT, "", "Show the whole store (H)", false).clicked() {
                self.map.fit();
            }
        });
    }

    fn ui_no_map(&mut self, ui: &mut Ui, free: Rect) {
        let r = Rect::from_center_size(free.center(), vec2(380.0_f32.min(free.width() - 32.0), 216.0));
        plate(ui, "nomap", r);
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(r.shrink(20.0)), |ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No store map yet").font(bold(19.0)));
                ui.label(RichText::new("Import a Vigil map file, or drop it on this window. You can also place your cameras on empty ground.").color(MUTED));
                ui.add_space(6.0);
                if ui.add(primary("Import map").min_size(vec2(200.0, 40.0))).clicked() {
                    self.pick_map();
                }
                if ui.add(Button::new("Use empty ground").min_size(vec2(200.0, 36.0))).clicked() {
                    self.map.edit = true;
                }
            });
        });
    }

    /// The camera picture that opens when its pin is clicked.
    fn ui_peek(&mut self, ui: &mut Ui, d: &Device, rect: Rect) {
        let w = PEEK_W;
        let r = Rect::from_min_size(rect.min + vec2(INSET, INSET + 72.0), vec2(w, 9.0 / 16.0 * (w - 16.0) + 114.0));
        plate(ui, "peek", r);
        let (online, status) = self.status_of(d);
        let pic = Rect::from_min_size(r.min + Vec2::splat(8.0), vec2(w - 16.0, (w - 16.0) * 9.0 / 16.0));
        self.camera_picture(ui, d, pic, 13.0);
        let resp = ui.interact(pic, Id::new("peekpic"), Sense::click());
        let mut full = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Open full screen").clicked();
        let y = pic.bottom() + 22.0;
        status_dot(ui.painter(), Pos2::new(r.left() + 18.0, y), online, false);
        let g = fitted(ui.painter(), &d.name, bold(16.0), TEXT, w - 90.0);
        ui.painter().galley(Pos2::new(r.left() + 32.0, y - g.size().y / 2.0), g, TEXT);
        let zone = self.saved.zone(d.id);
        let line = match (online, zone.is_empty()) {
            (false, _) => status,
            (_, true) => "Online".into(),
            _ => zone.to_string(),
        };
        let g = fitted(ui.painter(), &line, FontId::proportional(13.0), if online { MUTED } else { BAD }, w - 48.0);
        ui.painter().galley(Pos2::new(r.left() + 32.0, y + 11.0), g, MUTED);
        let x = Rect::from_min_size(Pos2::new(r.right() - 48.0, y - 20.0), vec2(40.0, 40.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(x), |ui| {
            if light_button(ui, icons::X, "", "Close (Esc)", false).clicked() {
                self.map.sel = None;
            }
        });
        let row = Rect::from_min_max(Pos2::new(r.left() + 8.0, r.bottom() - 50.0), r.max - vec2(8.0, 6.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(row).layout(Layout::left_to_right(Align::Center)), |ui| {
            full |= light_button(ui, icons::FULL, "Full screen", "Full quality", false).clicked();
            if light_button(ui, icons::BACK, "Playback", "Watch the recording, from 5 minutes ago", false).clicked() {
                self.open_playback(d.id, self.now - 300.0);
            }
        });
        if full {
            self.show_in_live(&[d.id]);
            self.tab = Tab::Live;
            self.arrange_wall();
        }
    }

    /// The latest picture of a camera, or why there is none.
    fn camera_picture(&self, ui: &Ui, d: &Device, rect: Rect, text: f32) {
        let p = ui.painter_at(rect);
        let (online, _) = self.status_of(d);
        p.rect_filled(rect, 9.0, VIDEO_BG);
        if let Some(t) = self.live_tex.get(&d.id) {
            let tint = if online { Color32::WHITE } else { Color32::from_gray(70) };
            rounded_picture(&p, rect, CornerRadius::same(9), t.id(), cover_uv(t.size(), rect), tint);
        }
        if !online {
            icon(&p, icons::OFF, rect.center() - vec2(0.0, if text > 0.0 { 10.0 } else { 0.0 }), 20.0, NIGHT_MUTED);
            if text > 0.0 {
                let word = if self.is_waiting(d) { "Connecting…" } else { "Camera disconnected" };
                p.text(rect.center() + vec2(0.0, 14.0), Align2::CENTER_CENTER, word, FontId::proportional(text), NIGHT_TEXT);
            }
        }
    }

    // ------------------------------------------------------------ side panel

    fn ui_camera_list(&mut self, ui: &mut Ui) {
        let cams: Vec<(Device, bool)> = self.saved.devices.iter().filter(|d| d.is_camera()).map(|d| (d.clone(), self.status_of(d).0)).collect();
        let online = cams.iter().filter(|c| c.1).count();
        ui.add(TextEdit::singleline(&mut self.map.query).hint_text("Search camera, channel or zone").desired_width(f32::INFINITY).margin(vec2(12.0, 9.0)));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (show, text) in [(Show::All, format!("All {}", cams.len())), (Show::Online, format!("Online {online}")), (Show::Offline, format!("Offline {}", cams.len() - online))] {
                if light_button(ui, &[], &text, "", self.map.show == show).clicked() {
                    self.map.show = show;
                }
            }
        });
        let q = self.map.query.trim().to_lowercase();
        let found = |d: &Device| {
            let ch = if let DeviceKind::NetCamera { channel, .. } = d.kind { channel.to_string() } else { String::new() };
            q.is_empty() || ch == q || format!("{} {}", d.name, self.saved.zone(d.id)).to_lowercase().contains(&q)
        };
        let rows: Vec<&(Device, bool)> = cams.iter().filter(|(d, on)| found(d) && (self.map.show == Show::All || *on == (self.map.show == Show::Online))).collect();
        let missing = cams.iter().filter(|(d, _)| self.saved.pin(d.id).is_none()).count();
        let foot = if missing > 0 { 52.0 } else { 0.0 };
        let mut pick = None;
        let height = ui.available_height() - foot;
        ScrollArea::vertical().auto_shrink([false, false]).max_height(height).show_rows(ui, 52.0, rows.len(), |ui, range| {
            for (d, online) in &rows[range] {
                if self.ui_list_row(ui, d, *online) {
                    pick = Some(d.id);
                }
            }
        });
        if rows.is_empty() {
            ui.painter().text(ui.max_rect().center(), Align2::CENTER_CENTER, if cams.is_empty() { "No cameras yet" } else { "No camera matches" }, FontId::proportional(14.0), MUTED);
        }
        if missing > 0 {
            let text = format!("Place {missing} more on the map");
            if ui.add(Button::new(RichText::new(text).font(bold(14.0))).min_size(vec2(ui.available_width(), 40.0))).clicked() {
                self.map.edit = true;
                self.map.sel = None;
            }
        }
        if let Some(id) = pick {
            self.select_on_map(Some(id));
        }
    }

    fn ui_list_row(&mut self, ui: &mut Ui, d: &Device, online: bool) -> bool {
        self.cards_seen.insert(d.id);
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &d.name));
        let sel = self.map.sel == Some(d.id);
        if sel || resp.hovered() || resp.has_focus() {
            ui.painter().rect_filled(r.expand2(vec2(4.0, 2.0)), 10.0, if sel { PINK } else { SOFT });
        }
        let pic = Rect::from_min_size(r.min + vec2(0.0, 4.0), vec2(78.0, 44.0));
        self.camera_picture(ui, d, pic, 0.0);
        let left = pic.right() + 12.0;
        let p = ui.painter();
        let g = fitted(p, &d.name, bold(14.0), TEXT, r.right() - left - 4.0);
        p.galley(Pos2::new(left, r.top() + 6.0), g, TEXT);
        status_dot(p, Pos2::new(left + 5.0, r.top() + 37.0), online, false);
        let zone = self.saved.zone(d.id);
        let line = match (self.saved.pin(d.id).is_some(), zone.is_empty()) {
            (false, _) => "Not on the map yet",
            (_, false) => zone,
            _ => if online { "Online" } else { "Offline" },
        };
        let g = fitted(p, line, FontId::proportional(13.0), MUTED, r.right() - left - 18.0);
        p.galley(Pos2::new(left + 15.0, r.top() + 28.0), g, MUTED);
        resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
    }

    fn ui_edit_hint(&mut self, ui: &mut Ui, free: Rect) {
        let name = self.map.placing.and_then(|id| self.device(id)).map(|d| d.name.clone());
        let text = match name {
            Some(n) => format!("Click the map where {n} is mounted"),
            None => "Drag a pin to move it. Drag the round handle to turn it.".into(),
        };
        let color = if self.map.placing.is_some() { ON_ACCENT } else { TEXT };
        let g = fitted(ui.painter(), &text, bold(14.0), color, free.width() - 64.0);
        let r = Rect::from_center_size(Pos2::new(free.center().x, free.top() + INSET + 92.0), g.size() + vec2(28.0, 18.0));
        plate(ui, "hint", r);
        if self.map.placing.is_some() {
            ui.painter().rect_filled(r, 14.0, ACCENT);
        }
        ui.painter().galley(r.min + vec2(14.0, 9.0), g, color);
    }

    fn ui_edit_panel(&mut self, ui: &mut Ui) {
        let sel = self.map.sel.and_then(|id| Some((self.device(id)?.clone(), self.saved.pin(id)?)));
        ui.horizontal(|ui| {
            let title = sel.as_ref().map_or("Edit cameras", |(d, _)| d.name.as_str());
            let g = fitted(ui.painter(), title, bold(18.0), TEXT, ui.available_width() - 60.0);
            ui.label(g);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!self.map.undo.is_empty(), |ui| {
                    if light_button(ui, icons::UNDO, "", "Undo", false).clicked() {
                        self.undo_pin();
                    }
                });
            });
        });
        match sel {
            Some((d, pin)) => {
                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.ui_edit_camera(ui, &d, pin));
            }
            None => self.ui_unplaced(ui),
        }
    }

    fn ui_edit_camera(&mut self, ui: &mut Ui, d: &Device, pin: Pin) {
        ui.label(RichText::new("Turn the camera until Map view matches Real view.").color(MUTED));
        let w = ui.available_width();
        let size = vec2(w, w * 9.0 / 16.0);
        ui.label(RichText::new("Real view").font(bold(13.0)));
        let (r, _) = ui.allocate_exact_size(size, Sense::hover());
        self.camera_picture(ui, d, r, 13.0);
        ui.label(RichText::new("Map view").font(bold(13.0)));
        let (r, _) = ui.allocate_exact_size(size, Sense::hover());
        let eye = Eye::mounted(pin.x, pin.height, pin.z, pin.dir, pin.fov, pin.range);
        let f = Picture { model: self.map.model.clone(), eye, light: light_at(self.hour()), roof: true, marks: Marks::default() };
        ui.painter().add(self.map.draw.paint(r, 1, f));

        let mut new = pin;
        let mut changed = false;
        for (name, value, range, unit) in [
            ("Direction", &mut new.dir, 0.0..=359.0, "°"),
            ("Field of view", &mut new.fov, 40.0..=120.0, "°"),
            ("Coverage", &mut new.range, 4.0..=30.0, " m"),
            ("Mount height", &mut new.height, 2.0..=8.0, " m"),
        ] {
            let digits = if unit == "°" { 0 } else { 1 };
            let r = ui
                .horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(88.0, 26.0), Sense::hover());
                    ui.painter().text(r.left_center(), Align2::LEFT_CENTER, name, FontId::proportional(13.0), TEXT);
                    ui.spacing_mut().slider_width = ui.available_width() - 76.0;
                    ui.add(Slider::new(value, range).suffix(unit).fixed_decimals(digits))
                })
                .inner;
            changed |= r.changed();
        }
        if changed {
            // One undo step per drag, not one per pixel.
            self.set_pin(d.id, Some(new), !self.map.sliding);
            self.map.sliding = true;
        }
        self.map.sliding &= ui.input(|i| i.pointer.any_down());
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.add(Button::new("Other cameras").min_size(vec2(0.0, 36.0))).clicked() {
                self.map.sel = None;
            }
            if ui.add(Button::new(RichText::new("Remove from map").color(BAD)).min_size(vec2(0.0, 36.0))).clicked() {
                self.set_pin(d.id, None, true);
                self.map.sel = None;
            }
        });
    }

    fn ui_unplaced(&mut self, ui: &mut Ui) {
        let all: Vec<Device> = self.saved.devices.iter().filter(|d| d.is_camera()).cloned().collect();
        let left: Vec<&Device> = all.iter().filter(|d| self.saved.pin(d.id).is_none()).collect();
        let text = if left.is_empty() { "Every camera is on the map. Click a pin to change it." } else { "Pick a camera, then click the map where it is mounted." };
        ui.label(RichText::new(text).color(MUTED));
        let height = ui.available_height() - 52.0;
        let mut pick = None;
        ScrollArea::vertical().auto_shrink([false, false]).max_height(height).show_rows(ui, 52.0, left.len(), |ui, range| {
            for d in &left[range] {
                let online = self.status_of(d).0;
                if self.ui_list_row(ui, d, online) {
                    pick = Some(d.id);
                }
            }
        });
        if pick.is_some() {
            self.map.placing = pick;
        }
        let name = if self.map.imported { "Import another map" } else { "Import map" };
        if ui.add(Button::new(RichText::new(name).font(bold(14.0))).min_size(vec2(ui.available_width(), 40.0))).clicked() {
            self.pick_map();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings() {
        assert_eq!(heading(0.0, 1.0), 0.0);
        assert_eq!(heading(1.0, 0.0), 90.0);
        assert_eq!(heading(-1.0, 0.0), 270.0);
        assert_eq!(heading(-0.001, 1.0), 0.0);
    }

    #[test]
    fn labels_give_way() {
        let r = |x: f32| Rect::from_min_size(Pos2::new(x, 0.0), vec2(50.0, 20.0));
        let far = [Pos2::new(0.0, 500.0), Pos2::new(20.0, 500.0), Pos2::new(90.0, 500.0)];
        assert_eq!(free_labels(&[(r(0.0), false), (r(20.0), false), (r(90.0), false)], &far), [true, false, true]);
        // The selected camera keeps its name even in a crowd.
        assert_eq!(free_labels(&[(r(0.0), false), (r(20.0), true)], &far), [true, true]);
        // A label never hides another camera's pin.
        assert_eq!(free_labels(&[(r(0.0), false)], &[Pos2::new(0.0, 500.0), Pos2::new(25.0, 10.0)]), [false]);
    }
}
