//! Fetches still pictures from a camera on the local network, about once a second,
//! with Basic or Digest sign-in.
use base64::Engine;
use egui::{Color32, ColorImage};
use md5::{Digest, Md5};
use sha2::Sha256;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::video::lock;

mod tls;
pub use tls::{offered, set_trusted, trust};

pub const REFRESH_MS: u64 = 1000;
/// Cameras nobody is looking at only report in, so the recorder is not asked for a picture of each one every second.
pub const BACKGROUND_MS: u64 = 15_000;
pub const DEFAULT_PATH: &str = "/ISAPI/Streaming/channels/{ch}01/picture";

/// What a camera sent since the window last looked. Only the newest picture is kept: the window
/// stops drawing while it is minimised, and pictures that pile up would fill the memory.
#[derive(Default)]
pub struct News {
    pub picture: Option<Picture>,
    pub status: Option<Result<(), String>>,
}

pub struct Picture {
    pub img: ColorImage,
    /// From the video stream, not a still picture.
    pub video: bool,
}

pub type Mailbox = Arc<Mutex<News>>;

fn post(to: &Mailbox, result: Result<ColorImage, String>, video: bool) {
    let mut n = lock(to);
    match result {
        Ok(img) => {
            n.picture = Some(Picture { img, video });
            n.status = Some(Ok(()));
        }
        Err(e) => n.status = Some(Err(e)),
    }
}

pub struct CamConfig {
    /// Set by the app while this camera is on screen in Live: play video instead of stills.
    pub video: Arc<AtomicBool>,
    pub hd: Arc<AtomicBool>,
    /// Time between still pictures.
    pub still_ms: Arc<AtomicU64>,
    pub host: String,
    pub user: String,
    pub password: String,
    pub rtsp_port: u16,
    pub channel: u32,
    pub path: String,
}

pub fn snapshot_url(host: &str, path: &str, channel: u32) -> String {
    let host = host.trim().trim_end_matches('/');
    let path = path.replace("{ch}", &channel.to_string());
    let path = if path.starts_with('/') { path } else { format!("/{path}") };
    if host.starts_with("http://") || host.starts_with("https://") {
        format!("{host}{path}")
    } else {
        format!("http://{host}{path}")
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn param(header: &str, key: &str) -> Option<String> {
    let lower = header.to_ascii_lowercase();
    let pat = format!("{}=", key.to_ascii_lowercase());
    let mut search = 0;
    while let Some(pos) = lower[search..].find(&pat) {
        let at = search + pos;
        let ok_start = at == 0 || matches!(lower.as_bytes()[at - 1], b' ' | b',');
        let rest = &header[at + pat.len()..];
        if ok_start {
            return Some(if let Some(r) = rest.strip_prefix('"') {
                r.split('"').next().unwrap_or("").to_string()
            } else {
                rest.split(',').next().unwrap_or("").trim().to_string()
            });
        }
        search = at + pat.len();
    }
    None
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    Md5,
    Sha256,
    Basic,
}

impl Way {
    fn hash(self, s: &str) -> String {
        match self {
            Way::Sha256 => hex(&Sha256::digest(s.as_bytes())),
            _ => hex(&Md5::digest(s.as_bytes())),
        }
    }
}

/// One of the ways to sign in that a device offers.
#[derive(Clone, PartialEq, Debug)]
struct Challenge {
    way: Way,
    text: String,
}

impl Challenge {
    /// Newer Hikvision recorders offer MD5 and SHA-256 in two headers, or only SHA-256.
    fn pick<'a>(offers: impl IntoIterator<Item = &'a str>) -> Option<Challenge> {
        let read = |text: &str| {
            let low = text.trim_start().to_ascii_lowercase();
            let way = if low.starts_with("basic") {
                Way::Basic
            } else if low.starts_with("digest") {
                match param(text, "algorithm").unwrap_or_default().to_ascii_uppercase().as_str() {
                    "" | "MD5" | "MD5-SESS" => Way::Md5,
                    "SHA-256" | "SHA-256-SESS" => Way::Sha256,
                    _ => return None,
                }
            } else {
                return None;
            };
            Some(Challenge { way, text: text.to_string() })
        };
        let all: Vec<Challenge> = offers.into_iter().filter_map(read).collect();
        [Way::Md5, Way::Sha256, Way::Basic].iter().find_map(|w| all.iter().find(|c| c.way == *w).cloned())
    }

    /// The Authorization header; `nc` counts the answers given to this challenge.
    fn answer(&self, method: &str, user: &str, pass: &str, uri: &str, nc: u32, cnonce: &str) -> String {
        if self.way == Way::Basic {
            return format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}")));
        }
        let get = |k: &str| param(&self.text, k);
        let h = |s: String| self.way.hash(&s);
        let (realm, nonce) = (get("realm").unwrap_or_default(), get("nonce").unwrap_or_default());
        let algorithm = get("algorithm");
        let mut ha1 = h(format!("{user}:{realm}:{pass}"));
        if algorithm.as_deref().is_some_and(|a| a.to_ascii_lowercase().ends_with("-sess")) {
            ha1 = h(format!("{ha1}:{nonce}:{cnonce}"));
        }
        let ha2 = h(format!("{method}:{uri}"));
        let mut out = format!("Digest username=\"{user}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\"");
        if get("qop").is_some_and(|q| q.split(',').any(|x| x.trim() == "auth")) {
            let resp = h(format!("{ha1}:{nonce}:{nc:08x}:{cnonce}:auth:{ha2}"));
            out += &format!(", qop=auth, nc={nc:08x}, cnonce=\"{cnonce}\", response=\"{resp}\"");
        } else {
            out += &format!(", response=\"{}\"", h(format!("{ha1}:{nonce}:{ha2}")));
        }
        if let Some(a) = algorithm {
            out += &format!(", algorithm={a}");
        }
        if let Some(o) = get("opaque") {
            out += &format!(", opaque=\"{o}\"");
        }
        out
    }
}

fn new_cnonce() -> String {
    let mut b = [0u8; 8];
    let _ = getrandom::getrandom(&mut b);
    hex(&b)
}

fn read_body(resp: ureq::Response) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    resp.into_reader()
        .take(20_000_000)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    Ok(buf)
}

fn full_url(host: &str, path: &str) -> String {
    let host = host.trim().trim_end_matches('/');
    let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
    if host.starts_with("http://") || host.starts_with("https://") {
        format!("{host}{path}")
    } else {
        format!("http://{host}{path}")
    }
}

/// Signed in to one device with Basic or Digest. The device's challenge is used again for the next
/// request, so a picture takes one request, not two.
pub struct Session {
    agent: ureq::Agent,
    user: String,
    pass: String,
    challenge: Option<Challenge>,
    nc: u32,
    /// Off for a device that wants a new challenge every time.
    reuse: bool,
}

impl Session {
    pub fn new(connect: Duration, whole: Duration, user: &str, pass: &str) -> Session {
        let agent = ureq::AgentBuilder::new().timeout_connect(connect).timeout(whole).tls_config(tls::config()).build();
        Session { agent, user: user.into(), pass: pass.into(), challenge: None, nc: 0, reuse: true }
    }

    pub fn get(&mut self, url: &str) -> Result<Vec<u8>, String> {
        self.ask("GET", url, None)
    }

    fn ask(&mut self, method: &str, url: &str, body: Option<&str>) -> Result<Vec<u8>, String> {
        if crate::vault::is_sealed(&self.pass) {
            return Err("The saved password could not be read. Type it in again in Device Settings.".into());
        }
        let uri = url.splitn(4, '/').nth(3).map_or_else(|| "/".into(), |p| format!("/{p}"));
        // Without an answer, with the answer to an old challenge, then with a fresh one.
        let mut fresh = false;
        loop {
            let mut req = self.agent.request(method, url);
            if let Some(c) = &self.challenge {
                self.nc += 1;
                req = req.set("Authorization", &c.answer(method, &self.user, &self.pass, &uri, self.nc, &new_cnonce()));
            }
            let sent = match body {
                Some(b) => req.set("Content-Type", "application/xml").send_string(b),
                None => req.call(),
            };
            match sent {
                Ok(r) => {
                    let body = read_body(r);
                    if !self.reuse {
                        self.challenge = None;
                    }
                    return body;
                }
                Err(ureq::Error::Status(401, r)) => {
                    let had = self.challenge.take().is_some();
                    let offers: Vec<String> = r.all("WWW-Authenticate").into_iter().map(String::from).collect();
                    // Read to the end, so that the connection can be used again.
                    let _ = read_body(r);
                    if fresh {
                        return Err(WRONG_PASSWORD.into());
                    }
                    self.reuse &= !had;
                    self.challenge = Challenge::pick(offers.iter().map(String::as_str));
                    if self.challenge.is_none() {
                        return Err("The device asks for a kind of sign-in that Vigil does not know.".into());
                    }
                    self.nc = 0;
                    fresh = true;
                }
                Err(ureq::Error::Status(c, _)) => return Err(format!("The device answered with error {c}.")),
                Err(e) => {
                    let why = if url.starts_with("https://") { tls::refusal(&crate::video::bare_host(url)) } else { None };
                    return Err(why.unwrap_or_else(|| format!("Device connection exception: {e}")));
                }
            }
        }
    }
}

const STILL_MAX: u32 = 1280;

/// A still picture, made smaller when the camera sends its full size.
fn decode(bytes: &[u8]) -> Result<ColorImage, String> {
    let img = image::load_from_memory(bytes).map_err(|_| "The camera did not send a picture.".to_string())?;
    let img = if img.width() > STILL_MAX { img.thumbnail(STILL_MAX, STILL_MAX) } else { img };
    let rgb = img.into_rgb8();
    let size = [rgb.width() as usize, rgb.height() as usize];
    Ok(ColorImage { size, pixels: rgb.as_raw().chunks_exact(3).map(|p| Color32::from_rgb(p[0], p[1], p[2])).collect() })
}

fn fetch_once(session: &mut Session, cfg: &CamConfig) -> Result<ColorImage, String> {
    decode(&session.get(&snapshot_url(&cfg.host, &cfg.path, cfg.channel))?)
}

// ---------- NVR scan (ISAPI) ----------

#[derive(Clone, Debug, PartialEq)]
pub struct NvrChannel {
    pub id: u32,
    pub name: String,
    pub online: Option<bool>,
}

#[derive(Clone, Debug, Default)]
pub struct NvrInfo {
    pub name: String,
    pub model: String,
    pub serial: String,
    /// IP channels of an NVR; one entry (channel 1) for a plain camera.
    pub channels: Vec<NvrChannel>,
    pub is_nvr: bool,
    /// Port of the video, when the device tells it.
    pub rtsp_port: Option<u16>,
}

/// Text of the first `<tag>…</tag>` (namespace prefixes and attributes allowed).
pub fn xml_tag(xml: &str, tag: &str) -> Option<String> {
    let mut from = 0;
    while let Some(p) = xml[from..].find('<') {
        let at = from + p + 1;
        let rest = &xml[at..];
        let end = rest.find('>')?;
        let head = &rest[..end];
        from = at + end + 1;
        if head.starts_with('/') || head.ends_with('/') {
            continue;
        }
        let name = head.split_whitespace().next().unwrap_or("");
        let local = name.rsplit(':').next().unwrap_or(name);
        if local == tag {
            let body = &xml[from..];
            let close = body.find("</")?;
            return Some(xml_unescape(body[..close].trim()));
        }
    }
    None
}

/// Inner text of every `<tag>…</tag>` block.
pub fn xml_blocks<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut from = 0;
    while let Some(p) = xml[from..].find(&open) {
        let at = from + p;
        let after = &xml[at + open.len()..];
        // Must be the whole tag name, not a longer one (e.g. InputProxyChannelStatus).
        if !after.starts_with(|c: char| c == '>' || c.is_whitespace()) {
            from = at + open.len();
            continue;
        }
        let Some(gt) = after.find('>') else { break };
        let body_start = at + open.len() + gt + 1;
        let Some(end) = xml[body_start..].find(&close) else { break };
        out.push(&xml[body_start..body_start + end]);
        from = body_start + end + close.len();
    }
    out
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

pub fn parse_channels(xml: &str) -> Vec<NvrChannel> {
    let mut v: Vec<NvrChannel> = xml_blocks(xml, "InputProxyChannel")
        .into_iter()
        .filter_map(|b| {
            let id = xml_tag(b, "id")?.parse().ok()?;
            let name = xml_tag(b, "name").unwrap_or_default();
            let name = if name.is_empty() { format!("Camera {id:02}") } else { name };
            Some(NvrChannel { id, name, online: None })
        })
        .collect();
    v.sort_by_key(|c| c.id);
    v
}

pub fn apply_status(channels: &mut [NvrChannel], xml: &str) {
    for b in xml_blocks(xml, "InputProxyChannelStatus") {
        let Some(id) = xml_tag(b, "id").and_then(|s| s.parse::<u32>().ok()) else { continue };
        let online = xml_tag(b, "online").map(|s| s.eq_ignore_ascii_case("true"));
        if let Some(c) = channels.iter_mut().find(|c| c.id == id) {
            c.online = online;
        }
    }
}

fn parse_rtsp_port(xml: &str) -> Option<u16> {
    let p = xml_blocks(xml, "AdminAccessProtocol").into_iter().find(|b| xml_tag(b, "protocol").is_some_and(|p| p.eq_ignore_ascii_case("rtsp")))?;
    xml_tag(p, "portNo")?.parse().ok().filter(|p| *p > 0)
}

fn parse_days(xml: &str) -> std::collections::BTreeSet<u32> {
    let yes = |b: &&str| xml_tag(b, "record").is_some_and(|r| r.eq_ignore_ascii_case("true"));
    xml_blocks(xml, "day").into_iter().filter(yes).filter_map(|b| xml_tag(b, "dayOfMonth")?.parse().ok()).collect()
}

/// Days of a month that have recordings. Blocking.
pub fn recorded_days(host: &str, user: &str, pass: &str, channel: u32, year: i32, month: u32) -> Result<std::collections::BTreeSet<u32>, String> {
    let mut s = Session::new(Duration::from_secs(4), Duration::from_secs(8), user, pass);
    let ask = format!("<?xml version=\"1.0\" encoding=\"utf-8\"?><trackDailyParam><year>{year}</year><monthOfYear>{month}</monthOfYear></trackDailyParam>");
    let b = s.ask("POST", &full_url(host, &format!("/ISAPI/ContentMgmt/record/tracks/{channel}01/dailyDistribution")), Some(&ask))?;
    Ok(parse_days(&String::from_utf8_lossy(&b)))
}

/// Asks the device who it is and which cameras it has. Blocking; call off the UI thread.
pub fn scan(host: &str, user: &str, pass: &str) -> Result<NvrInfo, String> {
    let mut session = Session::new(Duration::from_secs(4), Duration::from_secs(8), user, pass);
    let info = session.get(&full_url(host, "/ISAPI/System/deviceInfo"))?;
    let info = String::from_utf8_lossy(&info).to_string();
    if xml_tag(&info, "model").is_none() && xml_tag(&info, "deviceName").is_none() {
        return Err("This does not look like a Hikvision device (no ISAPI answer).".into());
    }
    let mut out = NvrInfo {
        name: xml_tag(&info, "deviceName").unwrap_or_default(),
        model: xml_tag(&info, "model").unwrap_or_default(),
        serial: xml_tag(&info, "serialNumber").unwrap_or_default(),
        ..Default::default()
    };
    if let Ok(b) = session.get(&full_url(host, "/ISAPI/ContentMgmt/InputProxy/channels")) {
        out.channels = parse_channels(&String::from_utf8_lossy(&b));
    }
    // Only administrators may read this; without an answer it is the usual port.
    out.rtsp_port = session.get(&full_url(host, "/ISAPI/Security/adminAccesses")).ok().and_then(|b| parse_rtsp_port(&String::from_utf8_lossy(&b)));
    if out.channels.is_empty() {
        out.channels = vec![NvrChannel { id: 1, name: if out.name.is_empty() { "Camera 01".into() } else { out.name.clone() }, online: Some(true) }];
    } else {
        out.is_nvr = true;
        if let Ok(b) = session.get(&full_url(host, "/ISAPI/ContentMgmt/InputProxy/channels/status")) {
            apply_status(&mut out.channels, &String::from_utf8_lossy(&b));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANNELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<InputProxyChannelList version="2.0" xmlns="http://www.hikvision.com/ver20/XMLSchema">
<InputProxyChannel version="2.0">
<id>2</id><name>Front</name>
<sourceInputPortDescriptor><ipAddress>192.168.254.3</ipAddress></sourceInputPortDescriptor>
</InputProxyChannel>
<InputProxyChannel version="2.0">
<id>1</id><name>Cashier &amp; POS</name>
</InputProxyChannel>
<InputProxyChannel version="2.0"><id>3</id><name></name></InputProxyChannel>
</InputProxyChannelList>"#;

    const STATUS: &str = r#"<InputProxyChannelStatusList>
<InputProxyChannelStatus version="2.0"><id>1</id><online>true</online></InputProxyChannelStatus>
<InputProxyChannelStatus version="2.0"><id>3</id><online>false</online></InputProxyChannelStatus>
</InputProxyChannelStatusList>"#;

    #[test]
    fn parses_channels_sorted_with_names() {
        let mut ch = parse_channels(CHANNELS);
        assert_eq!(ch.iter().map(|c| c.id).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(ch[0].name, "Cashier & POS");
        assert_eq!(ch[2].name, "Camera 03");
        apply_status(&mut ch, STATUS);
        assert_eq!(ch[0].online, Some(true));
        assert_eq!(ch[1].online, None);
        assert_eq!(ch[2].online, Some(false));
    }

    #[test]
    fn reads_device_info() {
        let x = r#"<DeviceInfo version="2.0" xmlns="x"><deviceName>CC NVR</deviceName><model>DS-7632NXI-K2</model><serialNumber>DS-7632NXI-K20123</serialNumber></DeviceInfo>"#;
        assert_eq!(xml_tag(x, "model").as_deref(), Some("DS-7632NXI-K2"));
        assert_eq!(xml_tag(x, "deviceName").as_deref(), Some("CC NVR"));
    }

    #[test]
    fn reads_the_video_port_and_the_recorded_days() {
        let x = "<AdminAccessProtocolList><AdminAccessProtocol><id>1</id><protocol>HTTP</protocol><portNo>80</portNo></AdminAccessProtocol><AdminAccessProtocol><id>4</id><protocol>RTSP</protocol><portNo>8554</portNo></AdminAccessProtocol></AdminAccessProtocolList>";
        assert_eq!((parse_rtsp_port(x), parse_rtsp_port("<x/>")), (Some(8554), None));
        let d = "<trackDailyDistribution><dayList><day><id>1</id><dayOfMonth>1</dayOfMonth><record>true</record></day><day><id>2</id><dayOfMonth>2</dayOfMonth><record>false</record></day><day><id>9</id><dayOfMonth>9</dayOfMonth><record>true</record></day></dayList></trackDailyDistribution>";
        assert_eq!(parse_days(d).into_iter().collect::<Vec<_>>(), [1, 9]);
    }

    #[test]
    fn status_block_not_taken_as_channel() {
        assert!(parse_channels(STATUS).is_empty());
    }
}

const WRONG_PASSWORD: &str = "Wrong user name or password.";

/// Recorders lock an account after a few wrong passwords, and every camera of a recorder
/// signs in with the same one. So one camera tries first while the others wait, and after
/// a refusal nobody tries again until `try_sign_in_again` (or a changed password).
#[derive(Clone, Copy, PartialEq, Debug)]
enum SignIn {
    Trying,
    Accepted,
    Refused,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Turn {
    Go,
    Wait,
    Refused,
}

#[derive(Default)]
struct Gate(HashMap<String, SignIn>);

impl Gate {
    fn ask(&mut self, account: &str) -> Turn {
        match self.0.get(account) {
            None => {
                self.0.insert(account.into(), SignIn::Trying);
                Turn::Go
            }
            Some(SignIn::Accepted) => Turn::Go,
            Some(SignIn::Trying) => Turn::Wait,
            Some(SignIn::Refused) => Turn::Refused,
        }
    }

    fn tell<T>(&mut self, account: &str, result: &Result<T, String>) {
        match result {
            Err(e) if e == WRONG_PASSWORD => self.0.insert(account.into(), SignIn::Refused),
            // No answer says nothing about the password: let the next camera try.
            Err(e) if e.starts_with("Device connection") => self.0.remove(account),
            _ => self.0.insert(account.into(), SignIn::Accepted),
        };
    }
}

fn gate() -> std::sync::MutexGuard<'static, Gate> {
    static GATE: OnceLock<Mutex<Gate>> = OnceLock::new();
    GATE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// The person asked to try a refused password once more.
pub fn try_sign_in_again() {
    gate().0.retain(|_, s| *s != SignIn::Refused);
}

fn video_wait(fails: u32) -> Duration {
    Duration::from_secs((1 << fails.min(5)).min(20))
}

/// Starts a background loop that leaves its pictures in `to`; set `stop` to end it.
/// On screen + ffmpeg present → RTSP video at ~15 fps; otherwise a still picture every `still_ms`.
/// `wake` is called after a still or an error, for a window that is not redrawing all the time.
pub fn spawn(cfg: CamConfig, to: Mailbox, stop: Arc<AtomicBool>, wake: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        let mut session = Session::new(Duration::from_secs(3), Duration::from_secs(6), &cfg.user, &cfg.password);
        let account = format!("{}|{}|{}", cfg.host, cfg.user, cfg.password);
        let mut signed_in = false;
        let mut told_refused = false;
        // After the video fails, use stills for a while before trying video again: soon after a short
        // break, less and less often when it keeps failing.
        let mut video_fails = 0;
        let mut video_retry_at = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            let turn = gate().ask(&account);
            if turn != Turn::Go {
                if turn == Turn::Refused && !told_refused {
                    told_refused = true;
                    post(&to, Err(WRONG_PASSWORD.into()), false);
                    wake();
                }
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            told_refused = false;
            let want_video = signed_in && cfg.video.load(Ordering::Relaxed) && Instant::now() >= video_retry_at;
            if let (true, Some(ff)) = (want_video, crate::video::ffmpeg_path()) {
                let hd = cfg.hd.load(Ordering::Relaxed);
                let url = crate::video::live_url(&cfg.host, cfg.rtsp_port, &cfg.user, &cfg.password, cfg.channel, hd);
                let keep = || !stop.load(Ordering::Relaxed) && cfg.video.load(Ordering::Relaxed) && cfg.hd.load(Ordering::Relaxed) == hd;
                let mut pictures = false;
                let r = crate::video::play(&ff, &url, hd, keep, |img| {
                    post(&to, Ok(img), true);
                    pictures = true;
                    true
                });
                match r {
                    Ok(_) => continue,
                    Err(_) => {
                        // Stills keep the picture going meanwhile.
                        video_fails = if pictures { 1 } else { video_fails + 1 };
                        video_retry_at = Instant::now() + video_wait(video_fails);
                    }
                }
            }
            let result = fetch_once(&mut session, &cfg);
            gate().tell(&account, &result);
            let failed = result.is_err();
            signed_in = !failed;
            post(&to, result, false);
            wake();
            let began = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                // Read each time: the wait gets shorter when the camera comes into view.
                let still = cfg.still_ms.load(Ordering::Relaxed);
                if began.elapsed() >= Duration::from_millis(if failed { still * 3 } else { still }) {
                    break;
                }
                // Switch to video as soon as the camera is put on screen.
                if cfg.video.load(Ordering::Relaxed) && Instant::now() >= video_retry_at && !failed {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    });
}

/// A pretend device that signs people in, for tests.
#[cfg(test)]
mod sign_in_tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    const NONCE: &str = "abc123";

    /// Answers `n` requests with `offers`, or "ok" when `accept` likes the Authorization header.
    fn device(offers: &'static [&'static str], n: usize, accept: impl Fn(usize, &str) -> bool + Send + 'static) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/ISAPI/x?a=1", l.local_addr().unwrap());
        let t = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for i in 0..n {
                let (mut s, _) = l.accept().unwrap();
                let mut auth = String::new();
                for line in BufReader::new(s.try_clone().unwrap()).lines() {
                    let line = line.unwrap();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(v) = line.strip_prefix("Authorization: ") {
                        auth = v.to_string();
                    }
                }
                let ok = !auth.is_empty() && accept(i, &auth);
                let head = if ok { "HTTP/1.1 200 OK\r\n".to_string() } else { offers.iter().fold("HTTP/1.1 401 No\r\n".to_string(), |h, o| h + &format!("WWW-Authenticate: {o}\r\n")) };
                write!(s, "{head}Content-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
                seen.push(auth);
            }
            seen
        });
        (url, t)
    }

    fn session(pass: &str) -> Session {
        Session::new(Duration::from_secs(3), Duration::from_secs(3), "admin", pass)
    }

    /// What the answer has to be, worked out from its own parts.
    fn right(way: Way, auth: &str) -> bool {
        let g = |k| param(auth, k).unwrap_or_default();
        let ha1 = way.hash("admin:rec:pw");
        let ha2 = way.hash("GET:/ISAPI/x?a=1");
        g("nonce") == NONCE && g("response") == way.hash(&format!("{ha1}:{NONCE}:{}:{}:auth:{ha2}", g("nc"), g("cnonce")))
    }

    #[test]
    fn known_digest_answer() {
        // The example of RFC 2617, section 3.5.
        let c = Challenge::pick([r#"Digest realm="testrealm@host.com", qop="auth,auth-int", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", opaque="5ccc069c403ebaf9f0171e9517f40e41""#]).unwrap();
        let a = c.answer("GET", "Mufasa", "Circle Of Life", "/dir/index.html", 1, "0a4f113b");
        assert_eq!(param(&a, "response").as_deref(), Some("6629fae49393a05397450978507c4ef1"));
        assert_eq!(param(&a, "opaque").as_deref(), Some("5ccc069c403ebaf9f0171e9517f40e41"));
    }

    #[test]
    fn signs_in_to_a_recorder_that_only_takes_sha256() {
        let (url, t) = device(&[r#"Digest realm="rec", nonce="abc123", qop="auth", algorithm=SHA-256"#], 2, |_, a| right(Way::Sha256, a));
        assert_eq!(session("pw").get(&url).unwrap(), b"ok");
        assert!(t.join().unwrap()[1].contains("algorithm=SHA-256"));
    }

    #[test]
    fn finds_the_md5_offer_wherever_it_is() {
        let offers = [r#"Digest realm="r", nonce="n", algorithm=SHA-512-256"#, r#"Digest realm="r", nonce="n", algorithm=SHA-256"#, r#"Digest realm="r", nonce="n""#, r#"Basic realm="r""#];
        assert_eq!(Challenge::pick(offers).unwrap().way, Way::Md5);
        assert_eq!(Challenge::pick([offers[3], offers[1]]).unwrap().way, Way::Sha256);
        assert_eq!(Challenge::pick([offers[0]]), None);
    }

    #[test]
    fn the_second_picture_takes_one_request() {
        let (url, t) = device(&[r#"Digest realm="rec", nonce="abc123", qop="auth""#], 3, |_, a| right(Way::Md5, a));
        let mut s = session("pw");
        assert!(s.get(&url).is_ok() && s.get(&url).is_ok());
        let seen = t.join().unwrap();
        assert_eq!(param(&seen[1], "nc").as_deref(), Some("00000001"));
        assert_eq!(param(&seen[2], "nc").as_deref(), Some("00000002"));
    }

    #[test]
    fn an_old_challenge_is_not_taken_for_a_wrong_password() {
        // Request 2 comes with the old challenge and is turned away; after that every picture asks anew.
        let (url, t) = device(&[r#"Digest realm="rec", nonce="abc123", qop="auth""#], 6, |i, a| i != 2 && right(Way::Md5, a));
        let mut s = session("pw");
        assert!((0..3).all(|_| s.get(&url).is_ok()));
        assert!(t.join().unwrap()[4].is_empty());
    }

    #[test]
    fn a_wrong_password_is_sent_once() {
        let (url, t) = device(&[r#"Digest realm="rec", nonce="abc123", qop="auth""#], 2, |_, a| right(Way::Md5, a));
        assert_eq!(session("nope").get(&url).unwrap_err(), WRONG_PASSWORD);
        assert_eq!(t.join().unwrap().iter().filter(|a| !a.is_empty()).count(), 1);
    }

    #[test]
    fn only_the_newest_picture_waits() {
        let to = Mailbox::default();
        for i in 1..=50 {
            post(&to, Ok(ColorImage::new([i, 1], Color32::BLACK)), true);
        }
        post(&to, Err("gone".into()), false);
        let n = std::mem::take(&mut *lock(&to));
        assert_eq!(n.picture.unwrap().img.size, [50, 1]);
        assert_eq!(n.status, Some(Err("gone".into())));
    }

    #[test]
    fn big_pictures_get_smaller() {
        let mut jpg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(2560, 1440, image::Rgb([200, 30, 30])).write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
        let c = decode(jpg.get_ref()).unwrap();
        assert_eq!(c.size, [1280, 720]);
        let p = c.pixels[640 * 720];
        assert!(p.r() > 190 && p.g() < 45 && p.a() == 255, "{p:?}");
        assert!(decode(b"<html>").is_err());
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;

    #[test]
    fn a_wrong_password_is_tried_once_for_all_cameras() {
        let mut g = Gate::default();
        assert_eq!(g.ask("nvr"), Turn::Go);
        assert_eq!(g.ask("nvr"), Turn::Wait);
        g.tell::<()>("nvr", &Err(WRONG_PASSWORD.into()));
        assert_eq!(g.ask("nvr"), Turn::Refused);
        assert_eq!(g.ask("other nvr"), Turn::Go);
    }

    #[test]
    fn video_comes_back_soon_after_a_break() {
        assert_eq!([1, 2, 3, 9].map(|n| video_wait(n).as_secs()), [2, 4, 8, 20]);
    }

    #[test]
    fn no_answer_lets_the_next_camera_try() {
        let mut g = Gate::default();
        g.ask("nvr");
        g.tell::<()>("nvr", &Err("Device connection exception: timed out".into()));
        assert_eq!(g.ask("nvr"), Turn::Go);
        g.tell("nvr", &Ok(()));
        assert_eq!((g.ask("nvr"), g.ask("nvr")), (Turn::Go, Turn::Go));
    }
}
