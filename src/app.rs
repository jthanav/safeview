//! The window: Home, Live View, Playback, Messages and Me.
use crate::model::*;
use crate::netcam;
use crate::scene;
use egui::{
    vec2, Align, Align2, Button, Color32, ColorImage, ComboBox, CornerRadius, FontId, Frame, Id,
    Layout, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, TextureHandle,
    TextureOptions, Ui, Vec2,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

mod bills_tab;
mod control;
mod dialogs;
mod home;
mod live;
mod lock;
mod me;
mod messages;
mod playback;

const ACCENT: Color32 = Color32::from_rgb(0xE0, 0x1F, 0x2D);
const BG: Color32 = Color32::from_rgb(0xF2, 0xF3, 0xF7);
const CARD: Color32 = Color32::WHITE;
const TEXT: Color32 = Color32::from_rgb(0x22, 0x22, 0x22);
const MUTED: Color32 = Color32::from_rgb(0x8A, 0x8F, 0x99);
const GREEN: Color32 = Color32::from_rgb(0x1E, 0xA8, 0x3C);
const BLUE: Color32 = Color32::from_rgb(0x21, 0x96, 0xF3);
const ORANGE: Color32 = Color32::from_rgb(0xFF, 0x95, 0x2C);
const PURPLE: Color32 = Color32::from_rgb(0x8E, 0x5C, 0xD9);
const VIDEO_BG: Color32 = Color32::from_rgb(0x16, 0x18, 0x1D);
const LINE: Color32 = Color32::from_rgb(0xE3, 0xE5, 0xEA);
const PINK: Color32 = Color32::from_rgb(0xFD, 0xEB, 0xEC);

/// Live pictures are redrawn this often (seconds).
const LIVE_FRAME_INTERVAL: f64 = 0.1;
const HD_SIZE: [usize; 2] = [384, 216];
const BASIC_SIZE: [usize; 2] = [192, 108];
const RECORD_FPS: f64 = 5.0;
const RECORD_MAX_SECS: f64 = 60.0;
const ARMING_SECS: f64 = 1.5;
const TIMELINE_SPANS: [f64; 7] = [86400.0, 43200.0, 21600.0, 7200.0, 3600.0, 1800.0, 600.0];
const DEFAULT_SPAN: usize = 3;
const SKIP_SECS: f64 = 30.0;

pub fn now_lsec() -> f64 {
    chrono::Local::now().naive_local().and_utc().timestamp_millis() as f64 / 1000.0
}

fn fmt_time(lsec: i64, f: &str) -> String {
    chrono::DateTime::from_timestamp(lsec, 0)
        .map(|d| d.naive_utc().format(f).to_string())
        .unwrap_or_default()
}

/// egui's own fonts have no Thai letters (customer names show as boxes);
/// add the first Thai font found on this computer as a fallback.
fn add_thai_font(ctx: &egui::Context) {
    const CANDIDATES: [&str; 8] = [
        "C:\\Windows\\Fonts\\LeelawUI.ttf",
        "C:\\Windows\\Fonts\\leelawad.ttf",
        "C:\\Windows\\Fonts\\tahoma.ttf",
        "/System/Library/Fonts/Supplemental/Ayuthaya.ttf",
        "/System/Library/Fonts/Thonburi.ttc",
        "/Library/Fonts/Thonburi.ttc",
        "/usr/share/fonts/truetype/tlwg/Garuda.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansThai-Regular.ttf",
    ];
    let Some(bytes) = CANDIDATES.iter().find_map(|p| std::fs::read(p).ok()) else { return };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("thai".into(), Arc::new(egui::FontData::from_owned(bytes)));
    for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.entry(fam).or_default().push("thai".into());
    }
    ctx.set_fonts(fonts);
}

fn full_uv() -> Rect {
    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))
}

fn kind_color(k: EventKind) -> Color32 {
    match k {
        EventKind::Human => ORANGE,
        EventKind::Vehicle => BLUE,
        EventKind::Motion => PURPLE,
        EventKind::ZoneAlarm => ACCENT,
        EventKind::Armed => GREEN,
        EventKind::Disarmed | EventKind::Silenced => MUTED,
    }
}

fn to_rgba(img: &ColorImage) -> Option<image::RgbaImage> {
    let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| [c.r(), c.g(), c.b(), 255]).collect();
    image::RgbaImage::from_raw(img.size[0] as u32, img.size[1] as u32, bytes)
}

fn primary(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_string()).color(Color32::WHITE)).fill(ACCENT)
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Home,
    Live,
    Playback,
    Bills,
    Messages,
    Me,
}

struct Toast {
    text: String,
    color: Color32,
    until: f64,
}

struct Recording {
    device_id: u32,
    frames: Vec<ColorImage>,
    started: f64,
    last: f64,
}

#[derive(Default)]
struct AddForm {
    by_ip: bool,
    name: String,
    serial: String,
    code: String,
    scene: u8,
    ptz: bool,
    host: String,
    user: String,
    pass: String,
    channel: String,
    path: String,
    error: String,
    /// Running "Find cameras" request; the worker thread fills it in.
    scanning: Option<Arc<std::sync::Mutex<Option<Result<netcam::NvrInfo, String>>>>>,
    found: Option<netcam::NvrInfo>,
    picks: Vec<bool>,
}

impl AddForm {
    fn new() -> Self {
        // Defaults = the store's NVR (Drive hikvision-snapshot/config.json).
        AddForm {
            by_ip: true,
            channel: "1".into(),
            host: "192.168.1.100".into(),
            user: "cctvapi".into(),
            path: netcam::DEFAULT_PATH.into(),
            ..Default::default()
        }
    }
}

struct DevForm {
    id: u32,
    name: String,
    notify: bool,
    favorite: bool,
    net: Option<(String, String, String, String, String)>,
    confirm_delete: bool,
    error: String,
}

struct PbNet {
    dev: u32,
    hd: bool,
    /// Playback time the stream started at, and when (app clock).
    from: f64,
    began: f64,
    single: bool,
    bg: crate::video::Background,
}

struct NetCam {
    stop: Arc<AtomicBool>,
    video: Arc<AtomicBool>,
    hd: Arc<AtomicBool>,
    status: Option<Result<(), String>>,
    key: String,
}

pub struct App {
    saved: Saved,
    tab: Tab,
    screenshot: Option<PathBuf>,
    frames: u64,
    shot_requested: bool,
    now: f64,
    started: f64,
    last_render: f64,
    live_tex: HashMap<u32, TextureHandle>,
    live_img: HashMap<u32, Arc<ColorImage>>,
    netcams: HashMap<u32, NetCam>,
    net_tx: mpsc::Sender<netcam::NetFrame>,
    net_rx: mpsc::Receiver<netcam::NetFrame>,
    home_favorites: bool,
    // live view
    layout: usize,
    windows: Vec<Option<u32>>,
    sel_win: usize,
    full_win: Option<usize>,
    zoom: Vec<(f32, Vec2)>,
    hd: bool,
    pan: HashMap<u32, (f32, f32)>,
    recording: Option<Recording>,
    show_ptz: bool,
    // playback
    pb_cams: Vec<Option<u32>>,
    pb_layout: usize,
    pb_sel: usize,
    pb_time: f64,
    pb_playing: bool,
    pb_speed: usize,
    pb_span: usize,
    pb_filter: u8,
    pb_tex: Vec<Option<TextureHandle>>,
    pb_img: Vec<Option<Arc<ColorImage>>>,
    pb_last_render: f64,
    /// Network camera recordings being played, one per playback window.
    pb_net: Vec<Option<PbNet>>,
    bills: bills_tab::BillsState,
    pb_month: (i32, u32),
    // messages
    msgs: Vec<Msg>,
    msgs_built: f64,
    known_ids: HashSet<String>,
    msg_unread_only: bool,
    msg_device: Option<u32>,
    msg_kind: Option<EventKind>,
    sel_msg: Option<String>,
    thumbs: HashMap<String, TextureHandle>,
    detail_tex: Option<(String, TextureHandle)>,
    confirm_clear: bool,
    // alarm hub
    arming: Option<(HubMode, f64)>,
    exit_until: f64,
    entry: Option<(usize, f64)>,
    alarm_zone: Option<usize>,
    show_hub: bool,
    hub_msg_n: u32,
    // dialogs and the rest
    add: Option<AddForm>,
    dev_form: Option<DevForm>,
    toasts: Vec<Toast>,
    album: Vec<PathBuf>,
    album_thumbs: HashMap<PathBuf, Option<TextureHandle>>,
    album_loaded: bool,
    job_tx: mpsc::Sender<String>,
    job_rx: mpsc::Receiver<String>,
    dirty: bool,
    last_save: f64,
    /// Orders from the `vigil` command line and MCP server.
    control: Option<crate::control::Server>,
    lock: lock::LockState,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, screenshot: Option<PathBuf>) -> Self {
        add_thai_font(&cc.egui_ctx);
        let mut visuals = egui::Visuals::light();
        visuals.panel_fill = BG;
        visuals.window_fill = CARD;
        visuals.selection.bg_fill = ACCENT;
        visuals.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
        visuals.hyperlink_color = ACCENT;
        visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
        visuals.widgets.active.corner_radius = CornerRadius::same(6);
        visuals.window_corner_radius = CornerRadius::same(12);
        cc.egui_ctx.set_visuals(visuals);
        cc.egui_ctx.style_mut(|s| {
            s.spacing.item_spacing = vec2(8.0, 8.0);
            s.spacing.button_padding = vec2(10.0, 5.0);
        });

        let now = now_lsec();
        let saved = if screenshot.is_some() { Saved::fresh(now as i64) } else { load_saved(now as i64) };
        let (net_tx, net_rx) = mpsc::channel();
        let (job_tx, job_rx) = mpsc::channel();
        let hd = saved.settings.default_hd;
        let mut app = App {
            saved,
            tab: Tab::Home,
            screenshot,
            frames: 0,
            shot_requested: false,
            now,
            started: now,
            last_render: 0.0,
            live_tex: HashMap::new(),
            live_img: HashMap::new(),
            netcams: HashMap::new(),
            net_tx,
            net_rx,
            home_favorites: false,
            layout: 4,
            windows: vec![None; MAX_LIVE_WINDOWS],
            sel_win: 0,
            full_win: None,
            zoom: vec![(1.0, vec2(0.5, 0.5)); MAX_LIVE_WINDOWS],
            hd,
            pan: HashMap::new(),
            recording: None,
            show_ptz: false,
            pb_cams: vec![None; MAX_PLAYBACK_WINDOWS],
            pb_layout: 1,
            pb_sel: 0,
            pb_time: now - 3600.0,
            pb_playing: false,
            pb_speed: DEFAULT_SPEED,
            pb_span: DEFAULT_SPAN,
            pb_filter: 0,
            pb_tex: vec![None; MAX_PLAYBACK_WINDOWS],
            pb_img: vec![None; MAX_PLAYBACK_WINDOWS],
            pb_last_render: 0.0,
            pb_net: (0..MAX_PLAYBACK_WINDOWS).map(|_| None).collect(),
            bills: Default::default(),
            pb_month: (1970, 1),
            msgs: Vec::new(),
            msgs_built: 0.0,
            known_ids: HashSet::new(),
            msg_unread_only: false,
            msg_device: None,
            msg_kind: None,
            sel_msg: None,
            thumbs: HashMap::new(),
            detail_tex: None,
            confirm_clear: false,
            arming: None,
            exit_until: 0.0,
            entry: None,
            alarm_zone: None,
            show_hub: false,
            hub_msg_n: 0,
            add: None,
            dev_form: None,
            toasts: Vec::new(),
            album: Vec::new(),
            album_thumbs: HashMap::new(),
            album_loaded: false,
            job_tx,
            job_rx,
            // The first save encrypts passwords that an older version left readable in state.json.
            dirty: true,
            last_save: now,
            control: None,
            lock: Default::default(),
        };
        if app.screenshot.is_none() {
            app.control = crate::control::Server::start(cc.egui_ctx.clone()).ok();
            app.lock = lock::LockState::at_start(now);
        }
        app.set_month_from(now);
        let cams = app.camera_ids();
        app.show_in_live(&cams);
        if let Some(first) = cams.first() {
            app.pb_cams[0] = Some(*first);
        }
        app.rebuild_messages(true);
        // For checking other screens: SAFEVIEW_TAB=live|playback|messages|me|lock
        app.tab = match std::env::var("SAFEVIEW_TAB").as_deref() {
            Ok("live") => Tab::Live,
            Ok("playback") => Tab::Playback,
            Ok("bills") => Tab::Bills,
            Ok("messages") => {
                app.sel_msg = app.msgs.first().map(|m| m.id.clone());
                Tab::Messages
            }
            Ok("me") => Tab::Me,
            Ok("lock") if app.screenshot.is_some() => {
                app.lock.locked = true;
                Tab::Home
            }
            _ => Tab::Home,
        };
        app
    }

    // ------------------------------------------------------------ helpers

    fn device(&self, id: u32) -> Option<&Device> {
        self.saved.devices.iter().find(|d| d.id == id)
    }

    fn camera_ids(&self) -> Vec<u32> {
        self.saved.devices.iter().filter(|d| d.is_camera()).map(|d| d.id).collect()
    }

    fn hub_id(&self) -> Option<u32> {
        self.saved.devices.iter().find(|d| d.kind == DeviceKind::AlarmHub).map(|d| d.id)
    }

    fn toast(&mut self, text: impl Into<String>, color: Color32) {
        self.toasts.push(Toast { text: text.into(), color, until: self.now + 4.0 });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    /// Put these cameras in live view, choosing the window division that fits them.
    fn show_in_live(&mut self, ids: &[u32]) {
        let ids: Vec<u32> = ids.iter().copied().take(MAX_LIVE_WINDOWS).collect();
        self.layout = layout_for(ids.len(), MAX_LIVE_WINDOWS);
        self.windows = vec![None; MAX_LIVE_WINDOWS];
        for (i, id) in ids.iter().enumerate() {
            self.windows[i] = Some(*id);
        }
        self.zoom = vec![(1.0, vec2(0.5, 0.5)); MAX_LIVE_WINDOWS];
        self.sel_win = 0;
        self.full_win = None;
    }

    fn open_playback(&mut self, id: u32, at: f64) {
        self.pb_layout = 1;
        self.pb_cams = vec![None; MAX_PLAYBACK_WINDOWS];
        self.pb_cams[0] = Some(id);
        self.pb_sel = 0;
        self.pb_time = at.min(self.now);
        self.pb_playing = true;
        self.pb_last_render = 0.0;
        self.set_month_from(self.pb_time);
        self.tab = Tab::Playback;
    }

    fn set_month_from(&mut self, lsec: f64) {
        use chrono::Datelike;
        if let Some(d) = chrono::DateTime::from_timestamp(lsec as i64, 0) {
            self.pb_month = (d.year(), d.month());
        }
    }

    fn render_cam(&self, d: &Device, lsec: f64, size: [usize; 2]) -> ColorImage {
        let (pan, tilt) = self.pan.get(&d.id).copied().unwrap_or((0.0, 0.0));
        scene::render(&scene::SceneParams { scene: d.scene(), seed: d.seed(), lsec, pan, tilt }, size[0], size[1])
    }

    fn rebuild_messages(&mut self, first: bool) {
        let now = self.now as i64;
        self.msgs = build_messages(&self.saved, now);
        let mut fresh = Vec::new();
        for m in &self.msgs {
            if !self.known_ids.contains(&m.id) {
                if !first && m.at as f64 >= self.started - 2.0 && m.kind.is_camera_event() {
                    fresh.push(m.text.clone());
                }
                self.known_ids.insert(m.id.clone());
            }
        }
        if self.saved.settings.notifications && !self.saved.settings.silenced {
            for t in fresh {
                self.toast(t, ORANGE);
            }
        }
        self.msgs_built = self.now;
    }

    fn unread_count(&self) -> usize {
        self.msgs.iter().filter(|m| !m.read).count()
    }

    fn save_png(&mut self, img: &ColorImage, prefix: &str) {
        let dir = album_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{prefix}-{}.png", fmt_time(self.now as i64, "%Y%m%d-%H%M%S")));
        match to_rgba(img) {
            Some(buf) if buf.save(&path).is_ok() => {
                self.toast("Captured. Saved to Pictures and Videos.", GREEN);
                self.album_loaded = false;
            }
            _ => self.toast("Capturing failed.", ACCENT),
        }
    }

    fn push_hub_msg(&mut self, kind: EventKind, text: String) {
        let Some(hub) = self.hub_id() else { return };
        self.hub_msg_n += 1;
        let at = self.now as i64;
        self.saved.hub_messages.push(StoredMsg { id: format!("hub-{at}-{}", self.hub_msg_n), device_id: hub, kind, at, text });
        let oldest = at - MESSAGE_DAYS * 86400;
        self.saved.hub_messages.retain(|m| m.at >= oldest);
        self.dirty = true;
        self.rebuild_messages(false);
    }

    fn start_arming(&mut self, mode: HubMode) {
        if self.arming.is_none() {
            self.arming = Some((mode, self.now + ARMING_SECS));
        }
    }

    fn silence_alarm(&mut self) {
        self.alarm_zone = None;
        self.toast("Alarm silenced.", MUTED);
        self.push_hub_msg(EventKind::Silenced, "Alarm silenced".into());
    }

    fn trigger_zone(&mut self, i: usize) {
        let mode = self.saved.hub.mode;
        let Some(z) = self.saved.hub.zones.get(i).cloned() else { return };
        if !zone_alarms(mode, &z) {
            let why = if z.bypassed { "bypassed" } else if mode == HubMode::Disarmed { "disarmed" } else { "not armed in Stay mode" };
            self.toast(format!("{} triggered ({why}). No alarm.", z.name), MUTED);
            return;
        }
        if z.ztype != ZoneType::Fire24h && self.now < self.exit_until {
            self.toast(format!("{} triggered during exit delay. No alarm.", z.name), MUTED);
            return;
        }
        if z.ztype == ZoneType::Delayed && self.entry.is_none() && self.alarm_zone.is_none() && self.saved.hub.entry_delay > 0 {
            self.entry = Some((i, self.now + self.saved.hub.entry_delay as f64));
            self.toast(format!("Entry delay {} s: disarm now.", self.saved.hub.entry_delay), ORANGE);
            return;
        }
        self.raise_alarm(i);
    }

    fn raise_alarm(&mut self, i: usize) {
        self.entry = None;
        self.alarm_zone = Some(i);
        let name = self.saved.hub.zones.get(i).map(|z| z.name.clone()).unwrap_or_default();
        let text = format!("Zone {} alarm: {}", i + 1, name);
        self.toast(text.clone(), ACCENT);
        self.push_hub_msg(EventKind::ZoneAlarm, text);
    }

    fn status_of(&self, d: &Device) -> (bool, String) {
        match &d.kind {
            DeviceKind::NetCamera { .. } => match self.netcams.get(&d.id).and_then(|n| n.status.clone()) {
                Some(Ok(())) => (true, "Online".into()),
                Some(Err(e)) => (false, e),
                None => (false, "Connecting…".into()),
            },
            _ => (true, "Online".into()),
        }
    }

    /// Draws a picture (or a message) letterboxed into `rect`.
    fn paint_video(&self, ui: &Ui, rect: Rect, tex: Option<&TextureHandle>, uv: Rect, empty_text: &str) {
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0.0, VIDEO_BG);
        match tex {
            Some(t) => {
                let [w, h] = t.size();
                let a = w as f32 / h.max(1) as f32 * (uv.width() / uv.height().max(0.001));
                let r = if rect.width() / rect.height() > a {
                    Rect::from_center_size(rect.center(), vec2(rect.height() * a, rect.height()))
                } else {
                    Rect::from_center_size(rect.center(), vec2(rect.width(), rect.width() / a))
                };
                p.image(t.id(), r, uv, Color32::WHITE);
            }
            None => {
                p.text(rect.center(), Align2::CENTER_CENTER, empty_text, FontId::proportional(13.0), Color32::from_gray(150));
            }
        }
    }

    // ------------------------------------------------------------ per-frame updates

    fn set_live(&mut self, ctx: &egui::Context, id: u32, img: Arc<ColorImage>) {
        match self.live_tex.get_mut(&id) {
            Some(t) => t.set(img.clone(), TextureOptions::LINEAR),
            None => {
                let t = ctx.load_texture(format!("live{id}"), img.clone(), TextureOptions::LINEAR);
                self.live_tex.insert(id, t);
            }
        }
        self.live_img.insert(id, img);
    }

    fn update_netcams(&mut self, ctx: &egui::Context) {
        let mut wanted = HashSet::new();
        let net_devs: Vec<Device> = self.saved.devices.iter().filter(|d| matches!(d.kind, DeviceKind::NetCamera { .. })).cloned().collect();
        for d in net_devs {
            if let DeviceKind::NetCamera { host, user, password, channel, path } = &d.kind {
                wanted.insert(d.id);
                let key = format!("{host}|{user}|{password}|{channel}|{path}");
                if self.netcams.get(&d.id).map_or(true, |n| n.key != key) {
                    if let Some(old) = self.netcams.remove(&d.id) {
                        old.stop.store(true, Ordering::Relaxed);
                    }
                    let stop = Arc::new(AtomicBool::new(false));
                    let video = Arc::new(AtomicBool::new(false));
                    let hd = Arc::new(AtomicBool::new(self.hd));
                    netcam::spawn(
                        netcam::CamConfig { video: video.clone(), hd: hd.clone(), device_id: d.id, host: host.clone(), user: user.clone(), password: password.clone(), channel: *channel, path: path.clone() },
                        self.net_tx.clone(),
                        stop.clone(),
                    );
                    self.netcams.insert(d.id, NetCam { stop, video, hd, status: None, key });
                }
            }
        }
        let gone: Vec<u32> = self.netcams.keys().filter(|k| !wanted.contains(k)).copied().collect();
        for id in gone {
            if let Some(n) = self.netcams.remove(&id) {
                n.stop.store(true, Ordering::Relaxed);
            }
        }
        // Cameras on screen in Live View play video; the rest send a still picture each second.
        let on_screen: HashSet<u32> = if self.tab == Tab::Live {
            match self.full_win {
                Some(w) => self.windows.get(w).copied().flatten().into_iter().collect(),
                None => self.windows.iter().take(self.layout).flatten().copied().collect(),
            }
        } else {
            HashSet::new()
        };
        for (id, n) in &self.netcams {
            n.video.store(on_screen.contains(id), Ordering::Relaxed);
            n.hd.store(self.hd, Ordering::Relaxed);
        }
        // Only the newest picture of each camera needs drawing.
        let mut newest: HashMap<u32, ColorImage> = HashMap::new();
        while let Ok(f) = self.net_rx.try_recv() {
            let Some(n) = self.netcams.get_mut(&f.device_id) else { continue };
            match f.result {
                Ok(img) => {
                    n.status = Some(Ok(()));
                    newest.insert(f.device_id, img);
                }
                Err(e) => n.status = Some(Err(e)),
            }
        }
        for (id, img) in newest {
            self.set_live(ctx, id, Arc::new(img));
        }
    }

    fn update_state(&mut self, ctx: &egui::Context) {
        let prev = self.now;
        self.now = now_lsec();
        let dt = (self.now - prev).clamp(0.0, 0.5);

        self.update_netcams(ctx);

        // Demo cameras: draw a new picture every interval.
        if self.now - self.last_render >= LIVE_FRAME_INTERVAL {
            self.last_render = self.now;
            let size = if self.hd { HD_SIZE } else { BASIC_SIZE };
            let demos: Vec<Device> = self.saved.devices.iter().filter(|d| d.is_demo()).cloned().collect();
            for d in demos {
                let img = Arc::new(self.render_cam(&d, self.now, size));
                self.set_live(ctx, d.id, img);
            }
        }

        // Local recording: keep frames at a steady rate, stop at the cap.
        let mut finish = false;
        if let Some(rec) = &mut self.recording {
            if self.now - rec.last >= 1.0 / RECORD_FPS {
                rec.last = self.now;
                if let Some(img) = self.live_img.get(&rec.device_id) {
                    rec.frames.push((**img).clone());
                }
            }
            finish = self.now - rec.started >= RECORD_MAX_SECS;
        }
        if finish {
            self.stop_recording();
        }

        self.update_playback(ctx, dt);
        self.update_hub();

        if self.now - self.msgs_built >= 2.0 {
            self.rebuild_messages(false);
        }
        while let Ok(t) = self.job_rx.try_recv() {
            let ok = !t.starts_with("Failed");
            self.toast(t, if ok { GREEN } else { ACCENT });
            self.album_loaded = false;
        }
        self.toasts.retain(|t| t.until > self.now);

        if self.dirty && self.screenshot.is_none() && self.now - self.last_save > 1.0 {
            store_saved(&self.saved);
            self.dirty = false;
            self.last_save = self.now;
        }
    }

    fn update_hub(&mut self) {
        if let Some((mode, at)) = self.arming {
            if self.now >= at {
                self.arming = None;
                self.saved.hub.mode = mode;
                self.saved.hub.last_change = self.now as i64;
                self.dirty = true;
                match mode {
                    HubMode::Disarmed => {
                        self.alarm_zone = None;
                        self.entry = None;
                        self.exit_until = 0.0;
                        self.toast("Disarmed.", GREEN);
                        self.push_hub_msg(EventKind::Disarmed, "Disarmed".into());
                    }
                    HubMode::Away => {
                        self.exit_until = self.now + self.saved.hub.exit_delay as f64;
                        self.toast("Armed.", GREEN);
                        self.push_hub_msg(EventKind::Armed, "Armed in Away mode".into());
                    }
                    HubMode::Stay => {
                        self.exit_until = 0.0;
                        self.toast("Armed.", GREEN);
                        self.push_hub_msg(EventKind::Armed, "Armed in Home mode".into());
                    }
                }
            }
        }
        if let Some((zone, until)) = self.entry {
            if self.saved.hub.mode == HubMode::Disarmed {
                self.entry = None;
            } else if self.now >= until {
                self.raise_alarm(zone);
            }
        }
    }

    fn stop_recording(&mut self) {
        let Some(rec) = self.recording.take() else { return };
        if rec.frames.len() < 2 {
            self.toast("Too short recorded video.", ACCENT);
            return;
        }
        let dir = album_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("rec-{}.gif", fmt_time(self.now as i64, "%Y%m%d-%H%M%S")));
        let tx = self.job_tx.clone();
        let secs = (rec.frames.len() as f64 / RECORD_FPS).round();
        self.toast("Saving the recording…", MUTED);
        std::thread::spawn(move || {
            let r = (|| -> Result<(), String> {
                use image::codecs::gif::{GifEncoder, Repeat};
                let file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
                let mut enc = GifEncoder::new_with_speed(file, 10);
                enc.set_repeat(Repeat::Infinite).map_err(|e| e.to_string())?;
                let size = rec.frames[0].size;
                let delay = image::Delay::from_numer_denom_ms((1000.0 / RECORD_FPS) as u32, 1);
                for f in rec.frames.iter().filter(|f| f.size == size) {
                    let buf = to_rgba(f).ok_or("bad frame")?;
                    enc.encode_frame(image::Frame::from_parts(buf, 0, 0, delay)).map_err(|e| e.to_string())?;
                }
                Ok(())
            })();
            let _ = tx.send(match r {
                Ok(()) => format!("Recording saved ({secs} s) to Pictures and Videos."),
                Err(e) => format!("Failed to save the recording: {e}"),
            });
        });
    }

    // ------------------------------------------------------------ frame parts

    fn ui_nav(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("nav")
            .exact_width(210.0)
            .resizable(false)
            .frame(Frame::default().fill(CARD).inner_margin(14.0).stroke(Stroke::new(1.0_f32, LINE)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(r, 9.0, ACCENT);
                    p.circle_stroke(r.center(), 9.0, Stroke::new(2.5_f32, Color32::WHITE));
                    p.circle_filled(r.center(), 3.5, Color32::WHITE);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("SafeView").size(18.0).strong().color(TEXT));
                        ui.label(RichText::new(&self.saved.settings.profile_name).size(12.0).color(MUTED));
                    });
                });
                ui.add_space(18.0);
                let unread = self.unread_count();
                let items = [
                    (Tab::Home, "🏠", "Home"),
                    (Tab::Live, "📹", "Live View"),
                    (Tab::Playback, "⏪", "Playback"),
                    (Tab::Bills, "🧾", "Bills"),
                    (Tab::Messages, "🔔", "Messages"),
                    (Tab::Me, "👤", "Me"),
                ];
                for (tab, icon, label) in items {
                    let selected = self.tab == tab;
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                    let p = ui.painter();
                    if selected {
                        p.rect_filled(rect, 8.0, PINK);
                    } else if resp.hovered() {
                        p.rect_filled(rect, 8.0, Color32::from_gray(245));
                    }
                    let col = if selected { ACCENT } else { TEXT };
                    p.text(rect.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, icon, FontId::proportional(17.0), col);
                    p.text(rect.left_center() + vec2(42.0, 0.0), Align2::LEFT_CENTER, label, FontId::proportional(15.0), col);
                    if tab == Tab::Messages && unread > 0 {
                        let txt = if unread > 99 { "99+".to_string() } else { unread.to_string() };
                        let c = rect.right_center() - vec2(22.0, 0.0);
                        p.rect_filled(Rect::from_center_size(c, vec2(14.0 + txt.len() as f32 * 6.0, 18.0)), 9.0, ACCENT);
                        p.text(c, Align2::CENTER_CENTER, txt, FontId::proportional(11.0), Color32::WHITE);
                    }
                    if resp.clicked() {
                        self.tab = tab;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    self.ui_lock_now(ui);
                    if self.hub_id().is_some() {
                        let (c, t) = match (self.alarm_zone.is_some(), self.saved.hub.mode) {
                            (true, _) => (ACCENT, "Alarm!"),
                            (_, HubMode::Disarmed) => (MUTED, "Disarmed"),
                            (_, HubMode::Away) => (GREEN, "Away armed"),
                            (_, HubMode::Stay) => (BLUE, "Stay armed"),
                        };
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 5.0, c);
                            ui.label(RichText::new(format!("Alarm hub: {t}")).size(12.0).color(MUTED));
                        });
                    }
                    ui.label(RichText::new(fmt_time(self.now as i64, "%a %d %b  %H:%M:%S")).size(12.0).color(MUTED));
                });
            });
    }

    fn ui_overlays(&mut self, ctx: &egui::Context) {
        if let Some(z) = self.alarm_zone {
            let name = self.saved.hub.zones.get(z).map(|z| z.name.clone()).unwrap_or_default();
            egui::TopBottomPanel::top("alarm_banner").frame(Frame::default().fill(ACCENT).inner_margin(10.0)).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("🚨  Alarm: Zone {} · {}", z + 1, name)).size(15.0).strong().color(Color32::WHITE));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Disarm").clicked() {
                            self.start_arming(HubMode::Disarmed);
                        }
                        if ui.button("Silence Alarm").clicked() {
                            self.silence_alarm();
                        }
                    });
                });
            });
        }
        let toasts: Vec<(String, Color32)> = self.toasts.iter().map(|t| (t.text.clone(), t.color)).collect();
        if !toasts.is_empty() {
            egui::Area::new(Id::new("toasts")).anchor(Align2::RIGHT_TOP, vec2(-18.0, 18.0)).order(egui::Order::Foreground).show(ctx, |ui| {
                for (t, c) in toasts {
                    Frame::default()
                        .fill(CARD)
                        .corner_radius(10.0)
                        .inner_margin(12.0)
                        .stroke(Stroke::new(1.0_f32, LINE))
                        .shadow(egui::epaint::Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(30) })
                        .show(ui, |ui| {
                            ui.set_max_width(320.0);
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                                ui.painter().circle_filled(r.center(), 4.0, c);
                                ui.label(RichText::new(t).color(TEXT));
                            });
                        });
                    ui.add_space(6.0);
                }
            });
        }
    }

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot.clone() else { return };
        self.frames += 1;
        if self.frames >= 120 && !self.shot_requested {
            self.shot_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        let shots: Vec<Arc<ColorImage>> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None })
                .collect()
        });
        if let Some(img) = shots.first() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match to_rgba(img) {
                Some(buf) => {
                    if let Err(e) = buf.save(&path) {
                        eprintln!("could not save screenshot: {e}");
                    }
                }
                None => eprintln!("could not read the screenshot"),
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl App {
    fn ui_unlocked(&mut self, ctx: &egui::Context) {
        self.ui_overlays(ctx);
        self.ui_nav(ctx);
        match self.tab {
            Tab::Live => self.ui_live_side(ctx),
            Tab::Playback => self.ui_playback_side(ctx),
            Tab::Messages => self.ui_messages_detail(ctx),
            _ => {}
        }
        egui::CentralPanel::default().frame(Frame::default().fill(BG).inner_margin(18.0)).show(ctx, |ui| match self.tab {
            Tab::Home => self.ui_home(ui),
            Tab::Live => self.ui_live(ui),
            Tab::Playback => self.ui_playback(ui),
            Tab::Bills => self.ui_bills(ui),
            Tab::Messages => self.ui_messages(ui, ctx),
            Tab::Me => self.ui_me(ui, ctx),
        });
        self.ui_dialogs(ctx);
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.update_state(ctx);
        self.update_lock(ctx);
        self.handle_control(ctx);
        if self.lock.locked {
            self.ui_lock(ctx);
        } else {
            self.ui_unlocked(ctx);
        }
        self.handle_screenshot(ctx);
        if self.screenshot.is_some() {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(33));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        for n in self.netcams.values() {
            n.stop.store(true, Ordering::Relaxed);
        }
        if self.screenshot.is_none() {
            store_saved(&self.saved);
        }
    }
}
