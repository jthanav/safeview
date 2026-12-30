//! Bills tab: bills, bills to check and load bills from CC.OS; one click opens the cashier or yard camera at that time.
use super::*;
use crate::bills::{self, Bill, Check, CheckKind, Load};

const TYPING_PAUSE: f64 = 0.35;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum BillView {
    All,
    Checks,
    Loads,
}

pub(super) enum Fetched {
    Bills(Vec<Bill>),
    Checks(Vec<Check>),
    Loads(Vec<Load>),
}

pub(super) type BillSlot = Arc<std::sync::Mutex<Option<Result<Fetched, String>>>>;

pub(super) struct BillsState {
    pub view: BillView,
    pub date: String,
    pub q: String,
    pub list: Vec<Bill>,
    pub checks: Vec<Check>,
    pub loads: Vec<Load>,
    pub error: String,
    pub loading: Option<BillSlot>,
    pub loaded_once: bool,
    pub cam: Option<u32>,
    /// When to ask CC.OS for what was typed.
    ask_at: Option<f64>,
    /// What the rows on the screen answer.
    asked: Option<(BillView, String, String)>,
    /// The day it was when `date` was last looked at.
    today: String,
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

impl BillsState {
    /// The shop leaves Vigil open overnight: a list that shows today goes on to the new day.
    fn new_day(&mut self, today: String) -> bool {
        let follow = self.today != today && self.date == self.today;
        if follow {
            self.date = today.clone();
        }
        self.today = today;
        follow
    }
}

impl Default for BillsState {
    fn default() -> Self {
        BillsState {
            view: BillView::All,
            date: today(),
            today: today(),
            ask_at: None,
            asked: None,
            q: String::new(),
            list: Vec::new(),
            checks: Vec::new(),
            loads: Vec::new(),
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
        let (view, date, q) = (self.bills.view, self.bills.date.clone(), self.bills.q.clone());
        let slot: BillSlot = Arc::new(std::sync::Mutex::new(None));
        let out = slot.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = match view {
                BillView::All => bills::fetch(&c, &date, &q).map(Fetched::Bills),
                BillView::Checks => bills::fetch_checks(&c, &date).map(Fetched::Checks),
                // A whole number finds its load bills on any day: customers call days later.
                BillView::Loads if bills::is_doc_no(&q) => bills::find_loads(&c, &q).map(Fetched::Loads),
                BillView::Loads => bills::fetch_loads(&c, &date, &q).map(Fetched::Loads),
            };
            *crate::video::lock(&out) = Some(r);
            ctx.request_repaint();
        });
        // Rows of another day or search must not stand under the new one.
        let asked = Some((self.bills.view, self.bills.date.clone(), self.bills.q.clone()));
        if self.bills.asked != asked {
            self.bills.asked = asked;
            self.bills.list.clear();
            self.bills.checks.clear();
            self.bills.loads.clear();
        }
        self.bills.error.clear();
        self.bills.ask_at = None;
        self.bills.loading = Some(slot);
        self.bills.loaded_once = true;
    }

    pub(super) fn ui_bills(&mut self, ui: &mut Ui) {
        if let Some(slot) = self.bills.loading.clone() {
            if let Some(r) = crate::video::lock(&slot).take() {
                self.bills.loading = None;
                match r {
                    Ok(l) => {
                        match l {
                            Fetched::Bills(l) => self.bills.list = l,
                            Fetched::Checks(l) => self.bills.checks = l,
                            Fetched::Loads(l) => self.bills.loads = l,
                        }
                        self.bills.error.clear();
                    }
                    Err(e) => self.bills.error = e,
                }
            }
        }
        if self.bills.new_day(today()) {
            self.bills.loaded_once = false;
        }
        if self.bills.ask_at.is_some_and(|t| self.now >= t) {
            self.bills_load(ui.ctx());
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
            for (v, name, hint) in [
                (BillView::All, "All bills", "Every sales bill of the day"),
                (BillView::Checks, "To check", "Cancelled bills, returns and large discounts"),
                (BillView::Loads, "Loads", "Load bills and the yard camera"),
            ] {
                if ui.selectable_label(self.bills.view == v, name).on_hover_text(hint).clicked() && self.bills.view != v {
                    self.bills.view = v;
                    self.bills.error.clear();
                    reload = true;
                }
            }
            ui.add_space(8.0);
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
                self.bills.date = today();
                reload = true;
            }
            ui.add_space(8.0);
            if self.bills.view != BillView::Checks {
                let r = ui.add(TextEdit::singleline(&mut self.bills.q).hint_text("Bill no. or customer").desired_width(180.0));
                if r.changed() {
                    // Ask once the typing pauses, not for every letter.
                    self.bills.ask_at = Some(self.now + TYPING_PAUSE);
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(TYPING_PAUSE));
                }
            }
            if ui.button("⟳ Refresh").clicked() {
                reload = true;
            }
            if self.bills.loading.is_some() || self.bills.ask_at.is_some() {
                ui.spinner();
            }
            if reload && !self.saved.ccos.token.is_empty() {
                self.bills_load(ui.ctx());
            }
        });
        if self.bills.view == BillView::Loads {
            self.load_cameras(ui, &cams);
        } else {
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
                ui.label(RichText::new(format!("Clip starts {} s earlier.", self.saved.ccos.before_secs)).size(12.0).color(MUTED));
            });
        }
        ui.add_space(6.0);
        if self.saved.ccos.token.is_empty() {
            ui.label(RichText::new("Please enter the CC.OS key in Settings › CC.OS to see bills.").color(BAD));
            if ui.button("Open Settings").clicked() {
                self.tab = Tab::Me;
            }
            return;
        }
        if !self.bills.error.is_empty() {
            ui.label(RichText::new(&self.bills.error).color(BAD));
        }
        let open = match self.bills.view {
            BillView::All => self.all_bills(ui, cam),
            BillView::Checks => self.checks(ui, cam),
            BillView::Loads => self.loads(ui, &cams),
        };
        if let Some((c, t)) = open {
            self.open_playback(c, t as f64);
        }
    }

    /// Each list answers with the camera and time to open.
    fn all_bills(&self, ui: &mut Ui, cam: Option<u32>) -> Option<(u32, i64)> {
        let shown = &self.bills.list;
        let total: f64 = shown.iter().filter(|b| !b.cancelled).map(|b| b.total).sum();
        ui.label(RichText::new(format!("{} bills · {} baht", shown.len(), money(total))).size(12.0).color(MUTED));
        let mut open: Option<(u32, i64)> = None;
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("bills").num_columns(7).striped(true).spacing(vec2(14.0, 6.0)).show(ui, |ui| {
                for h in ["Time", "Bill no.", "Customer", "Total (baht)", "Cashier", "", ""] {
                    ui.label(RichText::new(h).strong().color(MUTED));
                }
                ui.end_row();
                for b in shown {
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
                            open = Some((c, t - self.saved.ccos.before_secs));
                        }
                    }
                    ui.end_row();
                }
            });
            if shown.is_empty() && self.bills.loading.is_none() && self.bills.error.is_empty() {
                ui.label(RichText::new("No bills on this day.").color(MUTED));
            }
        });
        open
    }

    fn checks(&self, ui: &mut Ui, cam: Option<u32>) -> Option<(u32, i64)> {
        let shown = &self.bills.checks;
        let count = |k: CheckKind| shown.iter().filter(|c| c.kind == k).count();
        let cc = &self.saved.ccos;
        ui.label(
            RichText::new(format!(
                "{} cancelled · {} returned · {} discounts from {} % or {} baht (change in Settings › CC.OS)",
                count(CheckKind::Cancelled),
                count(CheckKind::Returned),
                count(CheckKind::Discount),
                cc.discount_pct,
                money(cc.discount_baht)
            ))
            .size(12.0)
            .color(MUTED),
        );
        let mut open = None;
        let mut clip = |ui: &mut Ui, name: &str, at: Option<i64>, hint: &str| {
            if ui.add_enabled(cam.is_some() && at.is_some(), Button::new(name)).on_hover_text(hint).on_disabled_hover_text("No camera, or CC.OS does not know the time.").clicked() {
                open = cam.zip(at.map(|t| t - cc.before_secs));
            }
        };
        ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            // Cells with two lines would otherwise wrap to the width of the heading.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            egui::Grid::new("checks").num_columns(8).striped(true).spacing(vec2(14.0, 6.0)).show(ui, |ui| {
                for h in ["Time", "What", "Document", "Amount (baht)", "By", "Customer", "Reason", ""] {
                    ui.label(RichText::new(h).strong().color(MUTED));
                }
                ui.end_row();
                for c in shown {
                    let at = c.at_lsec();
                    ui.label(at.map(|t| fmt_time(t, "%H:%M:%S")).unwrap_or_default());
                    let col = match c.kind {
                        CheckKind::Cancelled => BAD,
                        CheckKind::Returned => PURPLE,
                        CheckKind::Discount => ORANGE,
                    };
                    ui.vertical(|ui| {
                        ui.label(RichText::new(c.what()).color(col));
                        if c.waiting {
                            ui.label(RichText::new("not approved yet").size(11.0).color(MUTED));
                        }
                    });
                    ui.vertical(|ui| {
                        ui.label(c.no.as_deref().unwrap_or("—"));
                        if let Some(b) = c.bill_no.as_deref().filter(|b| Some(*b) != c.no.as_deref()) {
                            ui.label(RichText::new(format!("of {b}")).size(11.0).color(MUTED));
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let percent = if c.kind == CheckKind::Discount { format!(" ({:.1} %)", c.percent()) } else { String::new() };
                        ui.label(format!("{}{percent}", money(c.amount)));
                    });
                    ui.label(&c.by);
                    ui.label(&c.customer);
                    ui.label(&c.reason);
                    ui.horizontal(|ui| {
                        clip(ui, "▶ Clip", at, "Open the cashier camera at this moment");
                        if c.kind != CheckKind::Discount {
                            let hint = c.bill_lsec().map_or_else(String::new, |t| format!("Open the cashier camera when it was sold, {}", fmt_time(t, "%d/%m/%y %H:%M")));
                            clip(ui, "▶ Sale", c.bill_lsec(), &hint);
                        }
                    });
                    ui.end_row();
                }
            });
            if shown.is_empty() && self.bills.loading.is_none() && self.bills.error.is_empty() {
                ui.label(RichText::new("Nothing to check on this day.").color(MUTED));
            }
        });
        open
    }

    /// Which camera films the loading at each warehouse. Warehouses come from the load bills on the screen.
    fn load_cameras(&mut self, ui: &mut Ui, cams: &[Device]) {
        let names: std::collections::BTreeMap<i64, String> = self.bills.loads.iter().filter_map(|l| Some((l.warehouse?, l.warehouse_name.clone()))).collect();
        ui.horizontal_wrapped(|ui| {
            if !names.is_empty() {
                ui.label(RichText::new("Yard camera").color(MUTED));
            }
            for (id, name) in names {
                let chosen = self.saved.ccos.load_cams.get(&id).copied();
                let shown = cams.iter().find(|d| Some(d.id) == chosen).map_or("choose…", |d| d.name.as_str());
                ui.label(name);
                ComboBox::from_id_salt(("load_cam", id)).width(150.0).selected_text(shown).show_ui(ui, |ui| {
                    for d in cams {
                        if ui.selectable_label(chosen == Some(d.id), &d.name).clicked() {
                            self.saved.ccos.load_cams.insert(id, d.id);
                            self.dirty = true;
                        }
                    }
                });
            }
            ui.label(RichText::new(format!("Clip starts {} min before the goods were marked as loaded.", (self.saved.ccos.load_before_secs as f64 / 6.0).round() / 10.0)).size(12.0).color(MUTED));
        });
    }

    fn loads(&self, ui: &mut Ui, cams: &[Device]) -> Option<(u32, i64)> {
        let shown = &self.bills.loads;
        let waiting = shown.iter().filter(|l| l.loaded_at.is_none()).count();
        let any_day = if bills::is_doc_no(&self.bills.q) { " · any day" } else { "" };
        ui.label(RichText::new(format!("{} load bills · {waiting} not fully loaded{any_day}", shown.len())).size(12.0).color(MUTED));
        let mut open = None;
        ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            // Cells with two lines would otherwise wrap to the width of the heading.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            egui::Grid::new("loads").num_columns(7).striped(true).spacing(vec2(14.0, 6.0)).show(ui, |ui| {
                for h in ["Loaded", "Load bill", "Warehouse", "Customer", "Loaded by", "Goods", ""] {
                    ui.label(RichText::new(h).strong().color(MUTED));
                }
                ui.end_row();
                for l in shown {
                    let at = l.loaded_lsec();
                    ui.vertical(|ui| match at {
                        Some(t) => {
                            ui.label(fmt_time(t, "%H:%M:%S"));
                            ui.label(RichText::new(fmt_time(t, "%d/%m/%y")).size(11.0).color(MUTED));
                        }
                        None => {
                            ui.label(RichText::new("not yet").color(ORANGE));
                        }
                    });
                    ui.vertical(|ui| {
                        ui.label(l.no.as_deref().unwrap_or("—"));
                        ui.label(RichText::new(format!("for {}", l.bill_no)).size(11.0).color(MUTED));
                    });
                    ui.label(&l.warehouse_name);
                    ui.label(&l.customer);
                    ui.label(&l.loader);
                    let goods: Vec<String> = l.items.iter().map(goods_line).collect();
                    ui.vertical(|ui| {
                        for g in goods.iter().take(3) {
                            ui.label(RichText::new(g).size(12.0));
                        }
                        if goods.len() > 3 {
                            ui.label(RichText::new(format!("+{} more", goods.len() - 3)).size(11.0).color(BLUE)).on_hover_text(goods.join("\n"));
                        }
                    });
                    let cam = l.warehouse.and_then(|w| self.saved.ccos.load_cams.get(&w)).copied().filter(|id| cams.iter().any(|d| d.id == *id));
                    let why = if at.is_none() { "The goods are not fully loaded yet." } else { "Choose the yard camera of this warehouse above." };
                    if ui.add_enabled(cam.is_some() && at.is_some(), Button::new("▶ Clip")).on_hover_text("Open the yard camera during loading").on_disabled_hover_text(why).clicked() {
                        open = cam.zip(at.map(|t| t - self.saved.ccos.load_before_secs));
                    }
                    ui.end_row();
                }
            });
            if shown.is_empty() && self.bills.loading.is_none() && self.bills.error.is_empty() {
                ui.label(RichText::new("No load bills found.").color(MUTED));
            }
        });
        open
    }
}

fn goods_line(i: &bills::LoadItem) -> String {
    let mut t = format!("{} {} {}", i.qty, i.unit, i.name);
    if i.cut > 0.0 {
        t += &format!(" ({} cancelled or returned)", i.cut);
    } else if i.loaded < i.qty {
        t += &format!(" ({} loaded)", i.loaded);
    }
    t
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_list_follows_today_past_midnight() {
        let mut b = super::BillsState { date: "2026-12-29".into(), today: "2026-12-29".into(), ..Default::default() };
        assert!(!b.new_day("2026-12-29".into()));
        assert!(b.new_day("2026-12-30".into()));
        assert_eq!(b.date, "2026-12-30");
        // A day that was picked stays.
        b.date = "2026-12-01".into();
        assert!(!b.new_day("2026-12-31".into()));
        assert_eq!(b.date, "2026-12-01");
    }

    #[test]
    fn formats_money_and_dates() {
        assert_eq!(super::money(1234567.5), "1,234,567.50");
        assert_eq!(super::money(12.0), "12.00");
        assert_eq!(super::shift_date("2026-12-01", -1), "2026-11-30");
    }
}
