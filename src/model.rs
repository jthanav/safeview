//! Devices, the alarm hub, event schedules and saved state.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Playback speeds offered by the speed picker (see MECHANICS.md).
pub const SPEEDS: [(f64, &str); 7] = [
    (0.125, "1/8X"),
    (0.25, "1/4X"),
    (0.5, "1/2X"),
    (1.0, "1X"),
    (2.0, "2X"),
    (4.0, "4X"),
    (8.0, "8X"),
];
pub const DEFAULT_SPEED: usize = 3;

/// Pictures per page on the camera wall.
pub const LAYOUTS: [usize; 4] = [4, 9, 16, 20];
pub const DEFAULT_LAYOUT: usize = 9;
pub const MAX_LIVE_WINDOWS: usize = 20;
pub const MAX_PLAYBACK_WINDOWS: usize = 4;
/// Event messages are kept this many days.
pub const MESSAGE_DAYS: i64 = 7;
/// Demo cameras keep recordings this many days.
pub const RECORDING_DAYS: i64 = 30;

/// Rows and columns for `shown` pictures out of `per` on a page. A page that is not
/// the only one keeps its full grid, so pictures don't change size when turning pages.
pub fn wall_grid(per: usize, shown: usize, pages: usize) -> (usize, usize) {
    let full = match per {
        4 => 2,
        9 => 3,
        16 => 4,
        _ => 5,
    };
    if pages > 1 {
        return (per.div_ceil(full), full);
    }
    let cols = (1..=full).find(|c| c * c >= shown).unwrap_or(full);
    (shown.div_ceil(cols).max(1), cols)
}

/// Rows and columns of a playback window division.
pub fn grid_dims(layout: usize) -> (usize, usize) {
    match layout {
        1 => (1, 1),
        _ => (2, 2),
    }
}

pub fn hash64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E3779B97F4A7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(hash64(seed))
    }
    pub fn next(&mut self) -> u64 {
        self.0 = hash64(self.0);
        self.0
    }
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next() % ((hi - lo).max(1) as u64)) as i64
    }
    pub fn f(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub enum DeviceKind {
    DemoCamera { scene: u8, ptz: bool },
    NetCamera {
        host: String,
        user: String,
        password: String,
        channel: u32,
        /// Port of the video; the pictures and settings use the port in `host`.
        #[serde(default = "default_rtsp_port")]
        rtsp_port: u16,
        path: String,
    },
    AlarmHub,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Device {
    pub id: u32,
    pub name: String,
    pub serial: String,
    pub kind: DeviceKind,
    pub favorite: bool,
    pub notify: bool,
}

impl Device {
    pub fn is_camera(&self) -> bool {
        !matches!(self.kind, DeviceKind::AlarmHub)
    }
    pub fn is_demo(&self) -> bool {
        matches!(self.kind, DeviceKind::DemoCamera { .. })
    }
    pub fn seed(&self) -> u64 {
        let mut h = 1469598103934665603u64;
        for b in self.serial.bytes() {
            h = (h ^ b as u64).wrapping_mul(1099511628211);
        }
        h
    }
    pub fn scene(&self) -> u8 {
        match self.kind {
            DeviceKind::DemoCamera { scene, .. } => scene,
            _ => 0,
        }
    }
    pub fn ptz(&self) -> bool {
        matches!(self.kind, DeviceKind::DemoCamera { ptz: true, .. })
    }
    pub fn type_label(&self) -> &'static str {
        match self.kind {
            DeviceKind::DemoCamera { ptz: true, .. } => "PTZ camera (demo)",
            DeviceKind::DemoCamera { .. } => "Camera (demo)",
            DeviceKind::NetCamera { .. } => "Network camera",
            DeviceKind::AlarmHub => "Alarm hub (demo)",
        }
    }
}

pub const SCENE_NAMES: [&str; 5] = ["Driveway", "Front door", "Backyard", "Indoor room", "Street"];

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug, Hash)]
pub enum EventKind {
    Human,
    Vehicle,
    Motion,
    ZoneAlarm,
    Armed,
    Disarmed,
    Silenced,
}

impl EventKind {
    pub fn label(self) -> &'static str {
        match self {
            EventKind::Human => "Human detected",
            EventKind::Vehicle => "Vehicle detected",
            EventKind::Motion => "Motion detection alarm",
            EventKind::ZoneAlarm => "Zone alarm",
            EventKind::Armed => "Armed",
            EventKind::Disarmed => "Disarmed",
            EventKind::Silenced => "Alarm silenced",
        }
    }
    pub fn is_camera_event(self) -> bool {
        matches!(self, EventKind::Human | EventKind::Vehicle | EventKind::Motion)
    }
}

#[derive(Clone, Debug)]
pub struct PlanEvent {
    pub start: i64,
    pub dur: i64,
    pub kind: EventKind,
}

/// What a demo camera recorded and saw on one day (seconds of the day).
#[derive(Clone, Debug)]
pub struct DayPlan {
    pub segments: Vec<(i64, i64)>,
    pub events: Vec<PlanEvent>,
}

pub fn scene_has_road(scene: u8) -> bool {
    scene == 0 || scene == 4
}

/// The same seed and day always give the same recordings and events, so live view,
/// playback and messages agree with each other.
pub fn day_plan(seed: u64, scene: u8, day: i64) -> DayPlan {
    let mut r = Rng::new(seed ^ (day as u64).wrapping_mul(0x2545F4914F6CDD1D));
    // Continuous recording with a few gaps.
    let gaps = r.range(0, 4);
    let mut cuts: Vec<(i64, i64)> = (0..gaps)
        .map(|_| {
            let s = r.range(0, 86400 - 3000);
            (s, s + r.range(300, 2400))
        })
        .collect();
    cuts.sort();
    let mut segments = Vec::new();
    let mut pos = 0;
    for (s, e) in cuts {
        if s > pos {
            segments.push((pos, s));
        }
        pos = pos.max(e);
    }
    if pos < 86400 {
        segments.push((pos, 86400));
    }
    let n = r.range(24, 41);
    let mut events: Vec<PlanEvent> = (0..n)
        .map(|_| {
            let roll = r.f();
            let kind = if roll < 0.45 {
                EventKind::Human
            } else if roll < 0.75 && scene_has_road(scene) {
                EventKind::Vehicle
            } else if roll < 0.75 {
                EventKind::Human
            } else {
                EventKind::Motion
            };
            let dur = match kind {
                EventKind::Vehicle => r.range(8, 16),
                _ => r.range(15, 40),
            };
            PlanEvent {
                start: r.range(60, 86400 - 120),
                dur,
                kind,
            }
        })
        .collect();
    events.sort_by_key(|e| e.start);
    // No overlapping events: keep scenes readable.
    let mut out: Vec<PlanEvent> = Vec::new();
    for e in events {
        if out.last().map_or(true, |l| e.start > l.start + l.dur + 5) {
            out.push(e);
        }
    }
    DayPlan {
        segments,
        events: out,
    }
}

pub fn recorded_at(plan: &DayPlan, sod: f64) -> bool {
    plan.segments
        .iter()
        .any(|&(s, e)| sod >= s as f64 && sod < e as f64)
}

// ---------------------------------------------------------------- alarm hub

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub enum ZoneType {
    Delayed,
    Follow,
    Perimeter,
    Fire24h,
}

impl ZoneType {
    pub fn label(self) -> &'static str {
        match self {
            ZoneType::Delayed => "Delayed zone",
            ZoneType::Follow => "Follow zone (interior)",
            ZoneType::Perimeter => "Perimeter zone",
            ZoneType::Fire24h => "24-hour fire zone",
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Zone {
    pub name: String,
    pub ztype: ZoneType,
    pub bypassed: bool,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub enum HubMode {
    Disarmed,
    Away,
    Stay,
}

impl HubMode {
    pub fn label(self) -> &'static str {
        match self {
            HubMode::Disarmed => "Disarmed",
            HubMode::Away => "Away armed",
            HubMode::Stay => "Stay armed",
        }
    }
}

/// Does a triggered zone raise an alarm in this mode?
pub fn zone_alarms(mode: HubMode, z: &Zone) -> bool {
    if z.ztype == ZoneType::Fire24h {
        return true;
    }
    if z.bypassed {
        return false;
    }
    match mode {
        HubMode::Disarmed => false,
        HubMode::Away => true,
        HubMode::Stay => z.ztype != ZoneType::Follow,
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct HubSaved {
    pub mode: HubMode,
    pub zones: Vec<Zone>,
    pub entry_delay: u32,
    pub exit_delay: u32,
    pub last_change: i64,
}

impl Default for HubSaved {
    fn default() -> Self {
        HubSaved {
            mode: HubMode::Disarmed,
            zones: vec![
                Zone { name: "Front door contact".into(), ztype: ZoneType::Delayed, bypassed: false },
                Zone { name: "Hallway motion".into(), ztype: ZoneType::Follow, bypassed: false },
                Zone { name: "Kitchen window".into(), ztype: ZoneType::Perimeter, bypassed: false },
                Zone { name: "Back door contact".into(), ztype: ZoneType::Perimeter, bypassed: false },
                Zone { name: "Smoke detector".into(), ztype: ZoneType::Fire24h, bypassed: false },
            ],
            entry_delay: 30,
            exit_delay: 30,
            last_change: 0,
        }
    }
}

// ---------------------------------------------------------------- messages

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct StoredMsg {
    pub id: String,
    pub device_id: u32,
    pub kind: EventKind,
    pub at: i64,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Msg {
    pub id: String,
    pub device_id: u32,
    pub kind: EventKind,
    pub at: i64,
    pub text: String,
    pub read: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    pub profile_name: String,
    pub notifications: bool,
    pub silenced: bool,
    pub default_hd: bool,
    /// Pictures per page on the camera wall.
    #[serde(default = "default_layout")]
    pub wall_per_page: usize,
    /// Minutes without use before the app locks itself; 0 = never.
    #[serde(default)]
    pub lock_after_mins: u32,
}

fn default_rtsp_port() -> u16 {
    crate::video::RTSP_PORT
}

fn default_layout() -> usize {
    DEFAULT_LAYOUT
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            profile_name: "My home".into(),
            notifications: true,
            silenced: false,
            default_hd: true,
            wall_per_page: DEFAULT_LAYOUT,
            lock_after_mins: 0,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Saved {
    pub devices: Vec<Device>,
    pub next_id: u32,
    pub hub: HubSaved,
    pub hub_messages: Vec<StoredMsg>,
    pub read: HashSet<String>,
    pub deleted: HashSet<String>,
    pub read_before: i64,
    pub cleared_before: i64,
    pub settings: Settings,
    #[serde(default)]
    pub ccos: CcosSettings,
    /// Where each camera is, by device id.
    #[serde(default)]
    pub places: HashMap<u32, Place>,
    /// Certificates of recorders that made their own, by address: the SHA-256 the person agreed to.
    #[serde(default)]
    pub trusted: BTreeMap<String, String>,
}

/// Where a camera is in the shop.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Place {
    /// Part of the shop, e.g. "Inside shop"; empty = not set.
    pub zone: String,
    /// Where it hangs on the store map; None = not placed yet.
    pub pin: Option<Pin>,
}

/// A camera on the store map. Metres from the middle of the map, and degrees.
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Debug)]
pub struct Pin {
    pub x: f32,
    pub z: f32,
    pub height: f32,
    /// Where it looks: 0 = toward the bottom of the map, 90 = to the right.
    pub dir: f32,
    /// Width of its view.
    pub fov: f32,
    /// How far it sees clearly.
    pub range: f32,
}

/// Where to read bills (CC.OS) and which camera films the cashier.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CcosSettings {
    pub url: String,
    pub token: String,
    /// CC.OS branch id (1 = Pak Chong); empty = all branches.
    pub branch: String,
    pub cashier_cam: Option<u32>,
    /// Start the clip this many seconds before the bill was closed.
    pub before_secs: i64,
    /// A discount is worth checking from this percentage of the bill, or from this many baht. 0 = every discount.
    pub discount_pct: f64,
    pub discount_baht: f64,
    /// Yard camera of each CC.OS warehouse, by warehouse id.
    pub load_cams: BTreeMap<i64, u32>,
    /// Start the clip this many seconds before the goods were marked as loaded.
    pub load_before_secs: i64,
}

impl Default for CcosSettings {
    fn default() -> Self {
        CcosSettings { url: "https://cherdchai-os.vercel.app".into(), token: String::new(), branch: "1".into(), cashier_cam: None, before_secs: 60, discount_pct: 5.0, discount_baht: 1000.0, load_cams: BTreeMap::new(), load_before_secs: 600 }
    }
}

pub fn demo_devices() -> Vec<Device> {
    let cam = |id: u32, name: &str, scene: u8, ptz: bool, serial: &str| Device {
        id,
        name: name.into(),
        serial: serial.into(),
        kind: DeviceKind::DemoCamera { scene, ptz },
        favorite: id <= 2,
        notify: true,
    };
    vec![
        cam(1, "Driveway", 0, false, "SV2041873"),
        cam(2, "Front Door", 1, false, "SV2041991"),
        cam(3, "Backyard", 2, false, "SV2042210"),
        cam(4, "Living Room", 3, false, "SV2042377"),
        cam(5, "Street PTZ", 4, true, "SV2042468"),
        Device {
            id: 6,
            name: "Alarm Hub".into(),
            serial: "SV7710352".into(),
            kind: DeviceKind::AlarmHub,
            favorite: false,
            notify: true,
        },
    ]
}

impl Saved {
    pub fn zone(&self, id: u32) -> &str {
        self.places.get(&id).map_or("", |p| p.zone.as_str())
    }

    /// Zones in use, in the order of the camera list.
    pub fn zones(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for d in self.devices.iter().filter(|d| d.is_camera()) {
            let z = self.zone(d.id);
            if !z.is_empty() && !out.iter().any(|o| o == z) {
                out.push(z.to_string());
            }
        }
        out
    }

    pub fn pin(&self, id: u32) -> Option<Pin> {
        self.places.get(&id)?.pin
    }

    /// Puts recorder cameras where an imported map says their channel hangs. Cameras that
    /// are already on the map stay put. Returns how many were placed.
    pub fn place_from_plan(&mut self, plan: &[crate::map3d::PlanCamera]) -> usize {
        let mut placed = 0;
        for c in plan.iter().filter(|c| c.sure) {
            // Two recorders can share a channel number; the map means the first.
            let Some(d) = self.devices.iter().find(|d| matches!(d.kind, DeviceKind::NetCamera { channel, .. } if channel == c.channel)) else { continue };
            let place = self.places.entry(d.id).or_default();
            if place.pin.is_none() {
                place.pin = Some(Pin { x: c.x, z: c.z, height: c.height, dir: c.dir, fov: c.fov, range: c.range });
                placed += 1;
            }
            if place.zone.is_empty() {
                place.zone = c.zone.clone();
            }
        }
        placed
    }

    /// Messages are gone after `MESSAGE_DAYS`; what was noted about them can go too.
    pub fn forget_old(&mut self, now: i64) {
        let oldest = now - (MESSAGE_DAYS + 1) * 86400;
        let recent = |id: &String| {
            let parts: Vec<&str> = id.split('-').collect();
            let at = match parts.as_slice() {
                ["hub", at, _] => at.parse::<i64>().ok(),
                [_, day, _] => day.parse::<i64>().ok().and_then(|d| (d + 1).checked_mul(86400)),
                _ => None,
            };
            at.is_none_or(|t| t >= oldest)
        };
        self.read.retain(recent);
        self.deleted.retain(recent);
    }

    pub fn fresh(now: i64) -> Self {
        Saved {
            devices: demo_devices(),
            next_id: 7,
            hub: HubSaved::default(),
            hub_messages: Vec::new(),
            read: HashSet::new(),
            deleted: HashSet::new(),
            // Earlier days start as read; today's events start unread.
            read_before: now - now.rem_euclid(86400),
            cleared_before: 0,
            settings: Settings::default(),
            ccos: CcosSettings::default(),
            places: HashMap::new(),
            trusted: BTreeMap::new(),
        }
    }
}

pub fn data_dir() -> PathBuf {
    let base = dirs::data_dir().unwrap_or_else(std::env::temp_dir);
    base.join("SafeView")
}

pub fn album_dir() -> PathBuf {
    data_dir().join("Album")
}

const STATE: &str = "state.json";
/// The same as state.json, for when that file is damaged.
const BACKUP: &str = "state.backup.json";

/// The saved state, and what the person has to know about it.
pub struct Opened {
    pub saved: Saved,
    pub note: Option<String>,
    /// False when the file is there but could not be read: writing would destroy it.
    pub may_save: bool,
}

enum Trouble {
    /// The disk or another program is in the way; the file itself may be fine.
    Unreadable(String),
    Damaged,
}

/// None = there is no such file.
fn read_state(path: &Path) -> Result<Option<Saved>, Trouble> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|_| Trouble::Damaged),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Trouble::Unreadable(e.to_string())),
    }
}

/// `keep_damaged` moves a damaged file aside, so that saving does not destroy what is left of it.
fn open_state(dir: &Path, now: i64, keep_damaged: bool) -> Opened {
    let path = dir.join(STATE);
    let trouble = match read_state(&path) {
        Ok(s) => return Opened { saved: s.unwrap_or_else(|| Saved::fresh(now)), note: None, may_save: true },
        Err(t) => t,
    };
    let backup = read_state(&dir.join(BACKUP)).ok().flatten();
    let have = if backup.is_some() { "The cameras and settings come from the backup copy" } else { "There is no backup copy, so Vigil starts empty" };
    let (note, may_save) = match trouble {
        Trouble::Unreadable(e) => (format!("The settings file could not be read ({e}). {have}, and changes are not saved. Close Vigil and open it again."), false),
        Trouble::Damaged => {
            let name = format!("state.damaged-{}.json", chrono::Local::now().format("%Y%m%d-%H%M%S"));
            let moved = keep_damaged && std::fs::rename(&path, dir.join(&name)).is_ok();
            let end = if moved { format!("The damaged file was kept as {name}.") } else { "Changes are not saved.".into() };
            (format!("The settings file was damaged. {have}. {end}"), moved)
        }
    };
    Opened { saved: backup.unwrap_or_else(|| Saved::fresh(now)), note: Some(note), may_save }
}

/// For the app, which goes on to write the file.
pub fn open_saved(now: i64) -> Opened {
    let mut o = open_state(&data_dir(), now, true);
    crate::vault::open_secrets(&mut o.saved);
    crate::netcam::set_trusted(&o.saved.trusted);
    o
}

/// Only reads.
pub fn load_saved(now: i64) -> Saved {
    let mut s = open_state(&data_dir(), now, false).saved;
    crate::vault::open_secrets(&mut s);
    crate::netcam::set_trusted(&s.trusted);
    s
}

/// The file only gets its name once it is whole and on the disk, so a power cut leaves the old one.
fn write_whole(path: &Path, text: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(text)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(tmp, path)
}

fn write_state(dir: &Path, text: &[u8]) -> Result<(), String> {
    std::fs::create_dir_all(dir).and_then(|_| write_whole(&dir.join(STATE), text)).map_err(|e| e.to_string())?;
    // Without a backup the state is still saved.
    let _ = write_whole(&dir.join(BACKUP), text);
    Ok(())
}

pub fn store_saved(s: &Saved) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&crate::vault::sealed_copy(s)).map_err(|e| e.to_string())?;
    write_state(&data_dir(), text.as_bytes())
}

/// Build the message list: demo camera events from the last days up to `now`,
/// plus alarm hub messages, without deleted or cleared ones. Newest first.
pub fn build_messages(s: &Saved, now: i64) -> Vec<Msg> {
    let mut out = Vec::new();
    let today = now.div_euclid(86400);
    let oldest = now - MESSAGE_DAYS * 86400;
    for d in &s.devices {
        if !d.is_demo() || !d.notify {
            continue;
        }
        for day in (today - MESSAGE_DAYS)..=today {
            let plan = day_plan(d.seed(), d.scene(), day);
            for (i, e) in plan.events.iter().enumerate() {
                let at = day * 86400 + e.start;
                if at > now || at < oldest {
                    continue;
                }
                let id = format!("{}-{}-{}", d.id, day, i);
                out.push(Msg {
                    read: false,
                    text: format!("{} - {}", e.kind.label(), d.name),
                    id,
                    device_id: d.id,
                    kind: e.kind,
                    at,
                });
            }
        }
    }
    for m in &s.hub_messages {
        if m.at >= oldest {
            out.push(Msg {
                id: m.id.clone(),
                device_id: m.device_id,
                kind: m.kind,
                at: m.at,
                text: m.text.clone(),
                read: false,
            });
        }
    }
    out.retain(|m| m.at >= s.cleared_before && !s.deleted.contains(&m.id));
    for m in &mut out {
        m.read = m.at < s.read_before || s.read.contains(&m.id);
    }
    out.sort_by(|a, b| b.at.cmp(&a.at).then(b.id.cmp(&a.id)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wall_grid_fits_the_pictures() {
        assert_eq!(wall_grid(9, 5, 1), (2, 3));
        assert_eq!(wall_grid(9, 1, 1), (1, 1));
        assert_eq!(wall_grid(20, 20, 1), (4, 5));
        // The last page of several keeps the size of the others.
        assert_eq!(wall_grid(9, 2, 4), (3, 3));
        assert_eq!(wall_grid(20, 13, 2), (4, 5));
        for per in LAYOUTS {
            for n in 0..=per {
                let (r, c) = wall_grid(per, n, 1);
                assert!(r * c >= n, "{per} {n}");
            }
        }
    }

    #[test]
    fn a_map_places_cameras_by_channel() {
        let cam = |id, channel| Device { id, name: String::new(), serial: String::new(), kind: DeviceKind::NetCamera { host: "h".into(), user: String::new(), password: String::new(), channel, rtsp_port: 554, path: String::new() }, favorite: false, notify: false };
        let mut s = Saved::fresh(0);
        s.devices = vec![cam(1, 8), cam(2, 9), cam(3, 30)];
        s.places.insert(2, Place { zone: "Mine".into(), pin: None });
        let plan = |channel, sure| crate::map3d::PlanCamera { channel, zone: "Yard".into(), x: channel as f32, z: 0.0, height: 4.0, dir: 0.0, fov: 90.0, range: 12.0, sure };
        let plans = [plan(8, true), plan(9, true), plan(30, false), plan(31, true)];
        assert_eq!(s.place_from_plan(&plans), 2);
        assert_eq!((s.zone(1), s.zone(2)), ("Yard", "Mine"));
        assert!(s.pin(3).is_none());
        // A camera the user moved is not moved back by importing again.
        s.places.get_mut(&1).unwrap().pin.as_mut().unwrap().x = 99.0;
        assert_eq!(s.place_from_plan(&plans), 0);
        assert_eq!(s.pin(1).unwrap().x, 99.0);
    }

    #[test]
    fn notes_about_old_messages_are_dropped() {
        let mut s = Saved::fresh(0);
        let day = 20_000;
        for id in ["1-19000-3".to_string(), format!("1-{day}-3"), "hub-5-1".into(), format!("hub-{}-1", day * 86400), "odd".into()] {
            s.read.insert(id.clone());
            s.deleted.insert(id);
        }
        s.forget_old(day * 86400);
        assert_eq!((s.read.len(), s.deleted.len()), (3, 3));
        assert!(s.read.contains("odd") && !s.read.contains("hub-5-1"));
    }

    #[test]
    fn cameras_saved_before_the_video_port_use_554() {
        let k: DeviceKind = serde_json::from_str(r#"{"NetCamera":{"host":"h","user":"","password":"","channel":1,"path":""}}"#).unwrap();
        assert!(matches!(k, DeviceKind::NetCamera { rtsp_port: 554, .. }));
    }

    fn test_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vigil-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn named(name: &str) -> Vec<u8> {
        let mut s = Saved::fresh(0);
        s.devices[0].name = name.into();
        serde_json::to_vec(&s).unwrap()
    }

    #[test]
    fn a_damaged_file_is_kept_and_the_backup_used() {
        let d = test_dir("damaged");
        write_state(&d, &named("Shop door")).unwrap();
        let whole = std::fs::read(d.join(STATE)).unwrap();
        std::fs::write(d.join(STATE), &whole[..whole.len() / 2]).unwrap();
        // Reading only, as the command line does, changes nothing.
        let o = open_state(&d, 0, false);
        assert_eq!((o.saved.devices[0].name.as_str(), o.may_save), ("Shop door", false));
        assert!(d.join(STATE).exists());

        let o = open_state(&d, 0, true);
        assert_eq!((o.saved.devices[0].name.as_str(), o.may_save), ("Shop door", true));
        assert!(o.note.unwrap().contains("damaged"));
        let kept = std::fs::read_dir(&d).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with("state.damaged-")).expect("kept");
        assert_eq!(std::fs::read(kept.path()).unwrap(), &whole[..whole.len() / 2]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_read_is_never_written_over() {
        let d = test_dir("unreadable");
        // A folder in its place: there, but not readable as a file.
        std::fs::create_dir(d.join(STATE)).unwrap();
        let o = open_state(&d, 0, true);
        assert!(!o.may_save && o.note.is_some());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_first_start_and_saving() {
        let d = test_dir("first");
        let o = open_state(&d.join("new"), 0, true);
        assert!(o.may_save && o.note.is_none());
        write_state(&d.join("new"), &named("A")).unwrap();
        write_state(&d.join("new"), &named("B")).unwrap();
        assert_eq!(open_state(&d.join("new"), 0, true).saved.devices[0].name, "B");
        // A file where the folder should be: the failure is reported.
        std::fs::write(d.join("file"), "x").unwrap();
        assert!(write_state(&d.join("file"), b"{}").is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn opens_a_file_saved_by_an_older_version() {
        let mut v = serde_json::to_value(Saved::fresh(0)).unwrap();
        v.as_object_mut().unwrap().remove("places");
        v["settings"].as_object_mut().unwrap().remove("wall_per_page");
        let s: Saved = serde_json::from_value(v).unwrap();
        assert_eq!(s.devices.len(), 6);
        assert_eq!(s.settings.wall_per_page, DEFAULT_LAYOUT);
        assert!(s.zones().is_empty());
    }
}
