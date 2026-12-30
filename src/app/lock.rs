//! App lock: the screen that asks for the code, and its settings on the Me page.
use super::*;
use crate::vault;

const FREE_TRIES: u32 = 5;
const WAIT_SECS: f64 = 30.0;
const MAX_WAIT_SECS: f64 = 900.0;

#[derive(Default)]
pub(super) struct LockState {
    pub locked: bool,
    /// Kept here so the credential store is not asked every frame.
    pub enabled: bool,
    code: String,
    wrong: u32,
    wait_until: f64,
    error: String,
    forgot: bool,
    last_input: f64,
    // Me page
    current: String,
    new: String,
    repeat: String,
    form_error: String,
}

/// 5 free tries, then 30 s, 60 s, 120 s… up to 15 minutes.
fn wait_after(wrong: u32) -> f64 {
    if wrong < FREE_TRIES {
        0.0
    } else {
        (WAIT_SECS * 2f64.powi((wrong - FREE_TRIES).min(10) as i32)).min(MAX_WAIT_SECS)
    }
}

/// When a try is allowed again. Never longer than the wait itself, should the clock have been set back.
fn wait_left(t: vault::Tries, now: f64) -> f64 {
    (t.wait_until as f64).min(now + wait_after(t.wrong))
}

fn check_new(new: &str, repeat: &str) -> Result<(), String> {
    if new.chars().count() < vault::MIN_CODE_LEN {
        Err(format!("The code needs at least {} characters.", vault::MIN_CODE_LEN))
    } else if new != repeat {
        Err("The two codes are not the same.".into())
    } else {
        Ok(())
    }
}

impl LockState {
    pub fn at_start(now: f64) -> Self {
        let enabled = vault::has_lock();
        let t = vault::tries();
        LockState { locked: enabled, enabled, last_input: now, wrong: t.wrong, wait_until: wait_left(t, now), ..Default::default() }
    }

    /// Checks a typed code, counting wrong ones.
    fn try_code(&mut self, code: &str, now: f64) -> Result<(), String> {
        if now < self.wait_until {
            return Err(format!("Too many wrong codes. Wait {:.0} s.", (self.wait_until - now).ceil()));
        }
        // Counted before the code is checked: closing the app at the right moment saves no try.
        self.wrong += 1;
        let until = now + wait_after(self.wrong);
        let kept = vault::set_tries(vault::Tries { wrong: self.wrong, wait_until: until.ceil() as i64 });
        if vault::check_code(code) {
            self.wrong = 0;
            let _ = vault::set_tries(Default::default());
            return Ok(());
        }
        self.wait_until = until;
        if let Err(e) = kept {
            return Err(format!("Wrong code. (It could not be counted: {e})"));
        }
        Err("Wrong code.".into())
    }

    pub(super) fn clock_went_back(&mut self, by: f64) {
        self.last_input -= by;
        self.wait_until -= by;
    }

    fn lock(&mut self) {
        self.locked = true;
        self.code.clear();
        self.error.clear();
        self.forgot = false;
    }
}

impl App {
    /// Locks after the chosen time without mouse or keyboard.
    pub(super) fn update_lock(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| !i.events.is_empty()) {
            self.lock.last_input = self.now;
        }
        let mins = self.saved.settings.lock_after_mins;
        if self.lock.enabled && !self.lock.locked && mins > 0 && self.now - self.lock.last_input >= mins as f64 * 60.0 {
            self.lock.lock();
        }
    }

    pub(super) fn ui_lock_now(&mut self, ui: &mut Ui) {
        let (rect, resp) = ui.allocate_exact_size(vec2(72.0, 34.0), Sense::click());
        if resp.hovered() || resp.has_focus() {
            ui.painter().rect_filled(rect, 10.0, look::SOFT);
        }
        look::icon(ui.painter(), icons::LOCK, rect.left_center() + vec2(16.0, 0.0), 17.0, MUTED);
        ui.painter().text(rect.left_center() + vec2(30.0, 0.0), Align2::LEFT_CENTER, "Lock", look::bold(13.0), MUTED);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Lock"));
        if resp.on_hover_text("Lock Vigil now").clicked() {
            self.lock.lock();
        }
    }

    pub(super) fn ui_lock(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().frame(Frame::default().fill(BG)).show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.28).max(20.0));
                let (r, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                look::icon(ui.painter(), icons::LOCK, r.center(), 44.0, ACCENT);
                ui.label(RichText::new("Vigil is locked").size(22.0).strong().color(TEXT));
                ui.add_space(8.0);
                let wait = self.lock.wait_until - self.now;
                let field = ui.add_enabled(
                    wait <= 0.0,
                    TextEdit::singleline(&mut self.lock.code).password(true).hint_text("Code").desired_width(220.0).horizontal_align(Align::Center),
                );
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if wait <= 0.0 && !self.lock.forgot && !entered && ui.memory(|m| m.focused().is_none()) {
                    field.request_focus();
                }
                let clicked = ui.add_enabled(wait <= 0.0, primary("Unlock")).clicked();
                if (entered || clicked) && !self.lock.code.is_empty() {
                    let code = std::mem::take(&mut self.lock.code);
                    match self.lock.try_code(&code, self.now) {
                        Ok(()) => {
                            self.lock.locked = false;
                            self.lock.error.clear();
                            self.lock.last_input = self.now;
                        }
                        Err(e) => self.lock.error = e,
                    }
                }
                if wait > 0.0 {
                    ui.label(RichText::new(format!("Too many wrong codes. Wait {:.0} s.", wait.ceil())).color(BAD));
                } else if !self.lock.error.is_empty() {
                    ui.label(RichText::new(&self.lock.error).color(BAD));
                }
                ui.add_space(24.0);
                if !self.lock.forgot {
                    if ui.link("Forgot the code?").clicked() {
                        self.lock.forgot = true;
                    }
                    return;
                }
                ui.label("Vigil can open without the code only by erasing the camera passwords and the CC.OS key.");
                ui.label("Cameras, settings and saved clips stay. You type the passwords in again afterwards.");
                if ui.add(primary("Erase passwords and remove the lock")).clicked() {
                    match vault::reset(&mut self.saved) {
                        Ok(()) => {
                            self.save_state();
                            self.bills = Default::default();
                            self.lock = LockState { last_input: self.now, ..Default::default() };
                        }
                        Err(e) => self.lock.error = format!("Could not remove the lock: {e}"),
                    }
                }
                if ui.button("Cancel").clicked() {
                    self.lock.forgot = false;
                }
            });
        });
    }

    /// Contents of the "App lock and passwords" card on the Me page.
    pub(super) fn ui_lock_settings(&mut self, ui: &mut Ui) {
        if let Some(e) = vault::problem() {
            ui.label(RichText::new(format!("The password store of this computer could not be used, so passwords are not protected: {e}")).color(BAD));
            ui.label(RichText::new("Close Vigil, open it again and choose Always Allow if asked.").color(BAD));
            return;
        }
        let on = self.lock.enabled;
        ui.label(if on { "Vigil asks for the code when it opens." } else { "Anyone who can use this computer can open Vigil. Set a code to stop that." });
        egui::Grid::new("app_lock").num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
            let l = &mut self.lock;
            let mut row = |label: &str, text: &mut String| {
                ui.label(label);
                ui.add(TextEdit::singleline(text).password(true).hint_text("4 characters or more").desired_width(180.0));
                ui.end_row();
            };
            if on {
                row("Current code", &mut l.current);
            }
            row("New code", &mut l.new);
            row("New code again", &mut l.repeat);
        });
        ui.horizontal(|ui| {
            let set = ui.add(primary(if on { "Change code" } else { "Turn on lock" })).clicked();
            let off = on && ui.button("Turn off lock").clicked();
            if set || off {
                let (current, new, repeat) = (self.lock.current.clone(), self.lock.new.clone(), self.lock.repeat.clone());
                let r = (|| {
                    if set {
                        check_new(&new, &repeat)?;
                    }
                    if on {
                        self.lock.try_code(&current, self.now)?;
                    }
                    vault::set_code(if set { Some(&new) } else { None })
                })();
                match r {
                    Ok(()) => {
                        let l = &mut self.lock;
                        l.enabled = set;
                        for t in [&mut l.current, &mut l.new, &mut l.repeat, &mut l.form_error] {
                            t.clear();
                        }
                        self.toast(if set { "Lock code saved." } else { "Lock turned off." }, GREEN);
                    }
                    Err(e) => self.lock.form_error = e,
                }
            }
        });
        if !self.lock.form_error.is_empty() {
            ui.label(RichText::new(&self.lock.form_error).color(BAD));
        }
        if on {
            let mut mins = self.saved.settings.lock_after_mins;
            ui.horizontal(|ui| {
                ui.label("Lock by itself when not used for");
                let name = |m: u32| if m == 0 { "Never".to_string() } else { format!("{m} minutes") };
                ComboBox::from_id_salt("lock_after").selected_text(name(mins)).show_ui(ui, |ui| {
                    for m in [0, 5, 15, 30, 60] {
                        ui.selectable_value(&mut mins, m, name(m));
                    }
                });
            });
            if mins != self.saved.settings.lock_after_mins {
                self.saved.settings.lock_after_mins = mins;
                self.dirty = true;
            }
        }
        ui.label(RichText::new("Camera passwords and the CC.OS key are encrypted; the key is in the password store of Windows or macOS.").size(12.0).color(MUTED));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_grow_after_five_wrong_codes() {
        assert_eq!([1, 4, 5, 6, 7, 40].map(wait_after), [0.0, 0.0, 30.0, 60.0, 120.0, 900.0]);
    }

    #[test]
    fn a_wait_goes_on_after_opening_the_app_again() {
        let t = vault::Tries { wrong: 6, wait_until: 1060 };
        assert_eq!(wait_left(t, 1010.0), 1060.0);
        assert!(wait_left(t, 2000.0) < 2000.0);
        // The clock was set back a day: the wait stays a minute.
        assert_eq!(wait_left(t, 100.0), 160.0);
    }

    #[test]
    fn new_code_rules() {
        assert!(check_new("123", "123").is_err());
        assert!(check_new("1234", "1235").is_err());
        assert!(check_new("1234", "1234").is_ok());
    }
}
