//! Live: the camera wall, and one camera shown large.
use super::look::*;
use super::*;
use egui::Key;

pub(super) const NO_ZOOM: (f32, Vec2) = (1.0, Vec2::splat(0.5));
const ROTATE_SECS: f64 = 10.0;
const GAP: f32 = 8.0;

/// What the wall shows.
#[derive(Default)]
pub(super) struct Wall {
    /// Only this zone; empty = all.
    pub(super) zone: String,
    /// Only these cameras (picked elsewhere in the app or by a command).
    pub(super) only: Option<Vec<u32>>,
    pub(super) page: usize,
    pages: usize,
    rotate: bool,
    turned: f64,
}

impl Wall {
    pub(super) fn clock_went_back(&mut self, by: f64) {
        self.turned -= by;
    }
}

/// The next camera in the list, wrapping around at both ends.
fn step(list: &[u32], from: u32, by: isize) -> Option<u32> {
    let n = list.len() as isize;
    let at = list.iter().position(|id| *id == from)? as isize;
    Some(list[(at + by).rem_euclid(n) as usize])
}

impl App {
    pub(super) fn open_viewer(&mut self, id: u32) {
        if self.viewer != Some(id) {
            self.end_recording_of_viewer();
        }
        self.viewer = Some(id);
        self.zoom = NO_ZOOM;
        self.last_render = 0.0;
        self.arrange_wall();
    }

    pub(super) fn close_viewer(&mut self) {
        self.end_recording_of_viewer();
        self.viewer = None;
        self.zoom = NO_ZOOM;
        self.wall.turned = self.now;
        self.arrange_wall();
    }

    /// Recording is started and stopped on the large view, so it ends with it.
    fn end_recording_of_viewer(&mut self) {
        if self.recording.is_some() {
            self.stop_recording();
        }
    }

    /// The cameras the wall goes through, after the zone filter.
    fn wall_cameras(&self) -> Vec<u32> {
        let ids = self.camera_ids();
        match &self.wall.only {
            Some(only) => only.iter().copied().filter(|id| ids.contains(id)).collect(),
            None => ids.into_iter().filter(|id| self.wall.zone.is_empty() || self.saved.zone(*id) == self.wall.zone).collect(),
        }
    }

    /// Works out which cameras are on screen; only those stream video.
    pub(super) fn arrange_wall(&mut self) {
        if self.viewer.is_some_and(|id| self.device(id).is_none()) {
            self.viewer = None;
        }
        if !self.wall.zone.is_empty() && !self.saved.zones().contains(&self.wall.zone) {
            self.wall.zone.clear();
        }
        let list = self.wall_cameras();
        self.wall.pages = list.len().div_ceil(self.layout).max(1);
        if self.tab != Tab::Live || self.viewer.is_some() || !self.wall.rotate {
            self.wall.turned = self.now;
        } else if self.now - self.wall.turned >= ROTATE_SECS {
            self.wall.turned = self.now;
            self.wall.page = (self.wall.page + 1) % self.wall.pages;
        }
        self.wall.page = self.wall.page.min(self.wall.pages - 1);
        let shown: Vec<u32> = match self.viewer {
            Some(id) => vec![id],
            None => list.into_iter().skip(self.wall.page * self.layout).take(self.layout).collect(),
        };
        self.windows = (0..MAX_LIVE_WINDOWS).map(|i| shown.get(i).copied()).collect();
    }

    pub(super) fn ui_live(&mut self, ui: &mut Ui) {
        match self.viewer.and_then(|id| self.device(id)).cloned() {
            Some(d) => self.ui_viewer(ui, &d),
            None => self.ui_wall(ui),
        }
    }

    // ------------------------------------------------------------ the wall

    fn ui_wall(&mut self, ui: &mut Ui) {
        let list = self.wall_cameras();
        let online = list.iter().filter_map(|id| self.device(*id)).filter(|d| self.status_of(d).0).count();
        ui.horizontal_wrapped(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new("Live").font(bold(22.0)).color(NIGHT_TEXT));
                let sub = format!("{online} of {} cameras online · Click a view for full quality", list.len());
                ui.label(RichText::new(sub).size(14.0).color(NIGHT_MUTED));
            });
            ui.add_space(2.0);
            if self.wall.only.is_some() {
                if chip(ui, &format!("{} chosen cameras  ×", list.len()), true).on_hover_text("Show all cameras").clicked() {
                    self.wall.only = None;
                    self.wall.page = 0;
                }
            } else {
                let zones = self.saved.zones();
                if !zones.is_empty() {
                    let all = std::iter::once((String::new(), "All zones".to_string())).chain(zones.into_iter().map(|z| (z.clone(), z)));
                    for (zone, label) in all {
                        if chip(ui, &label, self.wall.zone == zone).clicked() {
                            self.wall.zone = zone;
                            self.wall.page = 0;
                        }
                    }
                }
            }
            let items = LAYOUTS.map(|n| (n, n.to_string(), format!("{n} views per page")));
            let items: Vec<(usize, &str, &str)> = items.iter().map(|(n, t, h)| (*n, t.as_str(), h.as_str())).collect();
            if let Some(n) = segments(ui, self.layout, &items) {
                // Stay near the camera that was first on the page.
                self.wall.page = self.wall.page * self.layout / n;
                self.layout = n;
                self.saved.settings.wall_per_page = n;
                self.dirty = true;
            }
        });
        self.arrange_wall();
        ui.add_space(4.0);

        let area = ui.available_rect_before_wrap();
        let shown: Vec<Device> = self.windows.iter().flatten().filter_map(|id| self.device(*id)).cloned().collect();
        if shown.is_empty() {
            self.ui_no_cameras(ui, area);
            return;
        }
        let pager = if self.wall.pages > 1 { 52.0 } else { 0.0 };
        let grid = Rect::from_min_max(area.min, area.max - vec2(0.0, pager));
        let (rows, cols) = wall_grid(self.layout, shown.len(), self.wall.pages);
        let cell = vec2((grid.width() - GAP * (cols - 1) as f32) / cols as f32, (grid.height() - GAP * (rows - 1) as f32) / rows as f32);
        for (k, d) in shown.iter().enumerate() {
            let at = vec2((k % cols) as f32 * (cell.x + GAP), (k / cols) as f32 * (cell.y + GAP));
            self.ui_tile(ui, d, Rect::from_min_size(grid.min + at, cell));
        }
        if pager > 0.0 {
            let bar = Rect::from_min_max(Pos2::new(area.left(), area.bottom() - 40.0), area.max);
            self.ui_pager(ui, bar);
        }
        ui.allocate_rect(area, Sense::hover());
    }

    fn ui_no_cameras(&mut self, ui: &mut Ui, area: Rect) {
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(area), |ui| {
            ui.add_space(area.height() * 0.35);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No cameras to show").font(bold(18.0)).color(NIGHT_TEXT));
                ui.label(RichText::new("Add the recorder once and all of its cameras appear here.").color(NIGHT_MUTED));
                if ui.add(primary("Add cameras")).clicked() {
                    self.add = Some(AddForm::new());
                }
            });
        });
    }

    fn ui_tile(&mut self, ui: &mut Ui, d: &Device, rect: Rect) {
        const R: CornerRadius = CornerRadius::same(10);
        let resp = ui.interact(rect, Id::new(("tile", d.id)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Open {}", d.name)));
        let p = ui.painter_at(rect.expand(3.0));
        p.rect_filled(rect, R, VIDEO_BG);
        let (online, status) = self.status_of(d);
        let waiting = self.is_waiting(d);
        if let Some(t) = self.live_tex.get(&d.id) {
            // A picture from a lost camera is dimmed, so nobody takes it for live.
            let tint = if online { Color32::WHITE } else { Color32::from_gray(70) };
            rounded_picture(&p, rect, R, t.id(), cover_uv(t.size(), rect), tint);
        }
        if !online {
            let (title, detail) = if waiting { ("Connecting…", String::new()) } else { ("Camera disconnected", status) };
            let mid = rect.center() - vec2(0.0, 10.0);
            if !waiting {
                icon(&p, icons::OFF, mid - vec2(0.0, 24.0), 24.0, NIGHT_MUTED);
            }
            p.text(mid, Align2::CENTER_CENTER, title, bold(15.0), NIGHT_TEXT);
            if rect.height() > 130.0 && !detail.is_empty() {
                let g = fitted(&p, &detail, FontId::proportional(13.0), NIGHT_MUTED, rect.width() - 24.0);
                p.galley(mid + vec2(-g.size().x / 2.0, 12.0), g, NIGHT_MUTED);
            }
        }
        let foot = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 56.0_f32.min(rect.height())), rect.max);
        rounded_picture(&p, foot, CornerRadius { nw: 0, ne: 0, sw: 10, se: 10 }, self.shade.id(), full_uv(), Color32::WHITE);
        let y = rect.bottom() - 20.0;
        status_dot(&p, Pos2::new(rect.left() + 15.0, y), online, true);
        let mut right = rect.right() - 12.0;
        if let DeviceKind::NetCamera { channel, .. } = &d.kind {
            let r = p.text(Pos2::new(right, y), Align2::RIGHT_CENTER, channel.to_string(), FontId::proportional(13.0), Color32::from_gray(226));
            right = r.left() - 8.0;
        }
        let g = fitted(&p, &d.name, bold(14.0), Color32::WHITE, right - rect.left() - 27.0);
        p.galley(Pos2::new(rect.left() + 27.0, y - g.size().y / 2.0), g, Color32::WHITE);
        if resp.hovered() || resp.has_focus() {
            p.rect_stroke(rect, R, Stroke::new(2.0_f32, Color32::from_white_alpha(120)), StrokeKind::Inside);
        }
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.open_viewer(d.id);
        }
    }

    fn ui_pager(&mut self, ui: &mut Ui, bar: Rect) {
        const ROTATE: &str = "Rotate pages every 10 s";
        let n = self.wall.pages;
        let text = ui.painter().layout_no_wrap(ROTATE.into(), FontId::proportional(14.0), NIGHT_MUTED).size().x;
        let width = n as f32 * 46.0 + 12.0 + text + 54.0;
        let row = Rect::from_center_size(bar.center(), vec2(width.min(bar.width()), 40.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(row).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for i in 0..n {
                let on = i == self.wall.page;
                let (r, resp) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::click());
                let fill = if on { ACCENT } else if resp.hovered() { NIGHT_HOVER } else { NIGHT_CARD };
                ui.painter().rect_filled(r, 10.0, fill);
                ui.painter().text(r.center(), Align2::CENTER_CENTER, (i + 1).to_string(), bold(14.0), if on { ON_ACCENT } else { NIGHT_TEXT });
                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, format!("Page {}", i + 1)));
                if resp.clicked() {
                    self.wall.page = i;
                    self.wall.turned = self.now;
                }
            }
            ui.add_space(12.0);
            switch(ui, ROTATE, &mut self.wall.rotate, NIGHT_MUTED);
        });
    }

    // ------------------------------------------------------------ one camera

    /// Not heard from yet, as opposed to lost.
    pub(super) fn is_waiting(&self, d: &Device) -> bool {
        matches!(d.kind, DeviceKind::NetCamera { .. }) && self.netcams.get(&d.id).is_none_or(|n| n.status.is_none())
    }

    fn ui_viewer(&mut self, ui: &mut Ui, d: &Device) {
        let mut list = self.wall_cameras();
        if !list.contains(&d.id) {
            list = self.camera_ids();
        }
        let mut go: Option<u32> = None;
        let mut close = false;
        let (online, status) = self.status_of(d);
        let is_net = matches!(d.kind, DeviceKind::NetCamera { .. });
        let has_picture = online && self.live_img.contains_key(&d.id);
        let recording = self.recording.as_ref().map(|r| (self.now - r.started) as i64);

        ui.horizontal(|ui| {
            ui.set_height(48.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close |= dark_button(ui, icons::X, "", "Back to all cameras (Esc)", true, false).clicked();
                if self.saved.pin(d.id).is_some() && dark_button(ui, icons::PIN, "", "Show on the map", true, false).clicked() {
                    self.close_viewer();
                    self.show_on_map(d.id);
                }
                if dark_button(ui, icons::BACK, "Playback", "Watch the recording, from 5 minutes ago", true, false).clicked() {
                    self.close_viewer();
                    self.open_playback(d.id, self.now - 300.0);
                }
                let label = recording.map_or("Record".into(), |s| format!("Stop {:02}:{:02}", s / 60, s % 60));
                if dark_button(ui, icons::REC, &label, "Save a short clip to this computer, up to 1 minute", has_picture || recording.is_some(), recording.is_some()).clicked() {
                    if recording.is_some() {
                        self.stop_recording();
                    } else {
                        self.start_recording(d.id);
                    }
                }
                if dark_button(ui, icons::SHOT, "Capture", "Save this picture to this computer", has_picture, false).clicked() {
                    if let Some(img) = self.live_img.get(&d.id).cloned() {
                        self.save_png(img, "cap", self.now);
                    }
                }
                if let Some(hd) = segments(ui, self.hd, &[(true, "High quality", "Full stream from the camera"), (false, "Data saver", "Small stream, for slow connections")]) {
                    self.hd = hd;
                    self.last_render = 0.0;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let name = fitted(ui.painter(), &d.name, bold(22.0), NIGHT_TEXT, ui.available_width());
                        ui.label(name);
                        let zone = self.saved.zone(d.id);
                        let place = if zone.is_empty() { d.type_label() } else { zone };
                        ui.label(RichText::new(place).size(14.0).color(NIGHT_MUTED));
                    });
                });
            });
        });
        ui.add_space(4.0);

        let area = ui.available_rect_before_wrap();
        let foot = Rect::from_min_max(Pos2::new(area.left(), area.bottom() - 34.0), area.max);
        let stage = Rect::from_min_max(area.min, Pos2::new(area.right(), foot.top() - 8.0));
        let side = 54.0;
        for (lines, by, hint, x) in [(icons::LEFT, -1, "Previous camera", stage.left()), (icons::RIGHT, 1, "Next camera", stage.right() - 44.0)] {
            let r = Rect::from_min_size(Pos2::new(x, stage.center().y - 22.0), vec2(44.0, 44.0));
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(r), |ui| {
                if dark_button(ui, lines, "", hint, list.len() > 1, false).clicked() {
                    go = step(&list, d.id, by);
                }
            });
        }
        let room = stage.shrink2(vec2(side, 0.0));
        let aspect = self.live_tex.get(&d.id).map_or(16.0 / 9.0, |t| t.size()[0] as f32 / t.size()[1].max(1) as f32);
        let size = if room.width() / room.height() > aspect { vec2(room.height() * aspect, room.height()) } else { vec2(room.width(), room.width() / aspect) };
        let rect = Rect::from_center_size(room.center(), size);
        self.ui_large_picture(ui, d, rect, online, &status);

        // Foot: the clock, what kind of picture this is, and the zoom.
        let p = ui.painter();
        status_dot(p, Pos2::new(foot.left() + 8.0, foot.center().y), online, true);
        let clock = fmt_time(self.now as i64, "%H:%M:%S");
        let word = if online { "Live" } else if self.is_waiting(d) { "Connecting" } else { "Offline" };
        let r = p.text(foot.left_center() + vec2(22.0, 0.0), Align2::LEFT_CENTER, format!("{word}  {clock}"), bold(17.0), Color32::WHITE);
        if online && is_net && !self.netcams.get(&d.id).is_some_and(|n| n.moving) {
            let why = if crate::video::ffmpeg_path().is_none() { "One picture per second: ffmpeg was not found" } else { "One picture per second while the video connects" };
            p.text(Pos2::new(r.right() + 16.0, foot.center().y), Align2::LEFT_CENTER, why, FontId::proportional(14.0), NIGHT_MUTED);
        }
        let hint = if self.zoom.0 > 1.0 { format!("Zoom {:.1}× · double-click to reset", self.zoom.0) } else { "Scroll to zoom · arrow keys change camera".into() };
        p.text(foot.right_center(), Align2::RIGHT_CENTER, hint, FontId::proportional(14.0), NIGHT_MUTED);
        ui.allocate_rect(area, Sense::hover());

        if self.add.is_none() && self.dev_form.is_none() && !ui.ctx().wants_keyboard_input() {
            ui.input(|i| {
                close |= i.key_pressed(Key::Escape);
                if i.key_pressed(Key::ArrowLeft) {
                    go = step(&list, d.id, -1);
                }
                if i.key_pressed(Key::ArrowRight) {
                    go = step(&list, d.id, 1);
                }
            });
        }
        if close {
            // Come back to the page this camera is on.
            if let Some(i) = self.wall_cameras().iter().position(|id| *id == d.id) {
                self.wall.page = i / self.layout;
            }
            self.close_viewer();
        } else if let Some(id) = go.filter(|id| *id != d.id) {
            self.open_viewer(id);
        }
    }

    fn ui_large_picture(&mut self, ui: &mut Ui, d: &Device, rect: Rect, online: bool, status: &str) {
        let resp = ui.interact(rect, Id::new("viewer"), Sense::click_and_drag());
        let (z, c) = self.zoom;
        let half = 0.5 / z;
        let uv = Rect::from_center_size(Pos2::new(c.x, c.y), Vec2::splat(half * 2.0));
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 10.0, VIDEO_BG);
        if let Some(t) = self.live_tex.get(&d.id) {
            let tint = if online { Color32::WHITE } else { Color32::from_gray(70) };
            rounded_picture(&p, rect, CornerRadius::same(10), t.id(), uv, tint);
        }
        if self.is_waiting(d) {
            p.text(rect.center(), Align2::CENTER_CENTER, "Connecting…", bold(18.0), NIGHT_TEXT);
        } else if !online {
            let mid = rect.center() - vec2(0.0, 24.0);
            icon(&p, icons::OFF, mid - vec2(0.0, 30.0), 32.0, NIGHT_MUTED);
            p.text(mid, Align2::CENTER_CENTER, "Camera disconnected", bold(18.0), NIGHT_TEXT);
            let g = fitted(&p, status, FontId::proportional(14.0), NIGHT_MUTED, rect.width() - 40.0);
            p.galley(mid + vec2(-g.size().x / 2.0, 16.0), g, NIGHT_MUTED);
            let host = match &d.kind {
                DeviceKind::NetCamera { host, .. } if host.starts_with("https://") => host.clone(),
                _ => String::new(),
            };
            let print = netcam::offered(&crate::video::bare_host(&host));
            let r = Rect::from_center_size(mid + vec2(0.0, 72.0), vec2(if print.is_some() { 420.0 } else { 230.0 }, 44.0));
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(r).layout(Layout::left_to_right(Align::Center)), |ui| {
                if let Some(print) = &print {
                    let hint = format!("Do this only on the shop's own network. SHA-256 fingerprint {}…", short_print(print));
                    if dark_button(ui, icons::LOCK, "Trust this recorder", &hint, true, false).clicked() {
                        self.trust_recorder(&host);
                    }
                }
                if dark_button(ui, icons::ROT, "Try again", "", true, false).clicked() {
                    netcam::try_sign_in_again();
                    // A new connection starts in the next frame.
                    if let Some(n) = self.netcams.remove(&d.id) {
                        n.stop.store(true, Ordering::Relaxed);
                    }
                }
                if dark_button(ui, icons::PEN, "Settings", "Address, user name and password", true, false).clicked() {
                    self.open_dev_form(d.id);
                }
            });
        }

        if resp.hovered() {
            let scroll = ui.input(|i| i.raw_scroll_delta.y);
            if scroll != 0.0 {
                let nz = (z * (1.0 + scroll * 0.004)).clamp(1.0, 8.0);
                let mut nc = c;
                if let Some(pos) = resp.hover_pos() {
                    let f = (pos - rect.min) / rect.size();
                    let target = vec2(c.x - half + f.x * 2.0 * half, c.y - half + f.y * 2.0 * half);
                    nc = target + (c - target) * (z / nz);
                }
                let h = 0.5 / nz;
                self.zoom = (nz, vec2(nc.x.clamp(h, 1.0 - h), nc.y.clamp(h, 1.0 - h)));
            }
        }
        if resp.dragged() && z > 1.0 {
            let m = resp.drag_delta() / rect.size() * (2.0 * half);
            self.zoom = (z, vec2((c.x - m.x).clamp(half, 1.0 - half), (c.y - m.y).clamp(half, 1.0 - half)));
        }
        if resp.double_clicked() {
            self.zoom = NO_ZOOM;
        }
        if d.ptz() {
            self.ui_ptz_pad(ui, rect, d.id);
        }
    }

    fn ui_ptz_pad(&mut self, ui: &mut Ui, rect: Rect, id: u32) {
        let center = rect.right_bottom() + vec2(-72.0, -72.0);
        let p = ui.painter_at(rect);
        p.circle_filled(center, 56.0, Color32::from_black_alpha(140));
        let dirs = [(vec2(0.0, -1.0), "Up"), (vec2(0.0, 1.0), "Down"), (vec2(-1.0, 0.0), "Left"), (vec2(1.0, 0.0), "Right")];
        for (i, (dir, name)) in dirs.iter().enumerate() {
            let br = Rect::from_center_size(center + *dir * 36.0, vec2(30.0, 30.0));
            let r = ui.interact(br, Id::new(("ptz", i)), Sense::click_and_drag());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, *name));
            p.circle_filled(br.center(), 15.0, if r.hovered() { Color32::from_white_alpha(80) } else { Color32::from_white_alpha(30) });
            let side = vec2(-dir.y, dir.x) * 5.0;
            let tip = br.center() + *dir * 5.0;
            p.add(egui::Shape::convex_polygon(vec![tip, tip - *dir * 9.0 + side, tip - *dir * 9.0 - side], Color32::WHITE, Stroke::NONE));
            if r.is_pointer_button_down_on() {
                let by = 0.25 * ui.input(|i| i.stable_dt).min(0.1);
                let e = self.pan.entry(id).or_insert((0.0, 0.0));
                e.0 = (e.0 + dir.x * by).clamp(-0.45, 0.45);
                e.1 = (e.1 + dir.y * by).clamp(-0.15, 0.15);
                self.last_render = 0.0;
            }
        }
        let cr = Rect::from_center_size(center, vec2(30.0, 30.0));
        let r = ui.interact(cr, Id::new("ptz_home"), Sense::click());
        p.circle_filled(cr.center(), 13.0, Color32::from_white_alpha(if r.hovered() { 90 } else { 50 }));
        p.circle_stroke(cr.center(), 5.0, Stroke::new(1.5_f32, Color32::WHITE));
        if r.on_hover_text("Back to home position").clicked() {
            self.pan.insert(id, (0.0, 0.0));
            self.last_render = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previous_and_next_wrap_around() {
        assert_eq!(step(&[3, 5, 9], 9, 1), Some(3));
        assert_eq!(step(&[3, 5, 9], 3, -1), Some(9));
        assert_eq!(step(&[3, 5, 9], 4, 1), None);
        assert_eq!(step(&[3], 3, 1), Some(3));
    }
}
