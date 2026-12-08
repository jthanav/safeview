//! Fetches still pictures from a camera on the local network, about once a second,
//! with Basic or Digest sign-in.
use base64::Engine;
use egui::ColorImage;
use md5::{Digest, Md5};
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

pub const REFRESH_MS: u64 = 1000;
pub const DEFAULT_PATH: &str = "/ISAPI/Streaming/channels/{ch}01/picture";

pub struct NetFrame {
    pub device_id: u32,
    pub result: Result<ColorImage, String>,
}

pub struct CamConfig {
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

pub fn fetch_once(agent: &ureq::Agent, cfg: &CamConfig, nc: u32) -> Result<ColorImage, String> {
    let url = snapshot_url(&cfg.host, &cfg.path, cfg.channel);
    let uri = url
        .splitn(4, '/')
        .nth(3)
        .map(|p| format!("/{p}"))
        .unwrap_or_else(|| "/".into());
    let bytes = match agent.get(&url).call() {
        Ok(r) => read_body(r)?,
        Err(ureq::Error::Status(401, r)) => {
            let challenge = r.header("WWW-Authenticate").unwrap_or("").to_string();
            let auth = auth_header(&challenge, &cfg.user, &cfg.password, &uri, nc);
            match agent.get(&url).set("Authorization", &auth).call() {
                Ok(r) => read_body(r)?,
                Err(ureq::Error::Status(401, _)) => return Err("Wrong user name or password.".into()),
                Err(ureq::Error::Status(c, _)) => return Err(format!("The camera answered with error {c}.")),
                Err(e) => return Err(format!("Device connection exception: {e}")),
            }
        }
        Err(ureq::Error::Status(c, _)) => return Err(format!("The camera answered with error {c}.")),
        Err(e) => return Err(format!("Device connection exception: {e}")),
    };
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

/// Starts a background fetch loop; set `stop` to end it.
pub fn spawn(cfg: CamConfig, tx: Sender<NetFrame>, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(3))
            .timeout(Duration::from_secs(6))
            .build();
        let mut nc = 1u32;
        while !stop.load(Ordering::Relaxed) {
            let result = fetch_once(&agent, &cfg, nc);
            nc = nc.wrapping_add(1);
            let failed = result.is_err();
            if tx.send(NetFrame { device_id: cfg.device_id, result }).is_err() {
                break;
            }
            let wait = if failed { REFRESH_MS * 3 } else { REFRESH_MS };
            let mut waited = 0;
            while waited < wait && !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
                waited += 100;
            }
        }
    });
}
