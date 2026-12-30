//! Home: the alarm hub card and the camera list.
use super::*;

impl App {
    pub(super) fn ui_home(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Cameras").font(look::bold(22.0)).color(TEXT));
            ui.add_space(16.0);
            if ui.selectable_label(!self.home_favorites, "All devices").clicked() {
                self.home_favorites = false;
            }
            if ui.selectable_label(self.home_favorites, "★ Favorites").clicked() {
                self.home_favorites = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(primary("+  Add cameras")).clicked() {
                    self.add = Some(AddForm::new());
                }
                let cams = self.camera_ids();
                if !cams.is_empty() && ui.button("Watch all live").clicked() {
                    self.show_in_live(&cams);
                    self.tab = Tab::Live;
                }
            });
        });
        ui.add_space(6.0);

        if self.saved.devices.is_empty() {
            ui.add_space(80.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No devices.").size(18.0).color(TEXT));
                ui.label(RichText::new("Add devices to get intelligent guard services.").color(MUTED));
                if ui.add(primary("Add Device")).clicked() {
                    self.add = Some(AddForm::new());
                }
            });
            return;
        }

        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if self.hub_id().is_some() && !self.home_favorites {
                self.ui_hub_card(ui);
                ui.add_space(6.0);
            }
            let cams: Vec<Device> = self
                .saved
                .devices
                .iter()
                .filter(|d| d.is_camera() && (!self.home_favorites || d.favorite))
                .cloned()
                .collect();
            if cams.is_empty() {
                ui.label(RichText::new("No favorite cameras yet. Click the star on a camera to add it.").color(MUTED));
                return;
            }
            let gap = 14.0;
            let avail = ui.available_width();
            let cols = ((avail + gap) / (300.0 + gap)).floor().max(1.0) as usize;
            let card_w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32 - 1.0).floor();
            for row in cams.chunks(cols) {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for d in row {
                        self.ui_camera_card(ui, d, card_w);
                    }
                });
                ui.add_space(gap - 8.0);
            }
        });
    }

    fn ui_hub_card(&mut self, ui: &mut Ui) {
        let Some(hub_id) = self.hub_id() else { return };
        let name = self.device(hub_id).map(|d| d.name.clone()).unwrap_or_default();
        Frame::default().fill(CARD).corner_radius(12.0).inner_margin(16.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let mode = self.saved.hub.mode;
                let (col, title) = if self.alarm_zone.is_some() {
                    (BAD, "Alarm".to_string())
                } else if let Some((m, _)) = self.arming {
                    (ORANGE, if m == HubMode::Disarmed { "Disarming…".into() } else { "Arming…".into() })
                } else {
                    let c = match mode {
                        HubMode::Disarmed => MUTED,
                        HubMode::Away => GREEN,
                        HubMode::Stay => BLUE,
                    };
                    (c, mode.label().to_string())
                };
                let (r, _) = ui.allocate_exact_size(vec2(54.0, 54.0), Sense::hover());
                let p = ui.painter();
                p.circle_filled(r.center(), 27.0, col.gamma_multiply(0.15));
                p.circle_filled(r.center(), 17.0, col);
                // a small shield shape
                let c = r.center();
                let pts = vec![
                    c + vec2(0.0, -9.0),
                    c + vec2(7.0, -6.0),
                    c + vec2(6.0, 3.0),
                    c + vec2(0.0, 9.0),
                    c + vec2(-6.0, 3.0),
                    c + vec2(-7.0, -6.0),
                ];
                p.add(egui::Shape::convex_polygon(pts, Color32::WHITE, Stroke::NONE));
                ui.vertical(|ui| {
                    ui.label(RichText::new(&name).size(16.0).strong().color(TEXT));
                    ui.label(RichText::new(&title).size(14.0).color(col));
                    let mut extra = String::new();
                    if self.now < self.exit_until {
                        extra = format!("Exit delay: {} s", (self.exit_until - self.now).ceil());
                    }
                    if let Some((z, until)) = self.entry {
                        extra = format!("Entry delay {} s · {}", (until - self.now).ceil(), self.saved.hub.zones[z].name);
                    }
                    if extra.is_empty() && self.saved.hub.last_change > 0 {
                        extra = format!("Last change: {}", fmt_time(self.saved.hub.last_change, "%d %b %H:%M"));
                    }
                    if extra.is_empty() {
                        extra = format!("{} zones", self.saved.hub.zones.len());
                    }
                    ui.label(RichText::new(extra).size(12.0).color(MUTED));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Zones…").clicked() {
                        self.show_hub = true;
                    }
                    if self.alarm_zone.is_some() && ui.add(primary("🔕 Silence Alarm")).clicked() {
                        self.silence_alarm();
                    }
                    let busy = self.arming.is_some();
                    for (m, label) in [(HubMode::Disarmed, "Disarm"), (HubMode::Stay, "Stay"), (HubMode::Away, "Away")] {
                        let on = self.saved.hub.mode == m;
                        let fill = if on {
                            match m {
                                HubMode::Disarmed => MUTED,
                                HubMode::Away => GREEN,
                                HubMode::Stay => BLUE,
                            }
                        } else {
                            Color32::from_gray(238)
                        };
                        let b = Button::new(RichText::new(label).color(if on { Color32::WHITE } else { TEXT })).fill(fill).min_size(vec2(72.0, 30.0));
                        if ui.add_enabled(!busy, b).clicked() {
                            self.start_arming(m);
                        }
                    }
                });
            });
        });
    }

    fn ui_camera_card(&mut self, ui: &mut Ui, d: &Device, w: f32) {
        let tex = self.live_tex.get(&d.id).cloned();
        let (online, status) = self.status_of(d);
        Frame::default().fill(CARD).corner_radius(12.0).inner_margin(10.0).show(ui, |ui| ui.vertical(|ui| {
            let vw = w - 20.0;
            ui.set_width(vw);
            let (rect, resp) = ui.allocate_exact_size(vec2(vw, vw * 9.0 / 16.0), Sense::click());
            if ui.is_rect_visible(rect) {
                self.cards_seen.insert(d.id);
            }
            self.paint_video(ui, rect, tex.as_ref(), full_uv(), if online { "Loading…" } else { "Offline" });
            let p = ui.painter_at(rect);
            p.text(rect.left_top() + vec2(8.0, 6.0), Align2::LEFT_TOP, fmt_time(self.now as i64, "%H:%M:%S"), FontId::monospace(11.0), Color32::from_white_alpha(220));
            if resp.hovered() {
                p.circle_filled(rect.center(), 22.0, Color32::from_black_alpha(120));
                p.text(rect.center() + vec2(2.0, 0.0), Align2::CENTER_CENTER, "▶", FontId::proportional(20.0), Color32::WHITE);
            }
            if resp.on_hover_text("Open live view").clicked() {
                self.show_in_live(&[d.id]);
                self.tab = Tab::Live;
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(&d.name).size(15.0).strong().color(TEXT));
                let star = if d.favorite { "★" } else { "☆" };
                if ui.add(Button::new(RichText::new(star).color(if d.favorite { ORANGE } else { MUTED })).frame(false)).on_hover_text("Favorites").clicked() {
                    if let Some(dd) = self.saved.devices.iter_mut().find(|x| x.id == d.id) {
                        dd.favorite = !dd.favorite;
                        self.dirty = true;
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(if online { "Online" } else { "Offline" }).size(12.0).color(if online { GREEN } else { MUTED }));
                    let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 4.0, if online { GREEN } else { MUTED });
                });
            });
            let zone = self.saved.zone(d.id).to_string();
            let sub = if online { if zone.is_empty() { d.type_label().to_string() } else { zone } } else { format!("{} · {}", d.type_label(), status) };
            ui.label(RichText::new(sub).size(12.0).color(MUTED));
            ui.horizontal(|ui| {
                if ui.button("Live").clicked() {
                    self.show_in_live(&[d.id]);
                    self.tab = Tab::Live;
                }
                let pb = ui.button("⏪ Playback");
                if pb.clicked() {
                    self.open_playback(d.id, self.now - 600.0);
                    self.pb_playing = false;
                }
                if ui.button("⚙").on_hover_text("Device Settings").clicked() {
                    self.open_dev_form(d.id);
                }
            });
        }));
    }

    pub(super) fn open_dev_form(&mut self, id: u32) {
        let Some(d) = self.device(id).cloned() else { return };
        let net = match &d.kind {
            DeviceKind::NetCamera { host, user, password, channel, rtsp_port, path } => Some((host.clone(), user.clone(), if crate::vault::is_sealed(password) { String::new() } else { password.clone() }, channel.to_string(), path.clone(), rtsp_port.to_string())),
            _ => None,
        };
        self.dev_form = Some(DevForm { id, name: d.name, notify: d.notify, favorite: d.favorite, net, zone: self.saved.zone(id).to_string(), confirm_delete: false, error: String::new() });
    }
}
