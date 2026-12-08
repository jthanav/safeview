//! Live View: window divisions, capture, record, PTZ and digital zoom.
use super::*;

impl App {
    pub(super) fn ui_live_side(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("live_side")
            .exact_width(230.0)
            .resizable(false)
            .frame(Frame::default().fill(CARD).inner_margin(12.0).stroke(Stroke::new(1.0_f32, LINE)))
            .show(ctx, |ui| {
                ui.label(RichText::new("Cameras").size(16.0).strong().color(TEXT));
                ui.label(RichText::new("Select a window, then a camera.").size(12.0).color(MUTED));
                ui.add_space(4.0);
                let cams: Vec<Device> = self.saved.devices.iter().filter(|d| d.is_camera()).cloned().collect();
                if cams.is_empty() {
                    ui.label(RichText::new("No devices.").color(MUTED));
                }
                ScrollArea::vertical().max_height((ui.available_height() - 90.0).max(60.0)).show(ui, |ui| {
                    for d in &cams {
                        let showing = self.windows.iter().take(self.layout).any(|w| *w == Some(d.id));
                        let (online, _) = self.status_of(d);
                        let label = format!("{}  {}", if online { "●" } else { "○" }, d.name);
                        let resp = ui.add_sized([ui.available_width(), 30.0], egui::SelectableLabel::new(showing, label));
                        if resp.clicked() {
                            let w = self.sel_win.min(self.layout - 1);
                            self.windows[w] = Some(d.id);
                            self.zoom[w] = (1.0, vec2(0.5, 0.5));
                            if let Some(next) = (0..self.layout).find(|i| self.windows[*i].is_none()) {
                                self.sel_win = next;
                            }
                        }
                    }
                });
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    if ui.add_sized([ui.available_width(), 28.0], Button::new("Stop all")).clicked() {
                        if self.recording.is_some() {
                            self.stop_recording();
                        }
                        self.windows = vec![None; MAX_LIVE_WINDOWS];
                        self.full_win = None;
                    }
                    if ui.add_sized([ui.available_width(), 28.0], primary("Show all cameras")).clicked() {
                        let ids = self.camera_ids();
                        self.show_in_live(&ids);
                    }
                });
            });
    }

    pub(super) fn ui_live(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Live View").size(22.0).strong().color(TEXT));
            ui.add_space(12.0);
            ui.label(RichText::new("Windows").color(MUTED));
            for l in LAYOUTS {
                if ui.selectable_label(self.layout == l && self.full_win.is_none(), format!(" {l} ")).on_hover_text("Set Window Divisions").clicked() {
                    self.layout = l;
                    self.full_win = None;
                    self.sel_win = self.sel_win.min(l - 1);
                }
            }
            ui.separator();
            ui.label(RichText::new("Quality").color(MUTED));
            if ui.selectable_label(self.hd, "HD").clicked() {
                self.hd = true;
                self.last_render = 0.0;
            }
            if ui.selectable_label(!self.hd, "Basic").clicked() {
                self.hd = false;
                self.last_render = 0.0;
            }
        });
        let sel_dev = self.windows[self.sel_win].and_then(|id| self.device(id)).cloned();
        ui.horizontal(|ui| {
            let has = sel_dev.as_ref().map_or(false, |d| self.live_img.contains_key(&d.id));
            if ui.add_enabled(has, Button::new("📷 Capture")).clicked() {
                if let Some(img) = sel_dev.as_ref().and_then(|d| self.live_img.get(&d.id)).cloned() {
                    self.save_png(&img, "cap");
                }
            }
            let rec_label = match &self.recording {
                Some(r) => {
                    let s = (self.now - r.started) as i64;
                    format!("⏹ Stop recording {:02}:{:02}", s / 60, s % 60)
                }
                None => "⏺ Record".into(),
            };
            let recording = self.recording.is_some();
            let rec_btn = Button::new(RichText::new(rec_label).color(if recording { Color32::WHITE } else { TEXT })).fill(if recording { ACCENT } else { Color32::from_gray(238) });
            if ui.add_enabled(has || recording, rec_btn).clicked() {
                if recording {
                    self.stop_recording();
                } else if let Some(d) = &sel_dev {
                    self.recording = Some(Recording { device_id: d.id, frames: Vec::new(), started: self.now, last: 0.0 });
                }
            }
            let ptz_ok = sel_dev.as_ref().map_or(false, |d| d.ptz());
            if ui.add_enabled(ptz_ok, egui::SelectableLabel::new(self.show_ptz && ptz_ok, "🕹 PTZ")).on_disabled_hover_text("This camera does not support PTZ.").clicked() {
                self.show_ptz = !self.show_ptz;
            }
            let z = self.zoom[self.sel_win].0;
            if ui.add_enabled(z > 1.0, Button::new(format!("🔍 Digital Zoom {z:.1}× · Reset"))).clicked() {
                self.zoom[self.sel_win] = (1.0, vec2(0.5, 0.5));
            }
            if ui.add_enabled(sel_dev.as_ref().map_or(false, |d| d.is_demo()), Button::new("⏪ Playback")).clicked() {
                if let Some(d) = &sel_dev {
                    self.open_playback(d.id, self.now - 300.0);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new("Double-click a window for full view · scroll to zoom").size(12.0).color(MUTED));
            });
        });

        let avail = ui.available_rect_before_wrap();
        let (count, (rows, cols)) = match self.full_win {
            Some(_) => (1, (1, 1)),
            None => (self.layout, grid_dims(self.layout)),
        };
        let gap = 3.0;
        let cell_w = ((avail.width() - gap * (cols as f32 - 1.0)) / cols as f32)
            .min(((avail.height() - gap * (rows as f32 - 1.0)) / rows as f32) * 16.0 / 9.0)
            .max(40.0);
        let cell = vec2(cell_w, cell_w * 9.0 / 16.0);
        let total = vec2(cell.x * cols as f32 + gap * (cols as f32 - 1.0), cell.y * rows as f32 + gap * (rows as f32 - 1.0));
        let origin = Pos2::new(avail.center().x - total.x / 2.0, avail.top());
        for k in 0..count {
            let w = self.full_win.unwrap_or(k);
            let (r, c) = (k / cols, k % cols);
            let rect = Rect::from_min_size(origin + vec2(c as f32 * (cell.x + gap), r as f32 * (cell.y + gap)), cell);
            self.ui_live_window(ui, w, rect);
        }
        ui.allocate_rect(avail, Sense::hover());
    }

    fn ui_live_window(&mut self, ui: &mut Ui, w: usize, rect: Rect) {
        let resp = ui.interact(rect, Id::new(("livewin", w)), Sense::click_and_drag());
        let dev = self.windows[w].and_then(|id| self.device(id)).cloned();
        let (z, c) = self.zoom[w];
        let half = 0.5 / z;
        let uv = Rect::from_center_size(Pos2::new(c.x, c.y), vec2(half * 2.0, half * 2.0));
        let tex = dev.as_ref().and_then(|d| self.live_tex.get(&d.id)).cloned();
        let status = dev.as_ref().map(|d| self.status_of(d));
        let empty = match (&dev, &status) {
            (None, _) => "+  Select a camera and click for live view.".to_string(),
            (Some(_), Some((false, s))) => s.clone(),
            _ => "Loading…".into(),
        };
        self.paint_video(ui, rect, tex.as_ref(), uv, &empty);
        let p = ui.painter_at(rect);
        if let Some(d) = &dev {
            if tex.is_some() {
                p.text(rect.left_top() + vec2(8.0, 6.0), Align2::LEFT_TOP, fmt_time(self.now as i64, "%Y-%m-%d %H:%M:%S"), FontId::monospace(11.0), Color32::from_white_alpha(230));
            }
            p.text(rect.left_bottom() + vec2(8.0, -6.0), Align2::LEFT_BOTTOM, &d.name, FontId::proportional(12.0), Color32::from_white_alpha(230));
            if !self.hd && d.is_demo() {
                p.text(rect.right_top() + vec2(-8.0, 6.0), Align2::RIGHT_TOP, "Basic", FontId::proportional(11.0), Color32::from_white_alpha(200));
            }
            if z > 1.0 {
                p.text(rect.right_bottom() + vec2(-8.0, -6.0), Align2::RIGHT_BOTTOM, format!("{z:.1}×"), FontId::proportional(11.0), Color32::WHITE);
            }
            if self.recording.as_ref().map_or(false, |r| r.device_id == d.id) && self.now.fract() < 0.6 {
                p.circle_filled(rect.right_top() + vec2(-48.0, 26.0), 5.0, ACCENT);
                p.text(rect.right_top() + vec2(-38.0, 26.0), Align2::LEFT_CENTER, "REC", FontId::proportional(11.0), Color32::WHITE);
            }
        }
        let selected = w == self.sel_win;
        p.rect_stroke(rect, 0.0, Stroke::new(if selected { 2.0_f32 } else { 1.0 }, if selected { ACCENT } else { Color32::from_gray(60) }), StrokeKind::Inside);

        if resp.clicked() {
            self.sel_win = w;
        }
        if resp.double_clicked() {
            self.full_win = if self.full_win.is_some() { None } else { Some(w) };
            self.sel_win = w;
        }
        if resp.hovered() && dev.is_some() {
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
                self.zoom[w] = (nz, vec2(nc.x.clamp(h, 1.0 - h), nc.y.clamp(h, 1.0 - h)));
            }
        }
        if resp.dragged() && z > 1.0 {
            let d = resp.drag_delta() / rect.size() * (2.0 * half);
            self.zoom[w] = (z, vec2((c.x - d.x).clamp(half, 1.0 - half), (c.y - d.y).clamp(half, 1.0 - half)));
        }
        resp.context_menu(|ui| {
            if ui.button("Full view").clicked() {
                self.full_win = Some(w);
                ui.close_menu();
            }
            if ui.button("Close window").clicked() {
                self.windows[w] = None;
                ui.close_menu();
            }
        });

        if selected && self.show_ptz {
            if let Some(d) = dev.filter(|d| d.ptz()) {
                self.ui_ptz_pad(ui, rect, d.id);
            }
        }
    }

    fn ui_ptz_pad(&mut self, ui: &mut Ui, rect: Rect, id: u32) {
        let center = rect.right_bottom() + vec2(-72.0, -72.0);
        let p = ui.painter_at(rect);
        p.circle_filled(center, 56.0, Color32::from_black_alpha(140));
        let dirs = [("▲", vec2(0.0, -36.0), (0.0, -1.0)), ("▼", vec2(0.0, 36.0), (0.0, 1.0)), ("◀", vec2(-36.0, 0.0), (-1.0, 0.0)), ("▶", vec2(36.0, 0.0), (1.0, 0.0))];
        for (i, (label, off, (dx, dy))) in dirs.iter().enumerate() {
            let br = Rect::from_center_size(center + *off, vec2(30.0, 30.0));
            let r = ui.interact(br, Id::new(("ptz", i)), Sense::click_and_drag());
            p.circle_filled(br.center(), 15.0, if r.hovered() { Color32::from_white_alpha(80) } else { Color32::from_white_alpha(30) });
            p.text(br.center(), Align2::CENTER_CENTER, *label, FontId::proportional(14.0), Color32::WHITE);
            if r.is_pointer_button_down_on() {
                let step = 0.25 * ui.input(|i| i.stable_dt).min(0.1);
                let e = self.pan.entry(id).or_insert((0.0, 0.0));
                e.0 = (e.0 + dx * step).clamp(-0.45, 0.45);
                e.1 = (e.1 + dy * step).clamp(-0.15, 0.15);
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
