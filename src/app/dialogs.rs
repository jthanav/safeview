//! Pop-up windows: add a device, device settings, alarm hub zones, clear messages.
use super::*;

fn read_port(s: &str) -> Result<u16, String> {
    s.trim().parse().ok().filter(|p| *p > 0).ok_or_else(|| "The video port must be a number from 1 to 65535. It is normally 554.".into())
}

impl App {
    pub(super) fn ui_dialogs(&mut self, ctx: &egui::Context) {
        self.ui_add_device(ctx);
        self.ui_device_settings(ctx);
        self.ui_hub_window(ctx);
        if self.confirm_clear {
            egui::Window::new("Clear Messages").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
                ui.label("Clear all the alarm information?");
                ui.horizontal(|ui| {
                    if ui.add(primary("Clear")).clicked() {
                        self.saved.cleared_before = self.now as i64 + 1;
                        self.saved.hub_messages.clear();
                        self.dirty = true;
                        self.sel_msg = None;
                        self.confirm_clear = false;
                        self.rebuild_messages(false);
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm_clear = false;
                    }
                });
            });
        }
    }

    fn ui_add_device(&mut self, ctx: &egui::Context) {
        let Some(mut f) = self.add.take() else { return };
        let mut open = true;
        let mut done = false;
        egui::Window::new("Add Device").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).open(&mut open).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut f.by_ip, false, "By serial number (demo)");
                ui.selectable_value(&mut f.by_ip, true, "By IP address");
            });
            ui.separator();
            let account = (f.host.clone(), f.user.clone(), f.pass.clone());
            egui::Grid::new("addg").num_columns(2).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                ui.label("Name");
                ui.add(TextEdit::singleline(&mut f.name).hint_text("e.g. Garden"));
                ui.end_row();
                if !f.by_ip {
                    ui.label("Serial No.");
                    ui.add(TextEdit::singleline(&mut f.serial).hint_text("9 letters or digits"));
                    ui.end_row();
                    ui.label("Verification code");
                    ui.add(TextEdit::singleline(&mut f.code).hint_text("6 capital letters"));
                    ui.end_row();
                    ui.label("Demo scene");
                    ComboBox::from_id_salt("scene").selected_text(SCENE_NAMES[f.scene as usize]).show_ui(ui, |ui| {
                        for (i, n) in SCENE_NAMES.iter().enumerate() {
                            ui.selectable_value(&mut f.scene, i as u8, *n);
                        }
                    });
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut f.ptz, "PTZ camera (can turn)");
                    ui.end_row();
                } else {
                    ui.label("Address");
                    ui.add(TextEdit::singleline(&mut f.host).hint_text("192.168.1.64 or host:port"));
                    ui.end_row();
                    ui.label("User name");
                    ui.add(TextEdit::singleline(&mut f.user));
                    ui.end_row();
                    ui.label("Password");
                    ui.add(TextEdit::singleline(&mut f.pass).password(true));
                    ui.end_row();
                    ui.label("");
                    ui.horizontal(|ui| {
                        let busy = f.scanning.is_some();
                        if ui.add_enabled(!busy && !f.host.trim().is_empty(), egui::Button::new("Find cameras on this NVR")).clicked() {
                            let slot = Arc::new(std::sync::Mutex::new(None));
                            let (host, user, pass, out) = (f.host.clone(), f.user.clone(), f.pass.clone(), slot.clone());
                            let ctx2 = ui.ctx().clone();
                            std::thread::spawn(move || {
                                let r = netcam::scan(&host, &user, &pass);
                                *crate::video::lock(&out) = Some(r);
                                ctx2.request_repaint();
                            });
                            f.scanning = Some(slot);
                            f.found = None;
                            f.error.clear();
                        }
                        if busy {
                            ui.spinner();
                        }
                    });
                    ui.end_row();
                    ui.label("Channel");
                    ui.add(TextEdit::singleline(&mut f.channel).desired_width(60.0));
                    ui.end_row();
                    ui.label("Video port");
                    ui.add(TextEdit::singleline(&mut f.rtsp_port).desired_width(60.0)).on_hover_text("RTSP port of the recorder, normally 554");
                    ui.end_row();
                    ui.label("Picture path");
                    ui.add(TextEdit::singleline(&mut f.path));
                    ui.end_row();
                }
            });
            if account != (f.host.clone(), f.user.clone(), f.pass.clone()) {
                // The cameras found belong to the other address or sign-in.
                f.found = None;
                f.scanning = None;
            }
            if let Some(slot) = f.scanning.clone() {
                if let Some(r) = crate::video::lock(&slot).take() {
                    f.scanning = None;
                    match r {
                        Ok(info) => {
                            if let Some(p) = info.rtsp_port {
                                f.rtsp_port = p.to_string();
                            }
                            f.picks = vec![true; info.channels.len()];
                            if f.name.trim().is_empty() {
                                f.name = if info.name.is_empty() { "NVR".into() } else { info.name.clone() };
                            }
                            f.found = Some(info);
                        }
                        Err(e) => f.error = e,
                    }
                }
            }
            let mut add_many = false;
            if let (true, Some(info)) = (f.by_ip, &f.found) {
                ui.separator();
                let what = if info.is_nvr { "NVR" } else { "Camera" };
                ui.label(RichText::new(format!("{what} {} · {} camera(s)", info.model, info.channels.len())).strong());
                egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    for (i, c) in info.channels.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut f.picks[i], format!("Ch {:02}  {}", c.id, c.name));
                            match c.online {
                                Some(true) => ui.label(RichText::new("online").size(11.0).color(GREEN)),
                                Some(false) => ui.label(RichText::new("offline").size(11.0).color(BAD)),
                                None => ui.label(""),
                            };
                        });
                    }
                });
                let n = f.picks.iter().filter(|p| **p).count();
                if ui.add_enabled(n > 0, primary(&format!("Add {n} selected")).min_size(vec2(130.0, 30.0))).clicked() {
                    add_many = true;
                }
                ui.separator();
            }
            if add_many {
                match self.try_add_scanned(&f) {
                    Ok(n) => {
                        self.toast(format!("{n} camera(s) added."), GREEN);
                        done = true;
                    }
                    Err(e) => f.error = e,
                }
            }
            if f.by_ip {
                ui.label(RichText::new("The camera must be on your network and offer still pictures over HTTP. {ch} becomes the channel number.").size(11.0).color(MUTED));
            } else {
                ui.label(RichText::new("Demo cameras show sample pictures with their own recordings and events.").size(11.0).color(MUTED));
            }
            if !f.error.is_empty() {
                ui.label(RichText::new(&f.error).color(BAD));
                let print = netcam::offered(&crate::video::bare_host(&f.host)).filter(|_| f.by_ip && f.host.trim().starts_with("https://"));
                if let Some(print) = print {
                    ui.label(RichText::new(format!("Fingerprint (SHA-256) {}… Trust it only on the shop's own network.", short_print(&print))).size(12.0).color(MUTED));
                    if ui.button("Trust this recorder").clicked() {
                        self.trust_recorder(&f.host);
                        f.error = "Trusted. Press Find cameras again.".into();
                    }
                }
            }
            ui.add_space(4.0);
            if ui.add(primary("Add").min_size(vec2(90.0, 30.0))).clicked() {
                match self.try_add(&f) {
                    Ok(name) => {
                        self.toast(format!("{name} added."), GREEN);
                        done = true;
                    }
                    Err(e) => f.error = e,
                }
            }
        });
        if open && !done {
            self.add = Some(f);
        }
    }

    fn try_add(&mut self, f: &AddForm) -> Result<String, String> {
        let name = f.name.trim();
        if name.is_empty() {
            return Err("Please enter a name.".into());
        }
        let id = self.saved.next_id;
        let device = if !f.by_ip {
            let serial = f.serial.trim().to_uppercase();
            if serial.len() != 9 || !serial.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err("The serial number must be 9 letters or digits.".into());
            }
            let code = f.code.trim();
            if code.len() != 6 || !code.chars().all(|c| c.is_ascii_uppercase()) {
                return Err("The verification code must be 6 capital letters.".into());
            }
            if self.saved.devices.iter().any(|d| d.serial == serial) {
                return Err("The device has been added.".into());
            }
            Device { id, name: name.into(), serial, kind: DeviceKind::DemoCamera { scene: f.scene, ptz: f.ptz }, favorite: false, notify: true }
        } else {
            if f.host.trim().is_empty() {
                return Err("Please enter the camera's address.".into());
            }
            let channel = f.channel.trim().parse::<u32>().map_err(|_| "The channel must be a number.".to_string())?;
            let rtsp_port = read_port(&f.rtsp_port)?;
            Device {
                id,
                name: name.into(),
                serial: format!("IP{id:07}"),
                kind: DeviceKind::NetCamera { host: f.host.trim().into(), user: f.user.clone(), password: f.pass.clone(), channel, rtsp_port, path: f.path.clone() },
                favorite: false,
                notify: true,
            }
        };
        self.saved.next_id += 1;
        self.saved.devices.push(device);
        self.dirty = true;
        self.rebuild_messages(true);
        Ok(name.to_string())
    }

    /// Adds one network camera per ticked NVR channel, skipping ones already added.
    fn try_add_scanned(&mut self, f: &AddForm) -> Result<usize, String> {
        let info = f.found.as_ref().ok_or("Please find the cameras first.")?;
        let host = f.host.trim().to_string();
        let prefix = f.name.trim();
        let rtsp_port = read_port(&f.rtsp_port)?;
        let mut added = 0;
        for (c, _) in info.channels.iter().zip(&f.picks).filter(|(_, p)| **p) {
            let exists = self.saved.devices.iter().any(|d| {
                matches!(&d.kind, DeviceKind::NetCamera { host: h, channel, .. } if h == &host && *channel == c.id)
            });
            if exists {
                continue;
            }
            let id = self.saved.next_id;
            self.saved.next_id += 1;
            let name = if info.is_nvr && !prefix.is_empty() { format!("{prefix} · {}", c.name) } else { c.name.clone() };
            self.saved.devices.push(Device {
                id,
                name,
                serial: format!("IP{id:07}"),
                kind: DeviceKind::NetCamera { host: host.clone(), user: f.user.clone(), password: f.pass.clone(), channel: c.id, rtsp_port, path: f.path.clone() },
                favorite: false,
                notify: true,
            });
            added += 1;
        }
        if added == 0 {
            return Err("These cameras have already been added.".into());
        }
        self.dirty = true;
        self.rebuild_messages(true);
        Ok(added)
    }

    fn ui_device_settings(&mut self, ctx: &egui::Context) {
        let Some(mut f) = self.dev_form.take() else { return };
        let mut open = true;
        let mut close = false;
        let serial = self.device(f.id).map(|d| d.serial.clone()).unwrap_or_default();
        let is_camera = self.device(f.id).is_some_and(|d| d.is_camera());
        let zones = self.saved.zones();
        egui::Window::new("Device Settings").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).open(&mut open).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(RichText::new(format!("Serial No. {serial}")).size(12.0).color(MUTED));
            egui::Grid::new("devg").num_columns(2).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut f.name);
                ui.end_row();
                if is_camera {
                    ui.label("Zone");
                    ui.horizontal(|ui| {
                        ui.add(TextEdit::singleline(&mut f.zone).hint_text("e.g. Inside shop").desired_width(180.0));
                        if !zones.is_empty() {
                            ui.menu_button("Choose", |ui| {
                                for z in &zones {
                                    if ui.button(z).clicked() {
                                        f.zone = z.clone();
                                        ui.close_menu();
                                    }
                                }
                            });
                        }
                    });
                    ui.end_row();
                }
                if let Some((host, user, pass, ch, path, port)) = &mut f.net {
                    ui.label("Address");
                    ui.text_edit_singleline(host);
                    ui.end_row();
                    ui.label("User name");
                    ui.text_edit_singleline(user);
                    ui.end_row();
                    ui.label("Password");
                    ui.add(TextEdit::singleline(pass).password(true));
                    ui.end_row();
                    ui.label("Channel");
                    ui.text_edit_singleline(ch);
                    ui.end_row();
                    ui.label("Video port");
                    ui.text_edit_singleline(port).on_hover_text("RTSP port of the recorder, normally 554");
                    ui.end_row();
                    ui.label("Picture path");
                    ui.text_edit_singleline(path);
                    ui.end_row();
                }
            });
            ui.checkbox(&mut f.notify, "Alarm notifications");
            ui.checkbox(&mut f.favorite, "Show in Favorites");
            if !f.error.is_empty() {
                ui.label(RichText::new(&f.error).color(BAD));
            }
            ui.horizontal(|ui| {
                if ui.add(primary("Save")).clicked() {
                    let ch = f.net.as_ref().map(|n| n.3.trim().parse::<u32>());
                    let port = f.net.as_ref().map(|n| read_port(&n.5));
                    if f.name.trim().is_empty() {
                        f.error = "Please enter a name.".into();
                    } else if matches!(ch, Some(Err(_))) {
                        f.error = "The channel must be a number.".into();
                    } else if let Some(Err(e)) = &port {
                        f.error = e.clone();
                    } else if let Some(d) = self.saved.devices.iter_mut().find(|d| d.id == f.id) {
                        d.name = f.name.trim().to_string();
                        d.notify = f.notify;
                        d.favorite = f.favorite;
                        if let (Some((host, user, pass, _, path, _)), Some(Ok(channel)), Some(Ok(rtsp_port))) = (&f.net, ch, port) {
                            // An unreadable password shows as empty; keep it unless a new one was typed.
                            let password = match &d.kind {
                                DeviceKind::NetCamera { password, .. } if pass.is_empty() && crate::vault::is_sealed(password) => password.clone(),
                                _ => pass.clone(),
                            };
                            d.kind = DeviceKind::NetCamera { host: host.trim().into(), user: user.clone(), password, channel, rtsp_port, path: path.clone() };
                        }
                        self.saved.places.entry(f.id).or_default().zone = f.zone.trim().to_string();
                        netcam::try_sign_in_again();
                        self.dirty = true;
                        close = true;
                    }
                }
                if !f.confirm_delete {
                    if ui.button(RichText::new("Delete Device").color(BAD)).clicked() {
                        f.confirm_delete = true;
                    }
                } else {
                    ui.label("Delete?");
                    if ui.add(primary("Delete")).clicked() {
                        self.delete_device(f.id);
                        close = true;
                    }
                    if ui.button("Cancel").clicked() {
                        f.confirm_delete = false;
                    }
                }
            });
        });
        if open && !close {
            self.dev_form = Some(f);
        } else if close {
            self.rebuild_messages(false);
        }
    }

    fn delete_device(&mut self, id: u32) {
        self.saved.devices.retain(|d| d.id != id);
        self.saved.places.remove(&id);
        if self.viewer == Some(id) {
            self.close_viewer();
        }
        for w in self.windows.iter_mut().chain(self.pb_cams.iter_mut()) {
            if *w == Some(id) {
                *w = None;
            }
        }
        self.live_tex.remove(&id);
        self.live_img.remove(&id);
        if self.recording.as_ref().map_or(false, |r| r.device_id == id) {
            self.recording = None;
        }
        if self.hub_id().is_none() {
            self.alarm_zone = None;
            self.entry = None;
            self.show_hub = false;
        }
        self.dirty = true;
        self.toast("Device deleted.", MUTED);
    }

    fn ui_hub_window(&mut self, ctx: &egui::Context) {
        if !self.show_hub {
            return;
        }
        let mut open = true;
        let mut trigger = None;
        egui::Window::new("Alarm Hub · Zones").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).open(&mut open).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Status: {}", self.saved.hub.mode.label())).strong());
                if let Some((m, _)) = self.arming {
                    ui.label(RichText::new(if m == HubMode::Disarmed { "Disarming…" } else { "Arming…" }).color(ORANGE));
                }
            });
            ui.horizontal(|ui| {
                ui.label("Entry Delay Time");
                if ui.add(egui::Slider::new(&mut self.saved.hub.entry_delay, 0..=120).suffix(" s")).changed() {
                    self.dirty = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Exit Delay Time  ");
                if ui.add(egui::Slider::new(&mut self.saved.hub.exit_delay, 0..=120).suffix(" s")).changed() {
                    self.dirty = true;
                }
            });
            ui.separator();
            let mode = self.saved.hub.mode;
            egui::Grid::new("zones").num_columns(5).striped(true).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
                for h in ["Zone", "Type", "Status", "Bypass", ""] {
                    ui.label(RichText::new(h).color(MUTED));
                }
                ui.end_row();
                for i in 0..self.saved.hub.zones.len() {
                    let z = self.saved.hub.zones[i].clone();
                    ui.label(format!("{}  {}", i + 1, z.name));
                    ui.label(RichText::new(z.ztype.label()).size(12.0).color(MUTED));
                    let (st, c) = if self.alarm_zone == Some(i) {
                        ("Alarm", BAD)
                    } else if self.entry.map_or(false, |(e, _)| e == i) {
                        ("Entry delay", ORANGE)
                    } else if z.bypassed {
                        ("Bypassed", MUTED)
                    } else if zone_alarms(mode, &z) {
                        ("Armed", GREEN)
                    } else {
                        ("Disarmed", MUTED)
                    };
                    ui.label(RichText::new(st).color(c));
                    let mut b = z.bypassed;
                    if ui.add_enabled(z.ztype != ZoneType::Fire24h, egui::Checkbox::without_text(&mut b)).changed() {
                        self.saved.hub.zones[i].bypassed = b;
                        self.dirty = true;
                    }
                    if ui.button("Trigger").on_hover_text("Simulate the detector going off").clicked() {
                        trigger = Some(i);
                    }
                    ui.end_row();
                }
            });
            ui.label(RichText::new("Away arms every zone. Stay leaves interior (follow) zones off. The fire zone is always on.").size(11.0).color(MUTED));
        });
        if let Some(i) = trigger {
            self.trigger_zone(i);
        }
        self.show_hub = open;
    }
}
