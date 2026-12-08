//! Playback: calendar, event clips, speeds and the timeline.
use super::*;

fn filter_ok(f: u8, k: EventKind) -> bool {
    match f {
        1 => k == EventKind::Human,
        2 => k == EventKind::Vehicle,
        _ => true,
    }
}

impl App {
    pub(super) fn update_playback(&mut self, ctx: &egui::Context, dt: f64) {
        let sel_net = self.pb_cams[self.pb_sel].and_then(|id| self.device(id)).map_or(false, |d| matches!(d.kind, DeviceKind::NetCamera { .. }));
        if self.pb_playing {
            // NVR recordings play at normal speed.
            let rate = if sel_net { 1.0 } else { SPEEDS[self.pb_speed].0 };
            self.pb_time += dt * rate;
            if self.pb_time >= self.now {
                self.pb_time = self.now;
                self.pb_playing = false;
                self.toast("Reached the current time.", MUTED);
            }
            // Jump over gaps in the selected window's recording.
            if let Some(d) = self.pb_cams[self.pb_sel].and_then(|id| self.device(id)).filter(|d| d.is_demo()).cloned() {
                let day = (self.pb_time / 86400.0).floor() as i64;
                let sod = self.pb_time - day as f64 * 86400.0;
                let plan = day_plan(d.seed(), d.scene(), day);
                if !recorded_at(&plan, sod) {
                    match plan.segments.iter().find(|s| s.0 as f64 > sod) {
                        Some(s) => self.pb_time = (day * 86400 + s.0) as f64,
                        None => {
                            self.pb_time = ((day + 1) * 86400) as f64;
                            if self.pb_time >= self.now {
                                self.pb_time = self.now;
                                self.pb_playing = false;
                                self.toast("Playback finished.", MUTED);
                            }
                        }
                    }
                }
            }
        }
        self.update_playback_net(ctx);
        if self.tab != Tab::Playback || self.now - self.pb_last_render < LIVE_FRAME_INTERVAL {
            return;
        }
        self.pb_last_render = self.now;
        let size = if self.hd { HD_SIZE } else { BASIC_SIZE };
        let oldest = ((self.now / 86400.0).floor() as i64 - RECORDING_DAYS + 1) as f64 * 86400.0;
        for w in 0..MAX_PLAYBACK_WINDOWS {
            let d = if w < self.pb_layout { self.pb_cams[w].and_then(|id| self.device(id)).cloned() } else { None };
            let img = match d {
                Some(d) if d.is_demo() && self.pb_time >= oldest && scene::has_recording(d.seed(), d.scene(), self.pb_time) => {
                    Some(Arc::new(self.render_cam(&d, self.pb_time, size)))
                }
                // Drawn by update_playback_net.
                Some(d) if matches!(d.kind, DeviceKind::NetCamera { .. }) => continue,
                _ => None,
            };
            match (&img, &mut self.pb_tex[w]) {
                (Some(i), Some(t)) => t.set(i.clone(), TextureOptions::LINEAR),
                (Some(i), slot @ None) => *slot = Some(ctx.load_texture(format!("pb{w}"), i.clone(), TextureOptions::LINEAR)),
                (None, slot) => *slot = None,
            }
            self.pb_img[w] = img;
        }
    }

    /// Keeps one NVR recording stream per window in step with the playback time.
    fn update_playback_net(&mut self, ctx: &egui::Context) {
        for w in 0..MAX_PLAYBACK_WINDOWS {
            let dev = if self.tab == Tab::Playback && w < self.pb_layout { self.pb_cams[w].and_then(|id| self.device(id)).cloned() } else { None };
            let Some(DeviceKind::NetCamera { host, user, password, channel, .. }) = dev.as_ref().map(|d| d.kind.clone()) else {
                self.pb_net[w] = None;
                continue;
            };
            let id = dev.as_ref().map(|d| d.id).unwrap_or(0);
            let restart = match &self.pb_net[w] {
                None => true,
                Some(p) if p.dev != id || p.hd != self.hd => true,
                Some(p) if self.pb_playing => p.single || (p.from + (self.now - p.began) - self.pb_time).abs() > 3.0,
                Some(p) => !p.single || (p.from - self.pb_time).abs() > 0.5,
            };
            if restart {
                if self.pb_time >= self.now - 2.0 {
                    self.pb_net[w] = None;
                    continue;
                }
                let url = crate::video::playback_url(&host, &user, &password, channel, self.pb_time as i64);
                let single = !self.pb_playing;
                self.pb_net[w] = Some(PbNet {
                    dev: id,
                    hd: self.hd,
                    from: self.pb_time,
                    began: self.now,
                    single,
                    bg: crate::video::Background::start(url, self.hd, if single { Some(1) } else { None }),
                });
            }
            let Some(p) = &self.pb_net[w] else { continue };
            let mut newest = None;
            let mut err = None;
            while let Ok(r) = p.bg.rx.try_recv() {
                match r {
                    Ok(img) => newest = Some(img),
                    Err(e) => err = Some(e),
                }
            }
            if let (Some(e), true) = (err, w == self.pb_sel) {
                self.toast(format!("No recording here: {e}"), MUTED);
            }
            if let Some(img) = newest {
                let img = Arc::new(img);
                match &mut self.pb_tex[w] {
                    Some(t) => t.set(img.clone(), TextureOptions::LINEAR),
                    slot @ None => *slot = Some(ctx.load_texture(format!("pb{w}"), img.clone(), TextureOptions::LINEAR)),
                }
                self.pb_img[w] = Some(img);
            }
        }
    }

    pub(super) fn ui_playback_side(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("pb_side")
            .exact_width(280.0)
            .resizable(false)
            .frame(Frame::default().fill(CARD).inner_margin(12.0).stroke(Stroke::new(1.0_f32, LINE)))
            .show(ctx, |ui| {
                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    self.ui_calendar(ui);
                    ui.separator();
                    ui.label(RichText::new("Camera").strong().color(TEXT));
                    let cams: Vec<Device> = self.saved.devices.iter().filter(|d| d.is_camera()).cloned().collect();
                    for d in &cams {
                        let on = self.pb_cams[self.pb_sel] == Some(d.id);
                        if ui.add_sized([ui.available_width(), 26.0], egui::SelectableLabel::new(on, &d.name)).clicked() {
                            self.pb_cams[self.pb_sel] = Some(d.id);
                            self.pb_last_render = 0.0;
                        }
                    }
                    ui.separator();
                    ui.label(RichText::new("Event Playback").strong().color(TEXT));
                    ui.horizontal(|ui| {
                        for (i, l) in ["All", "Human", "Vehicle"].iter().enumerate() {
                            if ui.selectable_label(self.pb_filter == i as u8, *l).clicked() {
                                self.pb_filter = i as u8;
                            }
                        }
                    });
                    let d = self.pb_cams[self.pb_sel].and_then(|id| self.device(id)).cloned();
                    match d {
                        Some(d) if d.is_demo() => {
                            let day = (self.pb_time / 86400.0).floor() as i64;
                            let plan = day_plan(d.seed(), d.scene(), day);
                            let evs: Vec<PlanEvent> = plan
                                .events
                                .iter()
                                .filter(|e| (day * 86400 + e.start) as f64 <= self.now && filter_ok(self.pb_filter, e.kind))
                                .cloned()
                                .collect();
                            ui.label(RichText::new(format!("{} Videos in Total", evs.len())).size(12.0).color(MUTED));
                            for e in evs.iter().rev() {
                                let at = (day * 86400 + e.start) as f64;
                                let active = self.pb_time >= at && self.pb_time < at + e.dur as f64;
                                let txt = RichText::new(format!("{}   {}  ·  {} s", fmt_time(at as i64, "%H:%M:%S"), e.kind.label(), e.dur)).color(kind_color(e.kind));
                                if ui.add_sized([ui.available_width(), 22.0], egui::SelectableLabel::new(active, txt)).clicked() {
                                    self.pb_time = at - 3.0;
                                    self.pb_playing = true;
                                    self.pb_last_render = 0.0;
                                }
                            }
                            if evs.is_empty() {
                                ui.label(RichText::new("No events on this day.").color(MUTED));
                            }
                        }
                        Some(_) => {
                            ui.label(RichText::new("Recordings come straight from the NVR. Pick a day and a time on the timeline, then press Play.").color(MUTED));
                        }
                        None => {
                            ui.label(RichText::new("Select a camera for playback.").color(MUTED));
                        }
                    }
                });
            });
    }

    fn ui_calendar(&mut self, ui: &mut Ui) {
        use chrono::{Datelike, NaiveDate};
        let (y, m) = self.pb_month;
        ui.horizontal(|ui| {
            if ui.small_button("◀").clicked() {
                self.pb_month = if m == 1 { (y - 1, 12) } else { (y, m - 1) };
            }
            let title = NaiveDate::from_ymd_opt(y, m, 1).map(|d| d.format("%B %Y").to_string()).unwrap_or_default();
            ui.label(RichText::new(title).strong().color(TEXT));
            if ui.small_button("▶").clicked() {
                self.pb_month = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("Today").clicked() {
                    self.pb_time = self.now - 60.0;
                    self.set_month_from(self.pb_time);
                    self.pb_last_render = 0.0;
                }
            });
        });
        let Some(first) = NaiveDate::from_ymd_opt(y, m, 1) else { return };
        let epoch = NaiveDate::from_ymd_opt(1970, 1, 1).unwrap();
        let first_day = (first - epoch).num_days();
        let next = if m == 12 { NaiveDate::from_ymd_opt(y + 1, 1, 1) } else { NaiveDate::from_ymd_opt(y, m + 1, 1) };
        let days_in = next.map_or(30, |n| (n - first).num_days());
        let lead = first.weekday().num_days_from_monday() as i64;
        let today = (self.now / 86400.0).floor() as i64;
        let cur = (self.pb_time / 86400.0).floor() as i64;
        let has_cam = self.pb_cams[self.pb_sel].and_then(|id| self.device(id)).map_or(false, |d| d.is_camera());
        let cw = ((ui.available_width() - 12.0) / 7.0).floor();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for wd in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] {
                let (r, _) = ui.allocate_exact_size(vec2(cw, 16.0), Sense::hover());
                ui.painter().text(r.center(), Align2::CENTER_CENTER, wd, FontId::proportional(11.0), MUTED);
            }
        });
        let cells = lead + days_in;
        let rows = (cells + 6) / 7;
        for row in 0..rows {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for col in 0..7 {
                    let idx = row * 7 + col;
                    let (r, resp) = ui.allocate_exact_size(vec2(cw, 28.0), Sense::click());
                    if idx < lead || idx >= cells {
                        continue;
                    }
                    let i = idx - lead;
                    let day = first_day + i;
                    let recorded = has_cam && day <= today && day > today - RECORDING_DAYS;
                    let p = ui.painter();
                    if day == cur {
                        p.rect_filled(r, 6.0, ACCENT);
                    } else if resp.hovered() && recorded {
                        p.rect_filled(r, 6.0, Color32::from_gray(240));
                    }
                    let col_t = if day == cur { Color32::WHITE } else if recorded { TEXT } else { Color32::from_gray(190) };
                    p.text(r.center() - vec2(0.0, 3.0), Align2::CENTER_CENTER, (i + 1).to_string(), FontId::proportional(13.0), col_t);
                    if recorded {
                        p.circle_filled(r.center() + vec2(0.0, 9.0), 2.0, if day == cur { Color32::WHITE } else { BLUE });
                    }
                    if resp.clicked() && recorded {
                        let sod = (self.pb_time - cur as f64 * 86400.0).max(0.0);
                        self.pb_time = (day as f64 * 86400.0 + sod).min(self.now - 1.0);
                        self.pb_last_render = 0.0;
                    }
                }
            });
        }
    }

    pub(super) fn ui_playback(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Playback").size(22.0).strong().color(TEXT));
            ui.add_space(12.0);
            ui.label(RichText::new(fmt_time(self.pb_time as i64, "%A %d %B %Y")).color(MUTED));
            ui.add_space(8.0);
            ui.label(RichText::new("Windows").color(MUTED));
            for l in [1usize, 4] {
                if ui.selectable_label(self.pb_layout == l, format!(" {l} ")).clicked() {
                    self.pb_layout = l;
                    self.pb_sel = self.pb_sel.min(l - 1);
                    self.pb_last_render = 0.0;
                }
            }
        });
        ui.horizontal(|ui| {
            let play = if self.pb_playing { "⏸ Pause" } else { "▶ Play" };
            if ui.add(primary(play).min_size(vec2(84.0, 28.0))).clicked() {
                self.pb_playing = !self.pb_playing;
            }
            if ui.button(format!("⏪ {SKIP_SECS:.0} s")).clicked() {
                self.pb_time -= SKIP_SECS;
                self.pb_last_render = 0.0;
            }
            if ui.button(format!("{SKIP_SECS:.0} s ⏩")).clicked() {
                self.pb_time = (self.pb_time + SKIP_SECS).min(self.now);
                self.pb_last_render = 0.0;
            }
            ui.label(RichText::new("Speed").color(MUTED));
            ComboBox::from_id_salt("speed").width(70.0).selected_text(SPEEDS[self.pb_speed].1).show_ui(ui, |ui| {
                for (i, (_, l)) in SPEEDS.iter().enumerate() {
                    ui.selectable_value(&mut self.pb_speed, i, *l);
                }
            });
            let img = self.pb_img[self.pb_sel].clone();
            if ui.add_enabled(img.is_some(), Button::new("📷 Capture")).clicked() {
                if let Some(img) = img {
                    self.save_png(&img, "pb");
                }
            }
            ui.add_space(8.0);
            ui.label(RichText::new(fmt_time(self.pb_time as i64, "%H:%M:%S")).monospace().size(15.0).color(TEXT));
        });

        let timeline_h = 100.0;
        let avail = ui.available_rect_before_wrap();
        let video_area = Rect::from_min_max(avail.min, Pos2::new(avail.max.x, avail.max.y - timeline_h - 10.0));
        let (rows, cols) = grid_dims(self.pb_layout);
        let gap = 3.0;
        let cell_w = ((video_area.width() - gap * (cols as f32 - 1.0)) / cols as f32)
            .min(((video_area.height() - gap * (rows as f32 - 1.0)) / rows as f32) * 16.0 / 9.0)
            .max(40.0);
        let cell = vec2(cell_w, cell_w * 9.0 / 16.0);
        let total_w = cell.x * cols as f32 + gap * (cols as f32 - 1.0);
        let origin = Pos2::new(video_area.center().x - total_w / 2.0, video_area.top());
        let oldest = ((self.now / 86400.0).floor() as i64 - RECORDING_DAYS + 1) as f64 * 86400.0;
        for k in 0..self.pb_layout {
            let (r, c) = (k / cols, k % cols);
            let rect = Rect::from_min_size(origin + vec2(c as f32 * (cell.x + gap), r as f32 * (cell.y + gap)), cell);
            let resp = ui.interact(rect, Id::new(("pbwin", k)), Sense::click());
            let dev = self.pb_cams[k].and_then(|id| self.device(id)).cloned();
            let msg = match &dev {
                None => "+  Select a camera on the right.",
                Some(d) if !d.is_demo() => "Network cameras don't offer recordings in this version.",
                Some(_) if self.pb_time < oldest => "No videos on the specified day.",
                _ => "No record file.",
            };
            let tex = self.pb_tex[k].clone();
            self.paint_video(ui, rect, tex.as_ref(), full_uv(), msg);
            let p = ui.painter_at(rect);
            if let Some(d) = &dev {
                if tex.is_some() {
                    p.text(rect.left_top() + vec2(8.0, 6.0), Align2::LEFT_TOP, fmt_time(self.pb_time as i64, "%Y-%m-%d %H:%M:%S"), FontId::monospace(11.0), Color32::from_white_alpha(230));
                }
                p.text(rect.left_bottom() + vec2(8.0, -6.0), Align2::LEFT_BOTTOM, &d.name, FontId::proportional(12.0), Color32::from_white_alpha(230));
                if self.pb_speed != DEFAULT_SPEED {
                    p.text(rect.right_top() + vec2(-8.0, 6.0), Align2::RIGHT_TOP, SPEEDS[self.pb_speed].1, FontId::proportional(12.0), Color32::WHITE);
                }
                if !self.pb_playing && tex.is_some() {
                    p.circle_filled(rect.center(), 24.0, Color32::from_black_alpha(110));
                    p.text(rect.center() + vec2(2.0, 0.0), Align2::CENTER_CENTER, "▶", FontId::proportional(20.0), Color32::WHITE);
                }
            }
            let sel = k == self.pb_sel;
            p.rect_stroke(rect, 0.0, Stroke::new(if sel { 2.0_f32 } else { 1.0 }, if sel { ACCENT } else { Color32::from_gray(60) }), StrokeKind::Inside);
            if resp.clicked() {
                if self.pb_sel == k && tex.is_some() {
                    self.pb_playing = !self.pb_playing;
                }
                self.pb_sel = k;
            }
        }
        let tl = Rect::from_min_max(Pos2::new(avail.min.x, avail.max.y - timeline_h), avail.max);
        self.ui_timeline(ui, tl);
        ui.allocate_rect(avail, Sense::hover());
    }

    fn ui_timeline(&mut self, ui: &mut Ui, rect: Rect) {
        let resp = ui.interact(rect, Id::new("timeline"), Sense::click_and_drag());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 10.0, CARD);
        let span = TIMELINE_SPANS[self.pb_span];
        let px_per_sec = rect.width() as f64 / span;
        let center_x = rect.center().x as f64;
        let pb_time = self.pb_time;
        let x_of = |t: f64| (center_x + (t - pb_time) * px_per_sec) as f32;
        let t0 = pb_time - span / 2.0;
        let t1 = pb_time + span / 2.0;
        let bar = Rect::from_min_max(Pos2::new(rect.left(), rect.top() + 34.0), Pos2::new(rect.right(), rect.top() + 64.0));
        p.rect_filled(bar, 0.0, Color32::from_gray(236));

        let dev = self.pb_cams[self.pb_sel].and_then(|id| self.device(id)).cloned();
        if let Some(d) = dev.filter(|d| d.is_demo()) {
            let d0 = (t0 / 86400.0).floor() as i64;
            let d1 = (t1 / 86400.0).floor() as i64;
            let oldest = (self.now / 86400.0).floor() as i64 - RECORDING_DAYS + 1;
            for day in d0.max(oldest)..=d1 {
                let plan = day_plan(d.seed(), d.scene(), day);
                for &(s, e) in &plan.segments {
                    let a = (day * 86400 + s) as f64;
                    let b = ((day * 86400 + e) as f64).min(self.now);
                    if b <= t0 || a >= t1 || b <= a {
                        continue;
                    }
                    let r = Rect::from_min_max(Pos2::new(x_of(a.max(t0)), bar.top()), Pos2::new(x_of(b.min(t1)), bar.bottom()));
                    p.rect_filled(r, 0.0, Color32::from_rgb(0xBF, 0xDD, 0xF7));
                }
                for e in &plan.events {
                    let a = (day * 86400 + e.start) as f64;
                    if a > self.now || a + (e.dur as f64) < t0 || a > t1 || !filter_ok(self.pb_filter, e.kind) {
                        continue;
                    }
                    let x0 = x_of(a);
                    let x1 = x_of(a + e.dur as f64).max(x0 + 2.0);
                    p.rect_filled(Rect::from_min_max(Pos2::new(x0, bar.top() + 8.0), Pos2::new(x1, bar.bottom())), 0.0, kind_color(e.kind));
                }
            }
        }
        let step = match self.pb_span {
            0 => 7200.0,
            1 => 3600.0,
            2 => 1800.0,
            3 => 600.0,
            4 | 5 => 300.0,
            _ => 60.0,
        };
        let mut t = (t0 / step).ceil() * step;
        while t <= t1 {
            let x = x_of(t);
            p.line_segment([Pos2::new(x, bar.top() - 6.0), Pos2::new(x, bar.top())], Stroke::new(1.0_f32, MUTED));
            p.text(Pos2::new(x, bar.top() - 8.0), Align2::CENTER_BOTTOM, fmt_time(t as i64, "%H:%M"), FontId::proportional(11.0), MUTED);
            t += step;
        }
        if self.now < t1 {
            let x = x_of(self.now);
            p.rect_filled(Rect::from_min_max(Pos2::new(x, bar.top()), Pos2::new(rect.right(), bar.bottom())), 0.0, Color32::from_gray(250));
        }
        let cx = rect.center().x;
        p.line_segment([Pos2::new(cx, rect.top() + 4.0), Pos2::new(cx, rect.bottom() - 20.0)], Stroke::new(2.0_f32, ACCENT));
        p.text(Pos2::new(cx, rect.bottom() - 4.0), Align2::CENTER_BOTTOM, fmt_time(self.pb_time as i64, "%H:%M:%S"), FontId::proportional(12.0), ACCENT);
        p.text(rect.left_bottom() + vec2(10.0, -4.0), Align2::LEFT_BOTTOM, "Drag to move · scroll to zoom the timeline", FontId::proportional(11.0), MUTED);
        let mut lx = rect.right() - 10.0;
        for (name, c) in [("Motion", PURPLE), ("Vehicle", BLUE), ("Human", ORANGE), ("Recorded", Color32::from_rgb(0xBF, 0xDD, 0xF7))] {
            let g = p.text(Pos2::new(lx, rect.bottom() - 4.0), Align2::RIGHT_BOTTOM, name, FontId::proportional(11.0), MUTED);
            p.rect_filled(Rect::from_center_size(Pos2::new(g.left() - 8.0, g.center().y), vec2(8.0, 8.0)), 2.0, c);
            lx = g.left() - 20.0;
        }

        if resp.dragged() {
            let dx = resp.drag_delta().x as f64;
            self.pb_time = (self.pb_time - dx / px_per_sec).min(self.now);
            self.pb_last_render = 0.0;
        }
        if resp.hovered() {
            let s = ui.input(|i| i.raw_scroll_delta.y);
            if s > 0.0 && self.pb_span + 1 < TIMELINE_SPANS.len() {
                self.pb_span += 1;
            } else if s < 0.0 && self.pb_span > 0 {
                self.pb_span -= 1;
            }
        }
        if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                self.pb_time = (self.pb_time + (pos.x as f64 - center_x) / px_per_sec).min(self.now);
                self.pb_last_render = 0.0;
            }
        }
    }
}
