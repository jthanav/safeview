//! Me: profile, notifications, video quality, the album and about.
use super::*;

fn open_path(p: &std::path::Path) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(p).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(p).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(p).spawn();
}

fn card(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    Frame::default().fill(CARD).corner_radius(12.0).inner_margin(16.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).size(16.0).strong().color(TEXT));
        ui.add_space(4.0);
        add(ui);
    });
    ui.add_space(10.0);
}

impl App {
    fn load_album(&mut self) {
        let mut files: Vec<PathBuf> = std::fs::read_dir(album_dir())
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| matches!(p.extension().and_then(|e| e.to_str()), Some("png" | "gif" | "jpg" | "mp4")))
                    .collect()
            })
            .unwrap_or_default();
        files.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
        files.reverse();
        self.album = files;
        self.album_loaded = true;
    }

    pub(super) fn ui_me(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        if !self.album_loaded {
            self.load_album();
        }
        ui.label(RichText::new("Settings").size(22.0).strong().color(TEXT));
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let mut s = self.saved.settings.clone();
            let mut notify: Vec<(u32, String, bool)> = self.saved.devices.iter().map(|d| (d.id, d.name.clone(), d.notify)).collect();
            card(ui, "Profile", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Home name");
                    ui.add(TextEdit::singleline(&mut s.profile_name).desired_width(240.0));
                });
                ui.label(RichText::new("This version keeps everything on this computer; there is no online account.").size(12.0).color(MUTED));
            });
            card(ui, "Notifications", |ui| {
                ui.checkbox(&mut s.notifications, "Receive alarm notifications");
                ui.checkbox(&mut s.silenced, "Silenced (keep messages, no pop-ups)");
                ui.add_space(4.0);
                ui.label(RichText::new("Device Notification Settings").strong());
                for (_, name, on) in notify.iter_mut() {
                    ui.checkbox(on, name.as_str());
                }
            });
            card(ui, "Video", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Default video quality");
                    ui.radio_value(&mut s.default_hd, true, "HD");
                    ui.radio_value(&mut s.default_hd, false, "Basic");
                });
            });
            let mut cc = self.saved.ccos.clone();
            let cams: Vec<(u32, String)> = self.saved.devices.iter().filter(|d| d.is_camera()).map(|d| (d.id, d.name.clone())).collect();
            card(ui, "CC.OS", |ui| {
                egui::Grid::new("ccos").num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
                    ui.label("Address");
                    ui.add(TextEdit::singleline(&mut cc.url).desired_width(280.0));
                    ui.end_row();
                    ui.label("Key");
                    // An unreadable key shows as empty and stays until a new one is typed.
                    let mut token = if crate::vault::is_sealed(&cc.token) { String::new() } else { cc.token.clone() };
                    if ui.add(TextEdit::singleline(&mut token).password(true).desired_width(280.0)).changed() {
                        cc.token = token;
                    }
                    ui.end_row();
                    ui.label("Branch");
                    ui.add(TextEdit::singleline(&mut cc.branch).desired_width(60.0)).on_hover_text("1 = Pak Chong · empty = all branches");
                    ui.end_row();
                    ui.label("Cashier camera");
                    let name = cc.cashier_cam.and_then(|id| cams.iter().find(|c| c.0 == id)).map(|c| c.1.clone()).unwrap_or_else(|| "—".into());
                    ComboBox::from_id_salt("cashier_cam").width(260.0).selected_text(name).show_ui(ui, |ui| {
                        for (id, n) in &cams {
                            ui.selectable_value(&mut cc.cashier_cam, Some(*id), n);
                        }
                    });
                    ui.end_row();
                    ui.label("Clip starts");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut cc.before_secs).range(0..=600));
                        ui.label("seconds before the bill");
                    });
                    ui.end_row();
                    ui.label("Load clip starts");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut cc.load_before_secs).range(0..=3600));
                        ui.label("seconds before the goods were marked as loaded");
                    });
                    ui.end_row();
                    ui.label("Check discounts");
                    ui.horizontal(|ui| {
                        ui.label("from");
                        ui.add(egui::DragValue::new(&mut cc.discount_pct).range(0.0..=100.0).suffix(" %"));
                        ui.label("of the bill, or from");
                        ui.add(egui::DragValue::new(&mut cc.discount_baht).range(0.0..=1_000_000.0).speed(10.0).suffix(" baht"));
                    });
                    ui.end_row();
                });
                ui.label(RichText::new("Bills come from CC.OS; the key is set by the CC.OS administrator.").size(12.0).color(MUTED));
            });
            if cc != self.saved.ccos {
                let reload = cc.url != self.saved.ccos.url || cc.token != self.saved.ccos.token || cc.branch != self.saved.ccos.branch
                    || cc.discount_pct != self.saved.ccos.discount_pct || cc.discount_baht != self.saved.ccos.discount_baht;
                self.saved.ccos = cc;
                self.dirty = true;
                if reload {
                    self.bills.loaded_once = false;
                }
            }
            let cur = &self.saved.settings;
            if s.profile_name != cur.profile_name || s.notifications != cur.notifications || s.silenced != cur.silenced || s.default_hd != cur.default_hd {
                if s.default_hd != cur.default_hd {
                    self.hd = s.default_hd;
                    self.last_render = 0.0;
                }
                self.saved.settings = s;
                self.dirty = true;
            }
            let mut notify_changed = false;
            for (id, _, on) in notify {
                if let Some(d) = self.saved.devices.iter_mut().find(|d| d.id == id) {
                    if d.notify != on {
                        d.notify = on;
                        notify_changed = true;
                    }
                }
            }
            if notify_changed {
                self.dirty = true;
                self.rebuild_messages(false);
            }

            card(ui, "App lock and passwords", |ui| self.ui_lock_settings(ui));

            let files = self.album.clone();
            let mut remove = None;
            let mut refresh = false;
            card(ui, &format!("Pictures and Videos ({})", files.len()), |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Open folder").clicked() {
                        let _ = std::fs::create_dir_all(album_dir());
                        open_path(&album_dir());
                    }
                    if ui.button("Refresh").clicked() {
                        refresh = true;
                    }
                });
                if files.is_empty() {
                    ui.label(RichText::new("Captures and recordings from live view and playback appear here.").color(MUTED));
                }
                ui.horizontal_wrapped(|ui| {
                    // One picture per redraw: 48 at once would freeze the window for a while.
                    let mut opened = false;
                    for f in files.iter().take(48) {
                        if opened && !self.album_thumbs.contains_key(f) {
                            ctx.request_repaint();
                        }
                        if !opened && !self.album_thumbs.contains_key(f) {
                            opened = true;
                            let t = image::open(f).ok().map(|img| {
                                let img = img.thumbnail(320, 180).to_rgba8();
                                let ci = ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                                ctx.load_texture(f.to_string_lossy(), ci, TextureOptions::LINEAR)
                            });
                            self.album_thumbs.insert(f.clone(), t);
                        }
                        ui.vertical(|ui| {
                            let (r, resp) = ui.allocate_exact_size(vec2(176.0, 99.0), Sense::click());
                            let t = self.album_thumbs.get(f).cloned().flatten();
                            self.paint_video(ui, r, t.as_ref(), full_uv(), "");
                            if f.extension().map_or(false, |e| e == "gif" || e == "mp4") {
                                ui.painter().text(r.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, "▶ Video", FontId::proportional(11.0), Color32::WHITE);
                            }
                            let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                            ui.label(RichText::new(name).size(10.0).color(MUTED));
                            if resp.double_clicked() {
                                open_path(f);
                            }
                            resp.on_hover_text("Double-click to open, right-click to delete").context_menu(|ui| {
                                if ui.button("Delete").clicked() {
                                    remove = Some(f.clone());
                                    ui.close_menu();
                                }
                            });
                        });
                    }
                });
            });
            if let Some(f) = remove {
                let _ = std::fs::remove_file(&f);
                self.album_thumbs.remove(&f);
                refresh = true;
            }
            if refresh {
                self.album_loaded = false;
            }
            card(ui, "About", |ui| {
                ui.label(format!("Vigil {}", env!("CARGO_PKG_VERSION")));
                ui.label(RichText::new("Demo cameras draw sample pictures with their own recordings and events. Cameras added by IP address show a still picture from the camera about once a second.").size(12.0).color(MUTED));
                ui.label(RichText::new(format!("Data folder: {}", data_dir().display())).size(12.0).color(MUTED));
            });
        });
    }
}
