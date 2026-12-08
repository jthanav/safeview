//! Messages: the event list, filters and message details.
use super::*;

impl App {
    fn filtered_msgs(&self) -> Vec<Msg> {
        self.msgs
            .iter()
            .filter(|m| !self.msg_unread_only || !m.read)
            .filter(|m| self.msg_device.map_or(true, |d| m.device_id == d))
            .filter(|m| self.msg_kind.map_or(true, |k| m.kind == k))
            .cloned()
            .collect()
    }

    fn mark_read(&mut self, id: &str) {
        if let Some(m) = self.msgs.iter_mut().find(|m| m.id == id) {
            if !m.read {
                m.read = true;
                self.saved.read.insert(id.to_string());
                self.dirty = true;
            }
        }
    }

    /// The camera's picture a moment into the event.
    fn event_image(&self, m: &Msg, size: [usize; 2]) -> Option<ColorImage> {
        let d = self.device(m.device_id)?;
        if !d.is_demo() || !m.kind.is_camera_event() {
            return None;
        }
        let day = m.at.div_euclid(86400);
        let plan = day_plan(d.seed(), d.scene(), day);
        let dur = plan.events.iter().find(|e| day * 86400 + e.start == m.at).map_or(20, |e| e.dur);
        let t = m.at as f64 + dur as f64 * 0.45;
        Some(scene::render(&scene::SceneParams { scene: d.scene(), seed: d.seed(), lsec: t, pan: 0.0, tilt: 0.0 }, size[0], size[1]))
    }

    pub(super) fn ui_messages_detail(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("msg_detail")
            .exact_width(420.0)
            .resizable(false)
            .frame(Frame::default().fill(CARD).inner_margin(16.0).stroke(Stroke::new(1.0_f32, LINE)))
            .show(ctx, |ui| {
                let Some(m) = self.sel_msg.as_ref().and_then(|id| self.msgs.iter().find(|m| &m.id == id)).cloned() else {
                    ui.add_space(60.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new("Select a message to see its details.").color(MUTED)));
                    return;
                };
                ui.label(RichText::new("Message Details").size(18.0).strong().color(TEXT));
                ui.add_space(6.0);
                if self.detail_tex.as_ref().map_or(true, |(id, _)| id != &m.id) {
                    self.detail_tex = self.event_image(&m, HD_SIZE).map(|img| (m.id.clone(), ctx.load_texture("detail", img, TextureOptions::LINEAR)));
                }
                let w = ui.available_width();
                let (rect, _) = ui.allocate_exact_size(vec2(w, w * 9.0 / 16.0), Sense::hover());
                let tex = self.detail_tex.as_ref().filter(|(id, _)| id == &m.id).map(|(_, t)| t.clone());
                self.paint_video(ui, rect, tex.as_ref(), full_uv(), "No picture for this message.");
                if tex.is_some() {
                    ui.painter().text(rect.left_top() + vec2(8.0, 6.0), Align2::LEFT_TOP, fmt_time(m.at, "%Y-%m-%d %H:%M:%S"), FontId::monospace(11.0), Color32::from_white_alpha(230));
                }
                ui.add_space(6.0);
                ui.label(RichText::new(m.kind.label()).size(17.0).strong().color(kind_color(m.kind)));
                let dname = self.device(m.device_id).map(|d| d.name.clone()).unwrap_or_else(|| "Deleted device".into());
                egui::Grid::new("msg_info").num_columns(2).spacing(vec2(16.0, 6.0)).show(ui, |ui| {
                    ui.label(RichText::new("Source").color(MUTED));
                    ui.label(&dname);
                    ui.end_row();
                    ui.label(RichText::new("Time").color(MUTED));
                    ui.label(fmt_time(m.at, "%Y-%m-%d %H:%M:%S"));
                    ui.end_row();
                    ui.label(RichText::new("Details").color(MUTED));
                    ui.label(&m.text);
                    ui.end_row();
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let can_play = m.kind.is_camera_event() && self.device(m.device_id).map_or(false, |d| d.is_demo());
                    if ui.add_enabled(can_play, primary("⏪ Play recording")).clicked() {
                        self.open_playback(m.device_id, m.at as f64 - 3.0);
                    }
                    if can_play && ui.button("📹 Live View").clicked() {
                        self.show_in_live(&[m.device_id]);
                        self.tab = Tab::Live;
                    }
                    if ui.button("🗑 Delete Message").clicked() {
                        self.saved.deleted.insert(m.id.clone());
                        self.dirty = true;
                        self.sel_msg = None;
                        self.rebuild_messages(false);
                    }
                });
            });
    }

    pub(super) fn ui_messages(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Messages").size(22.0).strong().color(TEXT));
            ui.add_space(12.0);
            if ui.selectable_label(!self.msg_unread_only, "All").clicked() {
                self.msg_unread_only = false;
            }
            if ui.selectable_label(self.msg_unread_only, format!("Unread ({})", self.unread_count())).clicked() {
                self.msg_unread_only = true;
            }
            ui.separator();
            let dev_text = self.msg_device.and_then(|id| self.device(id)).map(|d| d.name.clone()).unwrap_or_else(|| "All devices".into());
            let devs: Vec<(u32, String)> = self.saved.devices.iter().map(|d| (d.id, d.name.clone())).collect();
            ComboBox::from_id_salt("msg_dev").selected_text(dev_text).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.msg_device, None, "All devices");
                for (id, n) in devs {
                    ui.selectable_value(&mut self.msg_device, Some(id), n);
                }
            });
            let kind_text = self.msg_kind.map(|k| k.label()).unwrap_or("All types");
            ComboBox::from_id_salt("msg_kind").selected_text(kind_text).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.msg_kind, None, "All types");
                for k in [EventKind::Human, EventKind::Vehicle, EventKind::Motion, EventKind::ZoneAlarm, EventKind::Armed, EventKind::Disarmed] {
                    ui.selectable_value(&mut self.msg_kind, Some(k), k.label());
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Event messages can only be kept for 7 days.").size(12.0).color(MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Clear all").clicked() {
                    self.confirm_clear = true;
                }
                if ui.button("Mark all as read").clicked() {
                    self.saved.read_before = self.now as i64 + 1;
                    self.dirty = true;
                    self.rebuild_messages(false);
                    self.toast("The notifications are marked as read.", GREEN);
                }
            });
        });
        ui.add_space(4.0);
        let list = self.filtered_msgs();
        if list.is_empty() {
            ui.add_space(60.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("No messages.").size(16.0).color(MUTED)));
            return;
        }
        if self.thumbs.len() > 300 {
            self.thumbs.clear();
        }
        let row_h = 72.0;
        let today = (self.now / 86400.0).floor() as i64;
        ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, row_h, list.len(), |ui, range| {
            for i in range {
                let m = &list[i];
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h - ui.spacing().item_spacing.y), Sense::click());
                let sel = self.sel_msg.as_deref() == Some(m.id.as_str());
                let fill = if sel { PINK } else if resp.hovered() { Color32::from_gray(250) } else { CARD };
                ui.painter().rect_filled(rect, 8.0, fill);
                let thumb = Rect::from_min_size(rect.min + vec2(8.0, (rect.height() - 54.0) / 2.0), vec2(96.0, 54.0));
                if !self.thumbs.contains_key(&m.id) {
                    if let Some(img) = self.event_image(m, [160, 90]) {
                        let t = ctx.load_texture(format!("th{}", m.id), img, TextureOptions::LINEAR);
                        self.thumbs.insert(m.id.clone(), t);
                    }
                }
                let p = ui.painter();
                match self.thumbs.get(&m.id) {
                    Some(t) => {
                        p.image(t.id(), thumb, full_uv(), Color32::WHITE);
                    }
                    None => {
                        p.rect_filled(thumb, 6.0, kind_color(m.kind).gamma_multiply(0.15));
                        p.circle_filled(thumb.center(), 12.0, kind_color(m.kind));
                    }
                }
                let x = thumb.right() + 12.0;
                p.text(Pos2::new(x, rect.top() + 13.0), Align2::LEFT_TOP, m.kind.label(), FontId::proportional(15.0), if m.read { TEXT } else { Color32::BLACK });
                let dname = self.device(m.device_id).map(|d| d.name.as_str()).unwrap_or("Deleted device");
                p.text(Pos2::new(x, rect.top() + 37.0), Align2::LEFT_TOP, dname, FontId::proportional(12.0), MUTED);
                let day = m.at.div_euclid(86400);
                let when = if day == today {
                    format!("Today {}", fmt_time(m.at, "%H:%M:%S"))
                } else if day == today - 1 {
                    format!("Yesterday {}", fmt_time(m.at, "%H:%M:%S"))
                } else {
                    fmt_time(m.at, "%d %b %H:%M:%S")
                };
                p.text(rect.right_top() + vec2(-14.0, 13.0), Align2::RIGHT_TOP, when, FontId::proportional(12.0), MUTED);
                if !m.read {
                    p.circle_filled(Pos2::new(rect.right() - 18.0, rect.top() + 44.0), 4.0, ACCENT);
                }
                p.rect_filled(Rect::from_min_size(Pos2::new(x - 6.0, rect.top() + 16.0), vec2(2.0, 12.0)), 1.0, kind_color(m.kind));
                if resp.clicked() {
                    let id = m.id.clone();
                    self.sel_msg = Some(id.clone());
                    self.mark_read(&id);
                }
            }
        });
    }
}
