//! The window: Map, Live, Playback, Bills, Messages, Cameras (`Tab::Home`) and Settings (`Tab::Me`).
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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};

mod bills_tab;
mod control;
mod dialogs;
mod home;
mod icons;
mod live;
mod lock;
mod look;
mod map;
mod me;
mod messages;
mod playback;
use look::{primary, ACCENT, ACCENT_INK, BAD, BG, BLUE, CARD, GREEN, LINE, MUTED, ON_ACCENT, ORANGE, PINK, PURPLE, TEXT, VIDEO_BG};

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
const VIDEO_STARTS_PER_SEC: usize = 4;

pub fn now_lsec() -> f64 {
    chrono::Local::now().naive_local().and_utc().timestamp_millis() as f64 / 1000.0
}

fn fmt_time(lsec: i64, f: &str) -> String {
    chrono::DateTime::from_timestamp(lsec, 0)
        .map(|d| d.naive_utc().format(f).to_string())
        .unwrap_or_default()
}

pub const LOGO: &[u8] = include_bytes!("../assets/vigil-icon.png");

fn logo_picture() -> ColorImage {
    let img = image::load_from_memory(LOGO).expect("the built-in logo is a PNG").to_rgba8();
    ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw())
}

/// The map file the app was started with, if any.
pub fn map_argument() -> Option<PathBuf> {
    std::env::args_os().nth(1).map(PathBuf::from).filter(|p| p.extension().is_some_and(|e| e == "vigilmap"))
}

/// A file name that is not taken yet: two captures in one second must not replace each other.
fn free_name(dir: &std::path::Path, stem: &str, ext: &str) -> PathBuf {
    (1..)
        .map(|n| dir.join(if n == 1 { format!("{stem}.{ext}") } else { format!("{stem}-{n}.{ext}") }))
        .find(|p| !p.exists() && !p.with_extension(format!("{ext}.part")).exists())
        .expect("some number is free")
}

/// Writes under another name first, so that a half-written file never looks finished.
fn write_file(path: &std::path::Path, write: impl FnOnce(&mut std::io::BufWriter<std::fs::File>) -> Result<(), String>) -> Result<(), String> {
    let part = path.with_extension(format!("{}.part", path.extension().unwrap_or_default().to_string_lossy()));
    let done = (|| {
        let mut f = std::io::BufWriter::new(std::fs::File::create(&part).map_err(|e| e.to_string())?);
        write(&mut f)?;
        std::io::Write::flush(&mut f).map_err(|e| e.to_string())?;
        drop(f);
        std::fs::rename(&part, path).map_err(|e| e.to_string())
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/// First bytes of a certificate's fingerprint, as recorders and browsers write them.
fn short_print(print: &str) -> String {
    let pairs: Vec<String> = print.as_bytes().chunks(2).take(10).map(|c| String::from_utf8_lossy(c).to_uppercase()).collect();
    pairs.join(":")
}

fn full_uv() -> Rect {
    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))
}

fn kind_color(k: EventKind) -> Color32 {
    match k {
        EventKind::Human => ORANGE,
        EventKind::Vehicle => BLUE,
        EventKind::Motion => PURPLE,
        EventKind::ZoneAlarm => BAD,
        EventKind::Armed => GREEN,
        EventKind::Disarmed | EventKind::Silenced => MUTED,
    }
}

fn to_rgba(img: &ColorImage) -> Option<image::RgbaImage> {
    let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| [c.r(), c.g(), c.b(), 255]).collect();
    image::RgbaImage::from_raw(img.size[0] as u32, img.size[1] as u32, bytes)
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Map,
    Home,
    Live,
    Playback,
    Bills,
    Messages,
    Me,
}

/// The menu, in the order of its number keys. Settings sits at the bottom.
const MENU: [(Tab, &[&[(f32, f32)]], &str); 6] = [
    (Tab::Map, icons::MAP, "Map"),
    (Tab::Live, icons::WALL, "Live"),
    (Tab::Playback, icons::BACK, "Playback"),
    (Tab::Bills, icons::BILL, "Bills"),
    (Tab::Messages, icons::BELL, "Messages"),
    (Tab::Home, icons::CAM, "Cameras"),
];

fn nav_item(ui: &mut Ui, lines: &[&[(f32, f32)]], label: &str, hint: &str, selected: bool, badge: usize) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(72.0, 56.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, 14.0, PINK);
    } else if resp.hovered() || resp.has_focus() {
        p.rect_filled(rect, 14.0, look::SOFT);
    }
    let color = if selected { ACCENT_INK } else { MUTED };
    look::icon(p, lines, rect.center_top() + vec2(0.0, 19.0), 22.0, color);
    p.text(rect.center_top() + vec2(0.0, 42.0), Align2::CENTER_CENTER, label, look::bold(13.0), color);
    if badge > 0 {
        let txt = if badge > 99 { "99+".to_string() } else { badge.to_string() };
        let c = rect.center_top() + vec2(17.0, 12.0);
        p.rect_filled(Rect::from_center_size(c, vec2(11.0 + txt.len() as f32 * 6.0, 17.0)), 8.5, ACCENT);
        p.text(c, Align2::CENTER_CENTER, txt, look::bold(11.0), ON_ACCENT);
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label));
    resp.on_hover_text(hint).clicked()
}

struct Toast {
    text: String,
    color: Color32,
    until: f64,
}

/// Frames go to the encoder as they come: a minute of them in memory would be over 1 GB.
struct Recording {
    device_id: u32,
    to_encoder: mpsc::SyncSender<Arc<ColorImage>>,
    frames: u32,
    started: f64,
    last: f64,
}

/// Frames that may wait for a slow computer.
const RECORD_QUEUE: usize = 25;

fn encode_recording(path: &std::path::Path, frames: mpsc::Receiver<Arc<ColorImage>>) -> Result<(), String> {
    use image::codecs::gif::{GifEncoder, Repeat};
    write_file(path, |file| {
        let mut enc = GifEncoder::new_with_speed(file, 10);
        enc.set_repeat(Repeat::Infinite).map_err(|e| e.to_string())?;
        let delay = image::Delay::from_numer_denom_ms((1000.0 / RECORD_FPS) as u32, 1);
        let mut size = None;
        for f in frames {
            let mut buf = to_rgba(&f).ok_or("bad frame")?;
            // The size changes when the picture quality is switched while recording.
            let (w, h) = *size.get_or_insert(buf.dimensions());
            if buf.dimensions() != (w, h) {
                buf = image::imageops::resize(&buf, w, h, image::imageops::FilterType::Triangle);
            }
            enc.encode_frame(image::Frame::from_parts(buf, 0, 0, delay)).map_err(|e| e.to_string())?;
        }
        Ok(())
    })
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
    rtsp_port: String,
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
            rtsp_port: crate::video::RTSP_PORT.to_string(),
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
    zone: String,
    net: Option<(String, String, String, String, String, String)>,
    confirm_delete: bool,
    error: String,
}

struct NetCam {
    stop: Arc<AtomicBool>,
    video: Arc<AtomicBool>,
    hd: Arc<AtomicBool>,
    still_ms: Arc<AtomicU64>,
    /// The last picture came from the video stream, not a still.
    moving: bool,
    status: Option<Result<(), String>>,
    inbox: netcam::Mailbox,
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
    /// Cameras drawn somewhere on this screen.
    visible: HashSet<u32>,
    home_favorites: bool,
    map: map::MapView,
    // live view
    wall: live::Wall,
    /// Pictures per page.
    layout: usize,
    /// Cameras on screen now: this page of the wall, or only the one shown large.
    windows: Vec<Option<u32>>,
    /// The camera shown large, if any.
    viewer: Option<u32>,
    /// Digital zoom of the camera shown large.
    zoom: (f32, Vec2),
    /// Full-quality stream for the camera shown large. The wall always uses the small one.
    hd: bool,
    video_starts: Vec<f64>,
    /// Cameras whose card was drawn in the last frame.
    cards_seen: HashSet<u32>,
    logo: TextureHandle,
    shade: TextureHandle,
    pan: HashMap<u32, (f32, f32)>,
    recording: Option<Recording>,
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
    pb_net: Vec<Option<playback::PbNet>>,
    /// Where the player left `pb_time`; another value there means that somebody moved it.
    pb_clock: f64,
    /// Playing in the last frame.
    pb_ran: bool,
    pb_dragging: bool,
    /// Last time somebody moved `pb_time`, and when to ask the recorder for the new time.
    pb_moved: (f64, f64),
    bills: bills_tab::BillsState,
    pb_month: (i32, u32),
    /// Days with recordings by camera and month, and when the recorder was asked.
    pb_days: HashMap<(u32, i32, u32), (f64, Arc<std::sync::Mutex<Option<std::collections::BTreeSet<u32>>>>)>,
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
    /// Files being written; the app waits for them before it closes.
    jobs: Vec<std::thread::JoinHandle<()>>,
    dirty: bool,
    /// Off when the state file is there but could not be read.
    may_save: bool,
    save_failed: bool,
    last_save: f64,
    /// Orders from the `vigil` command line and MCP server.
    control: Option<crate::control::Server>,
    lock: lock::LockState,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, screenshot: Option<PathBuf>) -> Self {
        look::add_fonts(&cc.egui_ctx);
        look::set_style(&cc.egui_ctx);
        let now = now_lsec();
        let Opened { saved, note, may_save } = if screenshot.is_some() { Opened { saved: Saved::fresh(now as i64), note: None, may_save: false } } else { open_saved(now as i64) };
        // The first look for ffmpeg takes a while; have the answer ready.
        std::thread::spawn(crate::video::ffmpeg_path);
        let (job_tx, job_rx) = mpsc::channel();
        let hd = saved.settings.default_hd;
        let layout = Some(saved.settings.wall_per_page).filter(|n| LAYOUTS.contains(n)).unwrap_or(DEFAULT_LAYOUT);
        let logo = cc.egui_ctx.load_texture("logo", logo_picture(), TextureOptions::LINEAR);
        // Dark at the bottom, behind the camera names.
        let shade = ColorImage { size: [1, 16], pixels: (0..16).map(|i| Color32::from_black_alpha(i * 13)).collect() };
        let shade = cc.egui_ctx.load_texture("shade", shade, TextureOptions::LINEAR);
        let mut app = App {
            saved,
            tab: Tab::Live,
            screenshot,
            frames: 0,
            shot_requested: false,
            now,
            started: now,
            last_render: 0.0,
            live_tex: HashMap::new(),
            live_img: HashMap::new(),
            netcams: HashMap::new(),
            visible: HashSet::new(),
            home_favorites: false,
            map: Default::default(),
            wall: Default::default(),
            layout,
            windows: vec![None; MAX_LIVE_WINDOWS],
            viewer: None,
            zoom: live::NO_ZOOM,
            hd,
            video_starts: Vec::new(),
            cards_seen: HashSet::new(),
            logo,
            shade,
            pan: HashMap::new(),
            recording: None,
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
            pb_clock: now - 3600.0,
            pb_ran: false,
            pb_dragging: false,
            pb_moved: (0.0, 0.0),
            bills: Default::default(),
            pb_month: (1970, 1),
            pb_days: HashMap::new(),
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
            jobs: Vec::new(),
            // The first save encrypts passwords that an older version left readable in state.json.
            dirty: true,
            may_save,
            save_failed: false,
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
        app.saved.forget_old(now as i64);
        app.rebuild_messages(true);
        // For checking other screens: SAFEVIEW_TAB=map|home|playback|bills|messages|me|lock
        app.tab = match std::env::var("SAFEVIEW_TAB").as_deref() {
            Ok("map") => Tab::Map,
            Ok("home") => Tab::Home,
            Ok("playback") => Tab::Playback,
            Ok("bills") => Tab::Bills,
            Ok("messages") => {
                app.sel_msg = app.msgs.first().map(|m| m.id.clone());
                Tab::Messages
            }
            Ok("me") => Tab::Me,
            Ok("lock") if app.screenshot.is_some() => {
                app.lock.locked = true;
                Tab::Live
            }
            _ => Tab::Live,
        };
        app.load_map();
        if let Some(note) = note {
            app.toast_for(note, BAD, 60.0);
        }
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
        self.toast_for(text, color, 4.0);
    }

    fn toast_for(&mut self, text: impl Into<String>, color: Color32, secs: f64) {
        self.toasts.push(Toast { text: text.into(), color, until: self.now + secs });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    /// The person agreed to the certificate that the recorder at this address shows.
    fn trust_recorder(&mut self, host: &str) {
        let host = crate::video::bare_host(host).to_ascii_lowercase();
        let Some(print) = netcam::offered(&host) else { return };
        netcam::trust(&host, &print);
        self.saved.trusted.insert(host.clone(), print);
        self.dirty = true;
        // Its cameras connect anew in the next frame.
        for d in &self.saved.devices {
            if matches!(&d.kind, DeviceKind::NetCamera { host: h, .. } if crate::video::bare_host(h).eq_ignore_ascii_case(&host)) {
                if let Some(n) = self.netcams.remove(&d.id) {
                    n.stop.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    /// Show these cameras in Live: one opens large, several fill the wall.
    fn show_in_live(&mut self, ids: &[u32]) {
        self.wall.only = None;
        self.wall.zone.clear();
        self.wall.page = 0;
        self.close_viewer();
        match ids {
            [one] => self.open_viewer(*one),
            _ if ids.len() < self.camera_ids().len() => self.wall.only = Some(ids.to_vec()),
            _ => {}
        }
        self.arrange_wall();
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

    /// `at` is when the picture was taken, which for a recording is not now.
    fn save_png(&mut self, img: Arc<ColorImage>, prefix: &str, at: f64) {
        let dir = album_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = free_name(&dir, &format!("{prefix}-{}", fmt_time(at as i64, "%Y%m%d-%H%M%S")), "png");
        // Take the name at once: the file itself comes a moment later.
        let _ = std::fs::File::create(path.with_extension("png.part"));
        self.run_job(move || {
            let r = to_rgba(&img).ok_or_else(|| "bad picture".to_string()).and_then(|b| write_file(&path, |f| b.write_to(f, image::ImageFormat::Png).map_err(|e| e.to_string())));
            match r {
                Ok(()) => "Captured. Saved to Pictures and Videos.".into(),
                Err(e) => format!("Failed to save the picture: {e}"),
            }
        });
    }

    /// Does slow work off the screen; what it answers is shown as a message.
    fn run_job(&mut self, job: impl FnOnce() -> String + Send + 'static) {
        let tx = self.job_tx.clone();
        self.jobs.retain(|j| !j.is_finished());
        self.jobs.push(std::thread::spawn(move || {
            let _ = tx.send(job());
        }));
    }

    fn save_state(&mut self) {
        self.last_save = self.now;
        if !self.may_save {
            self.dirty = false;
            return;
        }
        match store_saved(&self.saved) {
            Ok(()) => {
                self.dirty = false;
                if std::mem::take(&mut self.save_failed) {
                    self.toast("Settings are saved again.", GREEN);
                }
            }
            // Still dirty: it is tried again.
            Err(e) => {
                if !std::mem::replace(&mut self.save_failed, true) {
                    self.toast_for(format!("The settings could not be saved: {e}"), BAD, 20.0);
                }
            }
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
        self.toast(text.clone(), BAD);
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
        for d in &self.saved.devices {
            if let DeviceKind::NetCamera { host, user, password, channel, rtsp_port, path } = &d.kind {
                wanted.insert(d.id);
                let key = format!("{host}|{user}|{password}|{channel}|{rtsp_port}|{path}");
                if self.netcams.get(&d.id).map_or(true, |n| n.key != key) {
                    if let Some(old) = self.netcams.remove(&d.id) {
                        old.stop.store(true, Ordering::Relaxed);
                    }
                    let stop = Arc::new(AtomicBool::new(false));
                    let video = Arc::new(AtomicBool::new(false));
                    let hd = Arc::new(AtomicBool::new(false));
                    let still_ms = Arc::new(AtomicU64::new(netcam::REFRESH_MS));
                    let inbox = netcam::Mailbox::default();
                    let (ctx, rate) = (ctx.clone(), still_ms.clone());
                    // A camera nobody looks at does not redraw the window.
                    let wake = move || {
                        if rate.load(Ordering::Relaxed) == netcam::REFRESH_MS {
                            ctx.request_repaint();
                        }
                    };
                    netcam::spawn(
                        netcam::CamConfig { video: video.clone(), hd: hd.clone(), still_ms: still_ms.clone(), host: host.clone(), user: user.clone(), password: password.clone(), channel: *channel, rtsp_port: *rtsp_port, path: path.clone() },
                        inbox.clone(),
                        stop.clone(),
                        wake,
                    );
                    self.netcams.insert(d.id, NetCam { stop, video, hd, still_ms, moving: false, status: None, inbox, key });
                }
            }
        }
        let gone: Vec<u32> = self.netcams.keys().filter(|k| !wanted.contains(k)).copied().collect();
        for id in gone {
            if let Some(n) = self.netcams.remove(&id) {
                n.stop.store(true, Ordering::Relaxed);
            }
        }
        // Cameras on screen in Live, and the one picked on the map, play video; the rest send a still picture now and then.
        // The grid always uses the small stream, only the camera shown large may use the full one.
        let on_screen: Vec<u32> = match self.tab {
            _ if self.lock.locked => Vec::new(),
            Tab::Live => self.windows.iter().flatten().copied().collect(),
            Tab::Map => self.map.selected().into_iter().collect(),
            _ => Vec::new(),
        };
        let now = self.now;
        self.video_starts.retain(|t| (0.0..1.0).contains(&(now - t)));
        for (id, n) in &self.netcams {
            if !on_screen.contains(id) {
                n.video.store(false, Ordering::Relaxed);
            }
            let hd = self.hd && self.viewer == Some(*id);
            n.hd.store(hd, Ordering::Relaxed);
            let still = if on_screen.contains(id) || self.cards_seen.contains(id) { netcam::REFRESH_MS } else { netcam::BACKGROUND_MS };
            n.still_ms.store(still, Ordering::Relaxed);
        }
        self.visible = std::mem::take(&mut self.cards_seen);
        self.visible.extend(&on_screen);
        // Start a few videos at a time, so the recorder and this computer aren't hit by twenty at once.
        for id in &on_screen {
            let Some(n) = self.netcams.get(id) else { continue };
            if !n.video.load(Ordering::Relaxed) && self.video_starts.len() < VIDEO_STARTS_PER_SEC {
                n.video.store(true, Ordering::Relaxed);
                self.video_starts.push(now);
            }
        }
        let mut newest = Vec::new();
        for (id, n) in &mut self.netcams {
            let news = std::mem::take(&mut *crate::video::lock(&n.inbox));
            if news.status.is_some() {
                n.status = news.status;
            }
            if let Some(p) = news.picture {
                n.moving = p.video;
                newest.push((*id, p.img));
            }
        }
        for (id, img) in newest {
            self.set_live(ctx, id, Arc::new(img));
        }
    }

    /// The computer's clock was set back: what waits for a time must not wait until it comes round again.
    fn clock_went_back(&mut self, by: f64) {
        for t in [&mut self.last_render, &mut self.last_save, &mut self.msgs_built, &mut self.pb_last_render, &mut self.exit_until, &mut self.pb_moved.0, &mut self.pb_moved.1] {
            *t -= by;
        }
        self.toasts.iter_mut().for_each(|t| t.until -= by);
        if let Some(r) = &mut self.recording {
            r.started -= by;
            r.last -= by;
        }
        if let Some((_, at)) = &mut self.arming {
            *at -= by;
        }
        if let Some((_, until)) = &mut self.entry {
            *until -= by;
        }
        self.wall.clock_went_back(by);
        self.lock.clock_went_back(by);
    }

    fn update_state(&mut self, ctx: &egui::Context) {
        let prev = self.now;
        self.now = now_lsec();
        if self.now < prev - 1.0 {
            self.clock_went_back(prev - self.now);
        }
        let dt = (self.now - prev).clamp(0.0, 0.5);

        self.arrange_wall();
        self.update_netcams(ctx);

        // Demo cameras on screen: draw a new picture every interval.
        if self.now - self.last_render >= LIVE_FRAME_INTERVAL {
            self.last_render = self.now;
            let demos: Vec<Device> = self.saved.devices.iter().filter(|d| d.is_demo() && (self.visible.contains(&d.id) || !self.live_tex.contains_key(&d.id))).cloned().collect();
            for d in demos {
                let size = if self.hd && self.viewer == Some(d.id) { HD_SIZE } else { BASIC_SIZE };
                let img = Arc::new(self.render_cam(&d, self.now, size));
                self.set_live(ctx, d.id, img);
            }
        }

        // Local recording: pass frames on at a steady rate, stop at the cap.
        let mut finish = false;
        if let Some(rec) = &mut self.recording {
            if self.now - rec.last >= 1.0 / RECORD_FPS {
                rec.last = self.now;
                if let Some(img) = self.live_img.get(&rec.device_id) {
                    // Full only when the encoder is far behind; then this frame is left out.
                    if rec.to_encoder.try_send(img.clone()).is_ok() {
                        rec.frames += 1;
                    }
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
            self.toast(t, if ok { GREEN } else { BAD });
            self.album_loaded = false;
        }
        self.toasts.retain(|t| t.until > self.now);

        if self.dirty && self.screenshot.is_none() && self.now - self.last_save > if self.save_failed { 10.0 } else { 1.0 } {
            self.save_state();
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

    fn start_recording(&mut self, device_id: u32) {
        let dir = album_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = free_name(&dir, &format!("rec-{}", fmt_time(self.now as i64, "%Y%m%d-%H%M%S")), "gif");
        let (to_encoder, frames) = mpsc::sync_channel(RECORD_QUEUE);
        self.recording = Some(Recording { device_id, to_encoder, frames: 0, started: self.now, last: 0.0 });
        self.run_job(move || match encode_recording(&path, frames) {
            Ok(()) => "Recording saved to Pictures and Videos.".into(),
            Err(e) => format!("Failed to save the recording: {e}"),
        });
    }

    fn stop_recording(&mut self) {
        // Letting go of the encoder's queue makes it finish the file.
        if let Some(rec) = self.recording.take() {
            let secs = rec.frames as f64 / RECORD_FPS;
            self.toast(format!("Saving the recording ({secs:.0} s)…"), MUTED);
        }
    }

    // ------------------------------------------------------------ frame parts

    fn ui_nav(&mut self, ctx: &egui::Context) {
        let logo = self.logo.clone();
        egui::SidePanel::left("nav")
            .exact_width(88.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::default().fill(CARD).inner_margin(egui::Margin::symmetric(8, 14)))
            .show(ctx, |ui| {
                let edge = ui.max_rect().expand2(vec2(8.0, 14.0));
                ui.painter().with_clip_rect(edge).vline(edge.right() - 0.5, edge.y_range(), Stroke::new(1.0_f32, LINE));
                ui.spacing_mut().item_spacing.y = 6.0;
                let (r, _) = ui.allocate_exact_size(vec2(72.0, 78.0), Sense::hover());
                ui.painter().image(logo.id(), Rect::from_center_size(r.center_top() + vec2(0.0, 24.0), vec2(48.0, 48.0)), full_uv(), Color32::WHITE);
                ui.painter().text(r.center_top() + vec2(0.0, 63.0), Align2::CENTER_CENTER, "Vigil", look::bold(17.0), TEXT);
                ui.add_space(14.0);
                let unread = self.unread_count();
                for (i, (tab, lines, label)) in MENU.iter().enumerate() {
                    let badge = if *tab == Tab::Messages { unread } else { 0 };
                    if nav_item(ui, lines, label, &format!("{label} (press {})", i + 1), self.tab == *tab, badge) {
                        self.tab = *tab;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    if nav_item(ui, icons::GEAR, "Settings", "Settings", self.tab == Tab::Me, 0) {
                        self.tab = Tab::Me;
                    }
                    if self.lock.enabled {
                        self.ui_lock_now(ui);
                    }
                });
            });
        // Number keys switch screens, unless something is being typed or a window is open.
        if self.add.is_none() && self.dev_form.is_none() && !ctx.wants_keyboard_input() {
            const KEYS: [egui::Key; 6] = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6];
            for (key, (tab, ..)) in KEYS.iter().zip(MENU) {
                if ctx.input(|i| i.modifiers.is_none() && i.key_pressed(*key)) {
                    self.tab = tab;
                }
            }
        }
    }

    fn ui_overlays(&mut self, ctx: &egui::Context) {
        if let Some(z) = self.alarm_zone {
            let name = self.saved.hub.zones.get(z).map(|z| z.name.clone()).unwrap_or_default();
            egui::TopBottomPanel::top("alarm_banner").frame(Frame::default().fill(BAD).inner_margin(10.0)).show(ctx, |ui| {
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
            Tab::Playback => self.ui_playback_side(ctx),
            Tab::Messages => self.ui_messages_detail(ctx),
            _ => {}
        }
        let back = if self.tab == Tab::Live { look::NIGHT } else { BG };
        // The map fills the window up to its edges.
        let margin = if self.tab == Tab::Map { 0.0 } else { 18.0 };
        egui::CentralPanel::default().frame(Frame::default().fill(back).inner_margin(margin)).show(ctx, |ui| match self.tab {
            Tab::Map => self.ui_map(ui),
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

impl App {
    /// How long the picture on the screen stays right. Mouse and keyboard, and still pictures that
    /// arrive, redraw at once in any case. Drawing 30 times a second for nothing costs as much as the video.
    fn next_redraw(&self) -> std::time::Duration {
        const VIDEO: u64 = 33;
        /// Many small videos of 15 pictures a second.
        const WALL: u64 = 50;
        const DEMO: u64 = 100;
        const IDLE: u64 = 250;
        let streams = |id: &u32| self.netcams.get(id).is_some_and(|n| n.moving && n.video.load(Ordering::Relaxed));
        let demo = |id: &u32| self.device(*id).is_some_and(|d| d.is_demo());
        let ms = if self.lock.locked {
            IDLE
        } else if self.tab == Tab::Playback && self.pb_playing {
            if self.pb_shows_recorder() { VIDEO } else { DEMO }
        } else if self.tab == Tab::Playback && self.pb_loading() {
            DEMO
        } else if self.visible.iter().any(streams) {
            if self.viewer.is_some() { VIDEO } else { WALL }
        } else if self.visible.iter().any(demo) || self.recording.is_some() {
            DEMO
        } else {
            IDLE
        };
        std::time::Duration::from_millis(ms)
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
            ctx.request_repaint_after(self.next_redraw());
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        for n in self.netcams.values() {
            n.stop.store(true, Ordering::Relaxed);
        }
        self.pb_net.clear();
        self.stop_recording();
        if self.screenshot.is_none() && self.dirty {
            self.save_state();
        }
        for j in self.jobs.drain(..) {
            let _ = j.join();
        }
    }
}

#[cfg(test)]
mod file_tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vigil-files-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn two_captures_in_one_second_are_two_files() {
        let d = test_dir("names");
        let mut names = Vec::new();
        for _ in 0..3 {
            let p = free_name(&d, "cap-1", "png");
            write_file(&p, |f| std::io::Write::write_all(f, b"x").map_err(|e| e.to_string())).unwrap();
            names.push(p.file_name().unwrap().to_string_lossy().to_string());
        }
        assert_eq!(names, ["cap-1.png", "cap-1-2.png", "cap-1-3.png"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_failed_file_leaves_nothing_behind() {
        let d = test_dir("failed");
        assert!(write_file(&d.join("a.gif"), |_| Err("no".into())).is_err());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_recording_keeps_all_frames_when_the_quality_changes() {
        use image::AnimationDecoder;
        let d = test_dir("gif");
        let (tx, rx) = mpsc::sync_channel(RECORD_QUEUE);
        for size in [[64, 36], [64, 36], [128, 72], [64, 36]] {
            tx.send(Arc::new(ColorImage::new(size, Color32::RED))).unwrap();
        }
        drop(tx);
        let p = d.join("r.gif");
        encode_recording(&p, rx).unwrap();
        let gif = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(std::fs::File::open(&p).unwrap())).unwrap();
        let frames = gif.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 4);
        assert!(frames.iter().all(|f| f.buffer().dimensions() == (64, 36)));
        std::fs::remove_dir_all(d).unwrap();
    }
}
