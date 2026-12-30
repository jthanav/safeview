//! Carries out orders from the `vigil` command line and MCP server.
use super::*;
use crate::control::{Order, Screen};
use serde_json::{json, Value};

impl App {
    pub(super) fn handle_control(&mut self, ctx: &egui::Context) {
        while let Some(r) = self.control.as_ref().and_then(|c| c.rx.try_recv().ok()) {
            // Coming to the front shows nothing that the lock hides.
            if let Order::Front { map } = r.order {
                if let Some(map) = map.filter(|_| !self.lock.locked) {
                    self.open_map_file(&map);
                }
                self.come_to_front(ctx);
                let _ = r.reply.send(Ok(json!({})));
                continue;
            }
            let to_front = matches!(r.order, Order::Open { .. } | Order::Show { .. } | Order::Play { .. });
            let answer = if self.lock.locked { Err(crate::control::LOCKED.to_string()) } else { self.carry_out(r.order) };
            if to_front && answer.is_ok() {
                self.come_to_front(ctx);
            }
            let _ = r.reply.send(answer);
        }
    }

    fn come_to_front(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn need_camera(&self, id: u32) -> Result<&Device, String> {
        self.device(id).filter(|d| d.is_camera()).ok_or_else(|| "The app does not have that camera.".to_string())
    }

    fn need_playback(&self) -> Result<&Device, String> {
        if self.tab != Tab::Playback {
            return Err("Nothing is being played back. Start a recording first.".into());
        }
        self.pb_cams[self.pb_sel].and_then(|id| self.device(id)).ok_or_else(|| "No camera is selected for playback.".to_string())
    }

    fn carry_out(&mut self, order: Order) -> Result<Value, String> {
        match order {
            Order::State | Order::Front { .. } => {}
            Order::Open { screen } => {
                self.tab = match screen {
                    Screen::Map => Tab::Map,
                    Screen::Home => Tab::Home,
                    Screen::Live => Tab::Live,
                    Screen::Playback => Tab::Playback,
                    Screen::Bills => Tab::Bills,
                    Screen::Messages => Tab::Messages,
                    Screen::Me => Tab::Me,
                }
            }
            Order::Show { cameras, hd } => {
                if cameras.is_empty() {
                    return Err("No cameras to show.".into());
                }
                for id in &cameras {
                    self.need_camera(*id)?;
                }
                self.show_in_live(&cameras);
                if let Some(hd) = hd {
                    self.hd = hd;
                    self.last_render = 0.0;
                }
                self.tab = Tab::Live;
            }
            Order::Play { camera, at } => {
                self.need_camera(camera)?;
                self.open_playback(camera, at as f64);
            }
            Order::Pause => {
                self.need_playback()?;
                self.pb_playing = false;
            }
            Order::Resume => {
                self.need_playback()?;
                self.pb_playing = true;
            }
            Order::Seek { at } => {
                self.need_playback()?;
                self.go_to(at as f64);
            }
            Order::Skip { secs } => {
                self.need_playback()?;
                self.go_to(self.pb_time + secs as f64);
            }
            Order::Speed { speed } => {
                self.need_playback()?;
                if self.pb_shows_recorder() && speed != 1.0 {
                    return Err("Recordings from the NVR play at normal speed only.".into());
                }
                self.pb_speed = SPEEDS.iter().position(|s| s.0 == speed).ok_or("The speed can be 0.125, 0.25, 0.5, 1, 2, 4 or 8.")?;
            }
            Order::Rename { camera, name } => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return Err("The new name is empty.".into());
                }
                self.need_camera(camera)?;
                if let Some(d) = self.saved.devices.iter_mut().find(|d| d.id == camera) {
                    d.name = name;
                }
                self.dirty = true;
                self.rebuild_messages(false);
            }
        }
        Ok(self.control_state())
    }

    fn go_to(&mut self, at: f64) {
        self.pb_time = at.min(self.now);
        self.set_month_from(self.pb_time);
        self.pb_last_render = 0.0;
    }

    fn control_state(&self) -> Value {
        let cam = |id: u32| json!({ "id": id, "name": self.device(id).map(|d| d.name.clone()) });
        let screen = match self.tab {
            Tab::Map => Screen::Map,
            Tab::Home => Screen::Home,
            Tab::Live => Screen::Live,
            Tab::Playback => Screen::Playback,
            Tab::Bills => Screen::Bills,
            Tab::Messages => Screen::Messages,
            Tab::Me => Screen::Me,
        };
        let mut v = json!({ "screen": screen });
        if self.tab == Tab::Live {
            let shown: Vec<Value> = self.windows.iter().take(self.layout).flatten().map(|id| cam(*id)).collect();
            v["live"] = json!({ "cameras": shown, "quality": if self.hd { "hd" } else { "basic" } });
        }
        if self.tab == Tab::Map {
            v["map"] = json!({ "selected": self.map.selected().map(cam) });
        }
        if self.tab == Tab::Playback {
            v["playback"] = json!({
                "camera": self.pb_cams[self.pb_sel].map(cam),
                "time": fmt_time(self.pb_time as i64, "%Y-%m-%d %H:%M:%S"),
                "playing": self.pb_playing,
            });
        }
        v
    }
}
