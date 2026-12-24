//! Bills tab: today's bills from CC.OS; one click opens the cashier camera at that time.
use super::*;
use crate::bills::{self, Bill};

pub(super) type BillSlot = Arc<std::sync::Mutex<Option<Result<Vec<Bill>, String>>>>;

pub(super) struct BillsState {
    pub date: String,
    pub q: String,
    pub list: Vec<Bill>,
    pub error: String,
    pub loading: Option<BillSlot>,
    pub loaded_once: bool,
    pub cam: Option<u32>,
}

impl Default for BillsState {
    fn default() -> Self {
        BillsState {
            date: chrono::Local::now().format("%Y-%m-%d").to_string(),
            q: String::new(),
            list: Vec::new(),
            error: String::new(),
            loading: None,
            loaded_once: false,
            cam: None,
        }
    }
}

fn shift_date(d: &str, days: i64) -> String {
    chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d")
        .map(|x| (x + chrono::Duration::days(days)).format("%Y-%m-%d").to_string())
        .unwrap_or_else(|_| d.to_string())
}

fn money(v: f64) -> String {
    let s = format!("{v:.2}");
    let (int, dec) = s.split_once('.').unwrap_or((&s, "00"));
    let neg = int.starts_with('-');
    let digits: Vec<char> = int.trim_start_matches('-').chars().collect();
    let mut out = String::new();
    for (i, c) in digits.iter().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(*c);
    }
    format!("{}{out}.{dec}", if neg { "-" } else { "" })
}

impl App {
    fn bills_load(&mut self, ctx: &egui::Context) {
        let c = self.saved.ccos.clone();
        let (date, q) = (self.bills.date.clone(), self.bills.q.clone());
        let slot: BillSlot = Arc::new(std::sync::Mutex::new(None));
        let out = slot.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = bills::fetch(&c.url, &c.token, &c.branch, &date, &q);
            *out.lock().unwrap() = Some(r);
            ctx.request_repaint();
        });
        self.bills.loading = Some(slot);
        self.bills.loaded_once = true;
    }

    pub(super) fn ui_bills(&mut self, ui: &mut Ui) {
        if let Some(slot) = self.bills.loading.clone() {
            if let Some(r) = slot.lock().unwrap().take() {
                self.bills.loading = None;
                match r {
                    Ok(l) => {
                        self.bills.list = l;
                        self.bills.error.clear();
                    }
                    Err(e) => self.bills.error = e,
                }
            }
        }
        if !self.bills.loaded_once && !self.saved.ccos.token.is_empty() {
            self.bills_load(ui.ctx());
        }
        let cams: Vec<Device> = self.saved.devices.iter().filter(|d| d.is_camera()).cloned().collect();
        // Camera for the clip: the one chosen here, else the cashier camera from Settings › CC.OS, else the first network camera.
        let cam = self
            .bills
            .cam
            .or(self.saved.ccos.cashier_cam)
            .filter(|id| cams.iter().any(|d| d.id == *id))
            .or_else(|| cams.iter().find(|d| matches!(d.kind, DeviceKind::NetCamera { .. })).map(|d| d.id));

        ui.horizontal(|ui| {
            ui.label(RichText::new("Bills").size(22.0).strong().color(TEXT));
            ui.add_space(12.0);
            let mut reload = false;
            if ui.small_button("◀").on_hover_text("Previous day").clicked() {
                self.bills.date = shift_date(&self.bills.date, -1);
                reload = true;
            }
            let r = ui.add(TextEdit::singleline(&mut self.bills.date).desired_width(96.0));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                reload = true;
            }
            if ui.small_button("▶").on_hover_text("Next day").clicked() {
                self.bills.date = shift_date(&self.bills.date, 1);
                reload = true;
            }
            if ui.small_button("Today").clicked() {
                self.bills.date = chrono::Local::now().format("%Y-%m-%d").to_string();
                reload = true;
            }
            ui.add_space(8.0);
            let r = ui.add(TextEdit::singleline(&mut self.bills.q).hint_text("Bill no. or customer").desired_width(180.0));
            if r.changed() {
                reload = true;
            }
            if ui.button("⟳ Refresh").clicked() {
                reload = true;
            }
            if self.bills.loading.is_some() {
                ui.spinner();
            }
            if reload {
                self.bills_load(ui.ctx());
            }
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Camera").color(MUTED));
            let name = cam.and_then(|id| cams.iter().find(|d| d.id == id)).map(|d| d.name.clone()).unwrap_or_else(|| "—".into());
            ComboBox::from_id_salt("bill_cam").width(220.0).selected_text(name).show_ui(ui, |ui| {
                for d in &cams {
                    if ui.selectable_label(cam == Some(d.id), &d.name).clicked() {
                        self.bills.cam = Some(d.id);
                    }
                }
            });
            ui.label(RichText::new(format!("Clip starts {} s before the bill.", self.saved.ccos.before_secs)).size(12.0).color(MUTED));
        });
        ui.add_space(6.0);
        if self.saved.ccos.token.is_empty() {
            ui.label(RichText::new("Please enter the CC.OS key in Settings › CC.OS to see bills.").color(BAD));
            if ui.button("Go to Me").clicked() {
                self.tab = Tab::Me;
            }
            return;
        }
        if !self.bills.error.is_empty() {
            ui.label(RichText::new(&self.bills.error).color(BAD));
        }
        let shown: Vec<Bill> = self.bills.list.clone();
        let total: f64 = shown.iter().filter(|b| !b.cancelled).map(|b| b.total).sum();
        ui.label(RichText::new(format!("{} bills · {} baht", shown.len(), money(total))).size(12.0).color(MUTED));
        let mut open: Option<(u32, i64)> = None;
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("bills").num_columns(7).striped(true).spacing(vec2(14.0, 6.0)).show(ui, |ui| {
                for h in ["Time", "Bill no.", "Customer", "Total (baht)", "Cashier", "", ""] {
                    ui.label(RichText::new(h).strong().color(MUTED));
                }
                ui.end_row();
                for b in &shown {
                    let at = b.at_lsec();
                    let col = if b.cancelled { MUTED } else { TEXT };
                    ui.label(RichText::new(at.map(|t| fmt_time(t, "%H:%M:%S")).unwrap_or_default()).color(col));
                    ui.label(RichText::new(b.no.clone().unwrap_or_default()).color(col));
                    ui.label(RichText::new(&b.customer).color(col));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(money(b.total)).color(col));
                    });
                    ui.label(RichText::new(&b.cashier).color(col));
                    ui.label(if b.cancelled { RichText::new("cancelled").size(11.0).color(BAD) } else { RichText::new("") });
                    let can = cam.is_some() && at.is_some();
                    if ui.add_enabled(can, Button::new("▶ Clip")).on_hover_text("Open the camera at this bill").clicked() {
                        if let (Some(c), Some(t)) = (cam, at) {
                            open = Some((c, t));
                        }
                    }
                    ui.end_row();
                }
            });
            if shown.is_empty() && self.bills.loading.is_none() && self.bills.error.is_empty() {
                ui.label(RichText::new("No bills on this day.").color(MUTED));
            }
        });
        if let Some((c, t)) = open {
            self.open_playback(c, (t - self.saved.ccos.before_secs) as f64);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn formats_money_and_dates() {
        assert_eq!(super::money(1234567.5), "1,234,567.50");
        assert_eq!(super::money(12.0), "12.00");
        assert_eq!(super::shift_date("2026-12-01", -1), "2026-11-30");
    }
}
