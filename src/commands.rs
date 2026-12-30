//! The commands behind both `vigil …` and the MCP tools. Arguments arrive as a JSON object,
//! so the two ways in behave the same. Sign-ins and keys never appear in an answer.
use crate::bills::{self, Bill, CheckKind, Load};
use crate::control::{self, Order, Screen};
use crate::model::*;
use crate::{netcam, scene, vault, video};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_CLIP_SECS: u32 = 60;
pub const MAX_CLIP_SECS: u32 = 3600;

/// `code` is the exit code of the command line.
#[derive(Debug, PartialEq)]
pub struct Fail {
    pub code: i32,
    pub text: String,
}

pub const CODE_FAILED: i32 = 1;
pub const CODE_USAGE: i32 = 2;
pub const CODE_NO_ANSWER: i32 = 3;
pub const CODE_SIGN_IN: i32 = 4;
pub const CODE_NO_DATA: i32 = 5;

impl From<String> for Fail {
    fn from(text: String) -> Self {
        let code = if text.starts_with("Wrong user name") {
            CODE_SIGN_IN
        } else if text.starts_with("Device connection exception") {
            CODE_NO_ANSWER
        } else if text.starts_with("No recording") {
            CODE_NO_DATA
        } else {
            CODE_FAILED
        };
        Fail { code, text }
    }
}

fn usage(text: impl Into<String>) -> Fail {
    Fail { code: CODE_USAGE, text: text.into() }
}

fn no_data(text: impl Into<String>) -> Fail {
    Fail { code: CODE_NO_DATA, text: text.into() }
}

pub type Answer = Result<Value, Fail>;

// ---------------------------------------------------------------- arguments

fn text(args: &Value, key: &str) -> Option<String> {
    match args.get(key)? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn need(args: &Value, key: &str) -> Result<String, Fail> {
    text(args, key).ok_or_else(|| usage(format!("Please give {key}.")))
}

fn secs(args: &Value, default: u32, max: u32) -> Result<u32, Fail> {
    let Some(t) = text(args, "secs") else { return Ok(default) };
    t.parse().ok().filter(|n| (1..=max).contains(n)).ok_or_else(|| usage(format!("secs must be a whole number from 1 to {max}.")))
}

fn now() -> i64 {
    chrono::Local::now().naive_local().and_utc().timestamp()
}

fn show_time(lsec: i64) -> String {
    chrono::DateTime::from_timestamp(lsec, 0).map(|d| d.naive_utc().format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default()
}

/// "today", "yesterday" or "2026-12-24".
fn parse_day(s: &str, now: i64) -> Option<chrono::NaiveDate> {
    let today = chrono::DateTime::from_timestamp(now, 0)?.date_naive();
    match s.trim().to_ascii_lowercase().as_str() {
        "today" => Some(today),
        "yesterday" => today.pred_opt(),
        d => chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok(),
    }
}

/// "08:00", "yesterday 08:00", "2026-12-24 08:00:30", "-10m" (ago) or ISO 8601, as local seconds.
pub fn parse_time(s: &str, now: i64) -> Option<i64> {
    let s = s.trim();
    if let Some(back) = s.strip_prefix('-') {
        return Some(now - parse_span(back)?);
    }
    if let Some(t) = bills::to_lsec(s) {
        return Some(t);
    }
    let (day, clock) = match s.split_once([' ', 'T']) {
        Some((d, c)) => (parse_day(d, now)?, c.trim()),
        None => (parse_day("today", now)?, s),
    };
    let clock = ["%H:%M:%S", "%H:%M"].iter().find_map(|f| chrono::NaiveTime::parse_from_str(clock, f).ok())?;
    Some(day.and_time(clock).and_utc().timestamp())
}

/// "90", "30s", "10m" or "2h" in seconds.
fn parse_span(s: &str) -> Option<i64> {
    let digits = s.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let n: i64 = digits.parse().ok().filter(|n| *n >= 0)?;
    n.checked_mul(match &s[digits.len()..] {
        "" | "s" => 1,
        "m" => 60,
        "h" => 3600,
        _ => return None,
    })
}

fn past_time(s: &str) -> Result<i64, Fail> {
    let now = now();
    let t = parse_time(s, now).ok_or_else(|| usage(format!("\"{s}\" is not a time. Use 08:00, \"yesterday 08:00\", \"2026-12-24 08:00\" or -10m.")))?;
    if t > now {
        return Err(usage(format!("{} has not happened yet (it is {} on this computer).", show_time(t), show_time(now))));
    }
    Ok(t)
}

// ---------------------------------------------------------------- cameras

/// With a lock code set, commands only work while the app is open and unlocked.
fn saved() -> Result<Saved, Fail> {
    vault::look_again();
    if vault::has_lock() {
        may_use(control::send(&Order::State))?;
    }
    Ok(load_saved(now()))
}

fn may_use(app: Result<Value, control::SendError>) -> Result<(), Fail> {
    match app {
        Ok(_) => Ok(()),
        Err(control::SendError::NotOpen) => Err(Fail::from(control::LOCKED.to_string())),
        Err(control::SendError::Failed(e)) => Err(Fail::from(e)),
    }
}

fn channel_of(d: &Device) -> Option<u32> {
    match d.kind {
        DeviceKind::NetCamera { channel, .. } => Some(channel),
        _ => None,
    }
}

fn camera_json(d: &Device) -> Value {
    let host = match &d.kind {
        DeviceKind::NetCamera { host, .. } => Some(video::bare_host(host)),
        _ => None,
    };
    json!({ "id": d.id, "name": d.name, "channel": channel_of(d), "recorder": host, "demo": d.is_demo(), "favorite": d.favorite })
}

/// By name, id, "ch3", the NVR's own number ("301"), or a part of the name that fits only one camera.
fn find_camera<'a>(devices: &'a [Device], wanted: &str) -> Result<&'a Device, Fail> {
    let cams: Vec<&Device> = devices.iter().filter(|d| d.is_camera()).collect();
    let w = wanted.trim().to_lowercase();
    let only = |hits: Vec<&'a Device>| -> Option<Result<&'a Device, Fail>> {
        match hits.as_slice() {
            [] => None,
            [d] => Some(Ok(*d)),
            many => {
                let names: Vec<String> = many.iter().map(|d| format!("{} (id {})", d.name, d.id)).collect();
                Some(Err(usage(format!("\"{wanted}\" fits several cameras: {}. Use the id.", names.join(", ")))))
            }
        }
    };
    let pick = |f: &dyn Fn(&Device) -> bool| only(cams.iter().copied().filter(|d| f(d)).collect());
    let number: Option<u32> = w.parse().ok();
    let channel = w.strip_prefix("ch").and_then(|c| c.trim().parse().ok()).or(number.filter(|n| *n > 100 && n % 100 == 1).map(|n| n / 100));
    pick(&|d| d.name.to_lowercase() == w)
        .or_else(|| pick(&|d| number == Some(d.id)))
        .or_else(|| channel.and_then(|c| pick(&|d| channel_of(d) == Some(c))))
        .or_else(|| pick(&|d| !w.is_empty() && d.name.to_lowercase().contains(&w)))
        .unwrap_or_else(|| Err(usage(format!("No camera called \"{wanted}\". See the camera list for names."))))
}

pub fn cameras() -> Answer {
    let s = saved()?;
    let list: Vec<Value> = s.devices.iter().filter(|d| d.is_camera()).map(camera_json).collect();
    Ok(json!({ "cameras": list }))
}

pub fn status() -> Answer {
    let s = saved()?;
    let app = match control::send(&Order::State) {
        Ok(v) => json!({ "open": true, "state": v }),
        Err(control::SendError::NotOpen) => json!({ "open": false }),
        Err(control::SendError::Failed(e)) => json!({ "open": true, "error": e }),
    };
    // One question per recorder, however many of its cameras are in the app.
    let mut seen: Vec<(&String, &String, &String)> = Vec::new();
    let mut recorders = Vec::new();
    for d in &s.devices {
        let DeviceKind::NetCamera { host, user, password, .. } = &d.kind else { continue };
        if seen.contains(&(host, user, password)) {
            continue;
        }
        seen.push((host, user, password));
        let address = video::bare_host(host);
        recorders.push(match netcam::scan(host, user, password) {
            Err(e) => json!({ "address": address, "ok": false, "error": e }),
            Ok(i) => {
                let named = |c: &netcam::NvrChannel| {
                    let ours = s.devices.iter().find(|d| matches!(&d.kind, DeviceKind::NetCamera { host: h, channel, .. } if h == host && *channel == c.id));
                    json!({ "channel": c.id, "name": ours.map_or(&c.name, |d| &d.name), "in_app": ours.is_some() })
                };
                let offline: Vec<Value> = i.channels.iter().filter(|c| c.online == Some(false)).map(named).collect();
                json!({
                    "address": address, "ok": true, "name": i.name, "model": i.model,
                    "cameras": i.channels.len(),
                    "online": i.channels.iter().filter(|c| c.online == Some(true)).count(),
                    "offline": offline,
                })
            }
        });
    }
    Ok(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "computer_time": show_time(now()),
        "app": app,
        "recorders": recorders,
        "ffmpeg": video::ffmpeg_path().is_some(),
        "bills": !s.ccos.token.trim().is_empty(),
        "saved_files": album_dir().display().to_string(),
    }))
}

// ---------------------------------------------------------------- pictures

pub struct Picture {
    pub jpeg: Vec<u8>,
    pub about: Value,
    file: String,
}

fn file_name(d: &Device, at: i64) -> String {
    let cam = channel_of(d).map_or_else(|| format!("cam{}", d.id), |c| format!("ch{c}"));
    let t = chrono::DateTime::from_timestamp(at, 0).map(|t| t.format("%Y%m%d-%H%M%S").to_string()).unwrap_or_default();
    format!("{cam}_{t}")
}

fn encode_jpeg(img: &image::DynamicImage) -> Result<Vec<u8>, Fail> {
    let mut out = std::io::Cursor::new(Vec::new());
    img.to_rgb8().write_to(&mut out, image::ImageFormat::Jpeg).map_err(|e| Fail::from(e.to_string()))?;
    Ok(out.into_inner())
}

/// A picture from now, or from the recording when `at` is given.
pub fn snapshot(args: &Value) -> Result<Picture, Fail> {
    let s = saved()?;
    let d = find_camera(&s.devices, &need(args, "camera")?)?;
    let at = text(args, "at").map(|t| past_time(&t)).transpose()?;
    let when = at.unwrap_or_else(now);
    let jpeg = match (&d.kind, at) {
        (DeviceKind::NetCamera { host, user, password, channel, path, .. }, None) => {
            let b = netcam::Session::new(Duration::from_secs(4), Duration::from_secs(10), user, password).get(&netcam::snapshot_url(host, path, *channel))?;
            image::guess_format(&b).map_err(|_| Fail::from("The camera did not send a picture.".to_string()))?;
            b
        }
        (DeviceKind::NetCamera { host, user, password, channel, rtsp_port, .. }, Some(t)) => video::recorded_picture(&video::playback_url(host, *rtsp_port, user, password, *channel, t))?,
        _ => {
            if !scene::has_recording(d.seed(), d.scene(), when as f64) && at.is_some() {
                return Err(no_data("No recording at that time."));
            }
            let img = scene::render(&scene::SceneParams { scene: d.scene(), seed: d.seed(), lsec: when as f64, pan: 0.0, tilt: 0.0 }, 768, 432);
            let rgb = img.pixels.iter().flat_map(|c| [c.r(), c.g(), c.b()]).collect();
            let buf = image::RgbImage::from_raw(img.size[0] as u32, img.size[1] as u32, rgb).ok_or_else(|| Fail::from("The picture could not be drawn.".to_string()))?;
            encode_jpeg(&buf.into())?
        }
    };
    Ok(Picture { jpeg, about: json!({ "camera": camera_json(d), "time": show_time(when), "recorded": at.is_some() }), file: format!("{}.jpg", file_name(d, when)) })
}

impl Picture {
    /// Small enough to send along in an answer.
    pub fn shrunk(&self) -> Result<Vec<u8>, Fail> {
        let img = image::load_from_memory(&self.jpeg).map_err(|_| Fail::from("The camera did not send a picture.".to_string()))?;
        encode_jpeg(&if img.width() > 1280 { img.resize(1280, 1280, image::imageops::FilterType::Triangle) } else { img })
    }

    pub fn save(&self, out: Option<&str>) -> Answer {
        let path = out_path(out, &self.file)?;
        std::fs::write(&path, &self.jpeg).map_err(|e| Fail::from(format!("Could not save {}: {e}", path.display())))?;
        let mut v = self.about.clone();
        v["saved"] = json!(path.display().to_string());
        Ok(v)
    }
}

fn out_path(out: Option<&str>, name: &str) -> Result<PathBuf, Fail> {
    if let Some(o) = out {
        let p = Path::new(o);
        return Ok(if p.is_dir() { p.join(name) } else { p.to_path_buf() });
    }
    std::fs::create_dir_all(album_dir()).map_err(|e| Fail::from(format!("Could not create {}: {e}", album_dir().display())))?;
    Ok(album_dir().join(name))
}

// ---------------------------------------------------------------- bills

fn day_of(args: &Value) -> Result<String, Fail> {
    let day = text(args, "date").unwrap_or_else(|| "today".into());
    Ok(parse_day(&day, now()).ok_or_else(|| usage(format!("\"{day}\" is not a date. Use today, yesterday or 2026-12-24.")))?.to_string())
}

fn fetch_bills(s: &Saved, args: &Value, search: &str) -> Result<(String, Vec<Bill>), Fail> {
    let day = day_of(args)?;
    let list = bills::fetch(&s.ccos, &day, search)?;
    Ok((day, list))
}

fn bill_json(b: &Bill) -> Value {
    json!({
        "no": b.no, "time": b.at_lsec().map(show_time), "type": b.kind, "customer": b.customer,
        "total": b.total, "cashier": b.cashier, "cancelled": b.cancelled,
    })
}

pub fn bill_list(args: &Value) -> Answer {
    let (day, list) = fetch_bills(&saved()?, args, &text(args, "search").unwrap_or_default())?;
    let total: f64 = list.iter().filter(|b| !b.cancelled).map(|b| b.total).sum();
    let rows: Vec<Value> = list.iter().map(bill_json).collect();
    Ok(json!({ "date": day, "count": rows.len(), "total": (total * 100.0).round() / 100.0 + 0.0, "bills": rows }))
}

/// Cancelled bills, returns and large discounts, with the camera and the time to look at.
pub fn check_list(args: &Value) -> Answer {
    let s = saved()?;
    let day = day_of(args)?;
    let list = bills::fetch_checks(&s.ccos, &day)?;
    let camera = cashier_camera(&s).map(|d| d.name.clone());
    let before = s.ccos.before_secs;
    let rows: Vec<Value> = list
        .iter()
        .map(|c| {
            let mut v = json!({
                "what": c.what(), "no": c.no, "time": c.at_lsec().map(show_time), "customer": c.customer,
                "amount": c.amount, "bill_total": c.bill_total, "by": c.by,
                "look_from": c.at_lsec().map(|t| show_time(t - before)),
            });
            if c.kind == CheckKind::Discount {
                v["percent"] = json!((c.percent() * 10.0).round() / 10.0);
            } else {
                v["reason"] = json!(c.reason);
                v["sale_no"] = json!(c.bill_no);
                v["sale_time"] = json!(c.bill_lsec().map(show_time));
            }
            if c.waiting {
                v["waiting_for_approval"] = json!(true);
            }
            v
        })
        .collect();
    Ok(json!({ "date": day, "count": rows.len(), "camera": camera, "checks": rows }))
}

fn load_json(s: &Saved, l: &Load) -> Value {
    let camera = load_camera(s, l).map(|d| d.name.clone());
    let items: Vec<Value> = l.items.iter().map(|i| json!({ "name": i.name, "unit": i.unit, "qty": i.qty, "loaded": i.loaded, "cancelled_or_returned": i.cut })).collect();
    json!({
        "no": l.no, "bill_no": l.bill_no, "customer": l.customer, "warehouse": l.warehouse_name,
        "opened": l.opened_lsec().map(show_time), "loaded": l.loaded_lsec().map(show_time), "loaded_by": l.loader,
        "camera": camera, "look_from": l.loaded_lsec().map(|t| show_time(t - s.ccos.load_before_secs)), "items": items,
    })
}

/// Load bills of a day, or those of one bill number from any day.
pub fn load_list(args: &Value) -> Answer {
    let s = saved()?;
    let search = text(args, "search").unwrap_or_default();
    if bills::is_doc_no(&search) && text(args, "date").is_none() {
        let rows: Vec<Value> = bills::find_loads(&s.ccos, &search)?.iter().map(|l| load_json(&s, l)).collect();
        return Ok(json!({ "count": rows.len(), "loads": rows }));
    }
    let day = day_of(args)?;
    let rows: Vec<Value> = bills::fetch_loads(&s.ccos, &day, &search)?.iter().map(|l| load_json(&s, l)).collect();
    Ok(json!({ "date": day, "count": rows.len(), "loads": rows }))
}

/// Same choice as the Bills screen.
fn cashier_camera(s: &Saved) -> Option<&Device> {
    s.devices.iter().find(|d| d.is_camera() && Some(d.id) == s.ccos.cashier_cam).or_else(|| s.devices.iter().find(|d| channel_of(d).is_some()))
}

/// The yard camera chosen for the warehouse on the Bills screen.
fn load_camera<'a>(s: &'a Saved, l: &Load) -> Option<&'a Device> {
    let id = *s.ccos.load_cams.get(&l.warehouse?)?;
    s.devices.iter().find(|d| d.is_camera() && d.id == id)
}

fn pick_bill(list: Vec<Bill>, no: &str, day: &str) -> Result<Bill, Fail> {
    let same = |b: &Bill| b.no.as_deref().map_or(false, |n| n.eq_ignore_ascii_case(no));
    let mut hits: Vec<Bill> = if list.iter().any(same) { list.into_iter().filter(|b| same(b)).collect() } else { list };
    match hits.len() {
        1 => Ok(hits.remove(0)),
        0 => Err(no_data(format!("No bill \"{no}\" on {day}. Give the date if it is from another day."))),
        n => Err(usage(format!("\"{no}\" fits {n} bills on {day}. Give the whole bill number."))),
    }
}

/// Where a recording starts: a camera and a time, or a bill (then the cashier camera, a little before it),
/// or a load bill (then the yard camera of its warehouse, some time before it was loaded).
struct Spot {
    camera: Device,
    at: i64,
    bill: Option<Value>,
    before: i64,
}

fn find_spot(args: &Value, time_key: &str) -> Result<Spot, Fail> {
    let s = saved()?;
    let Some(no) = text(args, "bill") else {
        let (cam, at) = match (text(args, "camera"), text(args, time_key)) {
            (Some(c), Some(t)) => (c, t),
            _ => return Err(usage(format!("Please give a camera and {time_key}, or a bill number."))),
        };
        return Ok(Spot { camera: find_camera(&s.devices, &cam)?.clone(), at: past_time(&at)?, bill: None, before: 0 });
    };
    if text(args, time_key).is_some() {
        return Err(usage(format!("Give either a bill or {time_key}, not both.")));
    }
    let asked = text(args, "camera").map(|c| find_camera(&s.devices, &c)).transpose()?;
    if bills::is_load_no(&no) {
        let l = bills::find_loads(&s.ccos, &no)?.into_iter().next().ok_or_else(|| no_data(format!("No load bill \"{no}\". Give the whole number.")))?;
        let done = l.loaded_lsec().ok_or_else(|| no_data(format!("{no} is not fully loaded yet.")))?;
        let camera = asked
            .or_else(|| load_camera(&s, &l))
            .ok_or_else(|| usage(format!("No camera is set for {}. Choose it on the Bills screen under Loads, or give a camera.", l.warehouse_name)))?;
        let before = s.ccos.load_before_secs.max(0);
        return Ok(Spot { camera: camera.clone(), at: done - before, bill: Some(load_json(&s, &l)), before });
    }
    let camera = asked.or_else(|| cashier_camera(&s)).ok_or_else(|| usage("No cashier camera is set. Choose it in Settings › CC.OS, or give a camera."))?;
    let (day, list) = fetch_bills(&s, args, &no)?;
    let b = pick_bill(list, &no, &day)?;
    let closed = b.at_lsec().ok_or_else(|| no_data("CC.OS gave no time for that bill."))?;
    Ok(Spot { camera: camera.clone(), at: closed - s.ccos.before_secs, bill: Some(bill_json(&b)), before: s.ccos.before_secs.max(0) })
}

// ---------------------------------------------------------------- clips

pub struct Clip {
    url: String,
    pub secs: u32,
    pub path: PathBuf,
    pub about: Value,
}

pub fn clip(args: &Value, out: Option<&str>, max_secs: u32) -> Result<Clip, Fail> {
    let spot = find_spot(args, "from")?;
    // A bill clip runs from before the bill to a minute after it.
    let secs = secs(args, (DEFAULT_CLIP_SECS + spot.before as u32).min(max_secs), max_secs)?;
    let DeviceKind::NetCamera { host, user, password, channel, rtsp_port, .. } = &spot.camera.kind else {
        return Err(usage(format!("{} is a demo camera; clips need a camera on the NVR.", spot.camera.name)));
    };
    if spot.at + secs as i64 > now() {
        return Err(usage(format!("The clip would end at {}, which has not happened yet. Use a shorter clip or an earlier time.", show_time(spot.at + secs as i64))));
    }
    let path = out_path(out, &format!("{}_{secs}s.mp4", file_name(&spot.camera, spot.at)))?;
    let mut about = json!({ "camera": camera_json(&spot.camera), "from": show_time(spot.at), "secs": secs, "file": path.display().to_string() });
    if let Some(b) = spot.bill {
        about["bill"] = b;
    }
    Ok(Clip { url: video::playback_url(host, *rtsp_port, user, password, *channel, spot.at), secs, path, about })
}

impl Clip {
    /// Blocking, about as long as the clip itself.
    pub fn save(&self) -> Result<(), Fail> {
        Ok(video::save_clip(&self.url, self.secs, &self.path)?)
    }
}

// ---------------------------------------------------------------- the app's window

fn tell(order: Order) -> Answer {
    Ok(control::send_or_launch(&order)?)
}

/// For orders that make no sense when the app was closed.
fn tell_open(order: Order) -> Answer {
    control::send(&order).map_err(|e| match e {
        control::SendError::NotOpen => Fail::from("The app is not open.".to_string()),
        control::SendError::Failed(e) => Fail::from(e),
    })
}

pub fn show(args: &Value) -> Answer {
    let s = saved()?;
    let wanted: Vec<String> = match args.get("cameras") {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(String::from).or_else(|| v.as_u64().map(|n| n.to_string()))).collect(),
        _ => Vec::new(),
    };
    let mut ids: Vec<u32> = Vec::new();
    if wanted.is_empty() || wanted.iter().any(|w| w.eq_ignore_ascii_case("all")) {
        ids = s.devices.iter().filter(|d| d.is_camera()).map(|d| d.id).collect();
    } else {
        for w in &wanted {
            let id = find_camera(&s.devices, w)?.id;
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    let hd = match text(args, "quality").as_deref() {
        None => None,
        Some("hd") => Some(true),
        Some("basic") => Some(false),
        Some(_) => return Err(usage("quality is hd or basic.")),
    };
    let left_out = ids.len().saturating_sub(MAX_LIVE_WINDOWS);
    let mut v = tell(Order::Show { cameras: ids, hd })?;
    if left_out > 0 {
        v["note"] = json!(format!("Live View has {MAX_LIVE_WINDOWS} windows; {left_out} cameras are not shown."));
    }
    Ok(v)
}

pub fn play(args: &Value) -> Answer {
    let spot = find_spot(args, "at")?;
    let mut v = tell(Order::Play { camera: spot.camera.id, at: spot.at })?;
    if let Some(b) = spot.bill {
        v["bill"] = b;
    }
    Ok(v)
}

pub fn player(args: &Value) -> Answer {
    let to = text(args, "to");
    tell_open(match need(args, "action")?.as_str() {
        "pause" => Order::Pause,
        "resume" => Order::Resume,
        "seek" => Order::Seek { at: past_time(&to.ok_or_else(|| usage("Please give the time to go to."))?)? },
        a @ ("forward" | "back") => {
            let span = to.unwrap_or_else(|| "30s".into());
            let n = parse_span(&span).ok_or_else(|| usage(format!("\"{span}\" is not a length of time. Use 30s, 5m or 1h.")))?;
            Order::Skip { secs: if a == "back" { -n } else { n } }
        }
        "speed" => Order::Speed { speed: to.and_then(|t| t.trim_end_matches(['x', 'X']).parse().ok()).ok_or_else(|| usage("Please give the speed, for example 2."))? },
        a => return Err(usage(format!("\"{a}\" is not pause, resume, seek, forward, back or speed."))),
    })
}

pub fn open(args: &Value) -> Answer {
    let name = text(args, "screen").unwrap_or_else(|| "home".into()).to_lowercase();
    let screen: Screen = serde_json::from_value(json!(name)).map_err(|_| usage("The screen is map, live, playback, bills, messages, cameras or settings."))?;
    tell(Order::Open { screen })
}

pub fn rename(args: &Value) -> Answer {
    let s = saved()?;
    let d = find_camera(&s.devices, &need(args, "camera")?)?;
    let name = need(args, "name")?;
    if s.devices.iter().any(|o| o.id != d.id && o.name.eq_ignore_ascii_case(&name)) {
        return Err(usage(format!("Another device is already called \"{name}\".")));
    }
    tell(Order::Rename { camera: d.id, name: name.clone() })?;
    Ok(json!({ "id": d.id, "was": d.name, "name": name }))
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-24 09:00:00
    const NOW: i64 = 1_798_102_800;

    #[test]
    fn reads_times() {
        let t = |s: &str| parse_time(s, NOW).map(show_time);
        assert_eq!(show_time(NOW), "2026-12-24 09:00:00");
        assert_eq!(t("08:15").as_deref(), Some("2026-12-24 08:15:00"));
        assert_eq!(t("yesterday 23:59:58").as_deref(), Some("2026-12-23 23:59:58"));
        assert_eq!(t("2026-12-01 07:30").as_deref(), Some("2026-12-01 07:30:00"));
        assert_eq!(t("2026-12-01T07:30:10").as_deref(), Some("2026-12-01 07:30:10"));
        assert_eq!(t("-10m").as_deref(), Some("2026-12-24 08:50:00"));
        for bad in ["", "soon", "25:00", "2026-13-01 08:00", "-x", "-5d", "ก่อนหน้า 08:00", "-9ชม"] {
            assert_eq!(t(bad), None, "{bad}");
        }
    }

    fn cam(id: u32, name: &str, channel: u32) -> Device {
        let kind = DeviceKind::NetCamera { host: "192.168.1.100".into(), user: "u".into(), password: "topsecret".into(), channel, rtsp_port: 554, path: String::new() };
        Device { id, name: name.into(), serial: String::new(), kind, favorite: false, notify: true }
    }

    #[test]
    fn finds_cameras() {
        let v = vec![cam(7, "แคชเชียร์", 1), cam(8, "Front yard", 2), cam(9, "Back yard", 3), cam(2, "Yard", 12)];
        let id = |w: &str| find_camera(&v, w).map(|d| d.id).map_err(|e| e.text);
        assert_eq!(id("แคช"), Ok(7));
        assert_eq!(id("yard"), Ok(2));
        assert_eq!(id("front"), Ok(8));
        assert_eq!(id("9"), Ok(9));
        assert_eq!(id("ch1"), Ok(7));
        assert_eq!(id("301"), Ok(9));
        assert_eq!(id("1201"), Ok(2));
        assert!(id(" yar").unwrap_err().contains("several"));
        assert!(id("").is_err() && id("kitchen").is_err());
    }

    #[test]
    fn locked_or_closed_app_refuses_when_a_code_is_set() {
        assert!(may_use(Ok(json!({}))).is_ok());
        assert_eq!(may_use(Err(control::SendError::NotOpen)).unwrap_err().text, control::LOCKED);
        assert!(may_use(Err(control::SendError::Failed("x".into()))).is_err());
    }

    #[test]
    fn camera_list_has_no_password() {
        let t = camera_json(&cam(7, "A", 1)).to_string();
        assert!(!t.contains("topsecret") && t.contains("192.168.1.100"));
    }

    #[test]
    fn picks_the_bill() {
        let b = |no: &str| Bill { id: no.into(), branch: 1, no: Some(no.into()), kind: "cash".into(), cancelled: false, customer: String::new(), total: 1.0, at: "2026-12-24T01:00:00Z".into(), cashier: String::new() };
        assert_eq!(pick_bill(vec![b("1CS-1"), b("1CS-12")], "1cs-1", "d").unwrap().id, "1CS-1");
        assert_eq!(pick_bill(vec![b("1CS-12")], "12", "d").unwrap().id, "1CS-12");
        assert_eq!(pick_bill(vec![b("1CS-1"), b("1CS-2")], "1CS", "d").unwrap_err().code, CODE_USAGE);
        assert_eq!(pick_bill(vec![], "1CS", "d").unwrap_err().code, CODE_NO_DATA);
    }

    #[test]
    fn screens_go_by_their_menu_names_too() {
        let screen = |n: &str| serde_json::from_value::<Screen>(json!(n)).ok();
        assert_eq!((screen("settings"), screen("me")), (Some(Screen::Me), Some(Screen::Me)));
        assert_eq!((screen("cameras"), screen("home"), screen("x")), (Some(Screen::Home), Some(Screen::Home), None));
    }

    #[test]
    fn exit_codes_follow_the_error() {
        assert_eq!(Fail::from("Wrong user name or password.".to_string()).code, CODE_SIGN_IN);
        assert_eq!(Fail::from("Device connection exception: x".to_string()).code, CODE_NO_ANSWER);
    }
}
