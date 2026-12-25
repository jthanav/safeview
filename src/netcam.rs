//! Fetches still pictures from a camera on the local network, about once a second,
//! with Basic or Digest sign-in.
use base64::Engine;
use egui::ColorImage;
use md5::{Digest, Md5};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

pub const REFRESH_MS: u64 = 1000;
/// Cameras nobody is looking at only report in, so the recorder is not asked for a picture of each one every second.
pub const BACKGROUND_MS: u64 = 15_000;
pub const DEFAULT_PATH: &str = "/ISAPI/Streaming/channels/{ch}01/picture";

pub struct NetFrame {
    pub device_id: u32,
    pub result: Result<ColorImage, String>,
    /// From the video stream, not a still picture.
    pub video: bool,
}

pub struct CamConfig {
    /// Set by the app while this camera is on screen in Live: play video instead of stills.
    pub video: Arc<AtomicBool>,
    pub hd: Arc<AtomicBool>,
    /// Time between still pictures.
    pub still_ms: Arc<AtomicU64>,
    pub device_id: u32,
    pub host: String,
    pub user: String,
    pub password: String,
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

fn md5_hex(s: &str) -> String {
    let mut h = Md5::new();
    h.update(s.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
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

fn auth_header(challenge: &str, user: &str, pass: &str, uri: &str, nc: u32) -> String {
    if challenge.trim_start().to_ascii_lowercase().starts_with("basic") {
        let token = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
        return format!("Basic {token}");
    }
    let realm = param(challenge, "realm").unwrap_or_default();
    let nonce = param(challenge, "nonce").unwrap_or_default();
    let opaque = param(challenge, "opaque");
    let qop = param(challenge, "qop");
    let cnonce = format!("{:016x}", crate::model::hash64(nc as u64 ^ 0x5eed));
    let ha1 = md5_hex(&format!("{user}:{realm}:{pass}"));
    let ha2 = md5_hex(&format!("GET:{uri}"));
    let ncs = format!("{nc:08x}");
    let mut h = if qop.as_deref().map_or(false, |q| q.split(',').any(|x| x.trim() == "auth")) {
        let resp = md5_hex(&format!("{ha1}:{nonce}:{ncs}:{cnonce}:auth:{ha2}"));
        format!(
            "Digest username=\"{user}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\", qop=auth, nc={ncs}, cnonce=\"{cnonce}\", response=\"{resp}\""
        )
    } else {
        let resp = md5_hex(&format!("{ha1}:{nonce}:{ha2}"));
        format!("Digest username=\"{user}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\", response=\"{resp}\"")
    };
    if let Some(o) = opaque {
        h.push_str(&format!(", opaque=\"{o}\""));
    }
    h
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

/// GET with Basic or Digest sign-in (asks once without, then answers the challenge).
pub fn get_bytes(agent: &ureq::Agent, url: &str, user: &str, pass: &str, nc: u32) -> Result<Vec<u8>, String> {
    if crate::vault::is_sealed(pass) {
        return Err("The saved password could not be read. Type it in again in Device Settings.".into());
    }
    let uri = url
        .splitn(4, '/')
        .nth(3)
        .map(|p| format!("/{p}"))
        .unwrap_or_else(|| "/".into());
    match agent.get(url).call() {
        Ok(r) => read_body(r),
        Err(ureq::Error::Status(401, r)) => {
            let challenge = r.header("WWW-Authenticate").unwrap_or("").to_string();
            let auth = auth_header(&challenge, user, pass, &uri, nc);
            match agent.get(url).set("Authorization", &auth).call() {
                Ok(r) => read_body(r),
                Err(ureq::Error::Status(401, _)) => Err(WRONG_PASSWORD.into()),
                Err(ureq::Error::Status(c, _)) => Err(format!("The device answered with error {c}.")),
                Err(e) => Err(format!("Device connection exception: {e}")),
            }
        }
        Err(ureq::Error::Status(c, _)) => Err(format!("The device answered with error {c}.")),
        Err(e) => Err(format!("Device connection exception: {e}")),
    }
}

pub fn fetch_once(agent: &ureq::Agent, cfg: &CamConfig, nc: u32) -> Result<ColorImage, String> {
    let url = snapshot_url(&cfg.host, &cfg.path, cfg.channel);
    let bytes = get_bytes(agent, &url, &cfg.user, &cfg.password, nc)?;
    let img = image::load_from_memory(&bytes).map_err(|_| "The camera did not send a picture.".to_string())?;
    let img = if img.width() > 1280 {
        img.resize(1280, 1280, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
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

/// Asks the device who it is and which cameras it has. Blocking; call off the UI thread.
pub fn scan(host: &str, user: &str, pass: &str) -> Result<NvrInfo, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(4))
        .timeout(Duration::from_secs(8))
        .build();
    let info = get_bytes(&agent, &full_url(host, "/ISAPI/System/deviceInfo"), user, pass, 1)?;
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
    if let Ok(b) = get_bytes(&agent, &full_url(host, "/ISAPI/ContentMgmt/InputProxy/channels"), user, pass, 2) {
        out.channels = parse_channels(&String::from_utf8_lossy(&b));
    }
    if out.channels.is_empty() {
        out.channels = vec![NvrChannel { id: 1, name: if out.name.is_empty() { "Camera 01".into() } else { out.name.clone() }, online: Some(true) }];
    } else {
        out.is_nvr = true;
        if let Ok(b) = get_bytes(&agent, &full_url(host, "/ISAPI/ContentMgmt/InputProxy/channels/status"), user, pass, 3) {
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

/// Starts a background loop; set `stop` to end it.
/// On screen + ffmpeg present → RTSP video at ~15 fps; otherwise a still picture every `still_ms`.
pub fn spawn(cfg: CamConfig, tx: Sender<NetFrame>, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(3))
            .timeout(Duration::from_secs(6))
            .build();
        let account = format!("{}|{}|{}", cfg.host, cfg.user, cfg.password);
        let id = cfg.device_id;
        let mut nc = 1u32;
        let mut signed_in = false;
        let mut told_refused = false;
        // After the video fails, use stills for a while before trying video again.
        let mut video_retry_at = std::time::Instant::now();
        while !stop.load(Ordering::Relaxed) {
            let turn = gate().ask(&account);
            if turn != Turn::Go {
                if turn == Turn::Refused && !told_refused {
                    told_refused = true;
                    let _ = tx.send(NetFrame { device_id: id, result: Err(WRONG_PASSWORD.into()), video: false });
                }
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            told_refused = false;
            let want_video = signed_in && cfg.video.load(Ordering::Relaxed) && std::time::Instant::now() >= video_retry_at;
            if let (true, Some(ff)) = (want_video, crate::video::ffmpeg_path()) {
                let hd = cfg.hd.load(Ordering::Relaxed);
                let url = crate::video::live_url(&cfg.host, &cfg.user, &cfg.password, cfg.channel, hd);
                let (stop2, video2, hd2) = (stop.clone(), cfg.video.clone(), cfg.hd.clone());
                let keep = move || !stop2.load(Ordering::Relaxed) && video2.load(Ordering::Relaxed) && hd2.load(Ordering::Relaxed) == hd;
                let r = crate::video::play(&ff, &url, hd, keep, |img| tx.send(NetFrame { device_id: id, result: Ok(img), video: true }).is_ok());
                match r {
                    Ok(_) => continue,
                    Err(_) => {
                        // Stills keep the picture going; video is tried again in 20 s.
                        video_retry_at = std::time::Instant::now() + Duration::from_secs(20);
                    }
                }
            }
            let result = fetch_once(&agent, &cfg, nc);
            gate().tell(&account, &result);
            nc = nc.wrapping_add(1);
            let failed = result.is_err();
            signed_in = !failed;
            if tx.send(NetFrame { device_id: id, result, video: false }).is_err() {
                break;
            }
            let began = std::time::Instant::now();
            while !stop.load(Ordering::Relaxed) {
                // Read each time: the wait gets shorter when the camera comes into view.
                let still = cfg.still_ms.load(Ordering::Relaxed);
                if began.elapsed() >= Duration::from_millis(if failed { still * 3 } else { still }) {
                    break;
                }
                // Switch to video as soon as the camera is put on screen.
                if cfg.video.load(Ordering::Relaxed) && std::time::Instant::now() >= video_retry_at && !failed {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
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
    fn no_answer_lets_the_next_camera_try() {
        let mut g = Gate::default();
        g.ask("nvr");
        g.tell::<()>("nvr", &Err("Device connection exception: timed out".into()));
        assert_eq!(g.ask("nvr"), Turn::Go);
        g.tell("nvr", &Ok(()));
        assert_eq!((g.ask("nvr"), g.ask("nvr")), (Turn::Go, Turn::Go));
    }
}
