//! Smooth live video: runs ffmpeg on the camera's RTSP stream and reads raw frames.
//! Falls back to still pictures (netcam) when ffmpeg is missing or the stream fails.
use egui::ColorImage;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

pub const RTSP_PORT: u16 = 554;
pub const FPS: u32 = 15;

/// Picture size we ask ffmpeg for (letter-boxed to keep the aspect ratio).
pub fn frame_size(hd: bool) -> (usize, usize) {
    if hd {
        (1280, 720)
    } else {
        (640, 360)
    }
}

/// Where ffmpeg is: next to safeview(.exe) first, then on PATH.
pub fn ffmpeg_path() -> Option<PathBuf> {
    static FOUND: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
            let mut tries = Vec::new();
            if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
                tries.push(dir.join(exe));
            }
            tries.push(PathBuf::from(exe));
            // Programs started from the Dock or by Claude Desktop don't get Homebrew's PATH.
            #[cfg(target_os = "macos")]
            tries.extend(["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"].map(PathBuf::from));
            tries.into_iter().find(|p| {
                let mut c = Command::new(p);
                c.arg("-version").stdout(Stdio::null()).stderr(Stdio::null());
                hide_window(&mut c);
                c.status().map(|s| s.success()).unwrap_or(false)
            })
        })
        .clone()
}

fn hide_window(_c: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        _c.creation_flags(CREATE_NO_WINDOW);
    }
}

/// "http://192.168.1.100:80/" → "192.168.1.100"
pub fn bare_host(host: &str) -> String {
    let h = host.trim();
    let h = h.strip_prefix("http://").or_else(|| h.strip_prefix("https://")).unwrap_or(h);
    let h = h.split('/').next().unwrap_or("");
    let h = h.rsplit_once('@').map(|(_, r)| r).unwrap_or(h);
    match h.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name.to_string(),
        _ => h.to_string(),
    }
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Hikvision live stream: channel 1 → 101 (main) / 102 (sub).
pub fn live_url(host: &str, user: &str, pass: &str, channel: u32, hd: bool) -> String {
    let stream = if hd { 1 } else { 2 };
    let auth = if user.is_empty() || crate::vault::is_sealed(pass) { String::new() } else { format!("{}:{}@", enc(user), enc(pass)) };
    format!("rtsp://{auth}{}:{RTSP_PORT}/Streaming/Channels/{channel}0{stream}", bare_host(host))
}

pub fn ffmpeg_args(input: &str, hd: bool) -> Vec<String> {
    let (w, h) = frame_size(hd);
    let vf = format!("fps={FPS},scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2");
    let mut a: Vec<String> = vec!["-hide_banner".into(), "-loglevel".into(), "error".into()];
    if input.starts_with("rtsp://") {
        // 5 s without data = give up (microseconds).
        a.extend(["-rtsp_transport", "tcp", "-timeout", "5000000"].map(String::from));
    }
    a.extend(["-fflags", "nobuffer", "-flags", "low_delay", "-i"].map(String::from));
    a.push(input.into());
    a.extend(["-an", "-vf"].map(String::from));
    a.push(vf);
    a.extend(["-pix_fmt", "rgba", "-f", "rawvideo", "-"].map(String::from));
    a
}

pub struct Stream {
    child: Child,
    w: usize,
    h: usize,
}

impl Stream {
    pub fn open(ffmpeg: &PathBuf, input: &str, hd: bool) -> Result<Stream, String> {
        let (w, h) = frame_size(hd);
        let mut c = Command::new(ffmpeg);
        c.args(ffmpeg_args(input, hd)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        hide_window(&mut c);
        let child = c.spawn().map_err(|e| format!("Could not start ffmpeg: {e}"))?;
        Ok(Stream { child, w, h })
    }

    /// Next frame; Err when the stream ended or broke.
    pub fn next(&mut self) -> Result<ColorImage, String> {
        let mut buf = vec![0u8; self.w * self.h * 4];
        let out = self.child.stdout.as_mut().ok_or("no video output")?;
        out.read_exact(&mut buf).map_err(|_| "The video stream stopped.".to_string())?;
        Ok(ColorImage::from_rgba_unmultiplied([self.w, self.h], &buf))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Plays until `keep_going` says stop. Returns how many frames were shown.
pub fn play(
    ffmpeg: &PathBuf,
    input: &str,
    hd: bool,
    keep_going: impl Fn() -> bool,
    mut on_frame: impl FnMut(ColorImage) -> bool,
) -> Result<u64, String> {
    let mut s = Stream::open(ffmpeg, input, hd)?;
    let mut n = 0;
    while keep_going() {
        let img = s.next()?;
        n += 1;
        if !on_frame(img) {
            break;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_hikvision_rtsp_url() {
        assert_eq!(
            live_url("192.168.1.100", "cctvapi", "p@ss:1", 1, false),
            "rtsp://cctvapi:p%40ss%3A1@192.168.1.100:554/Streaming/Channels/102"
        );
        assert_eq!(live_url("http://10.0.0.5:8080/", "a", "b", 12, true), "rtsp://a:b@10.0.0.5:554/Streaming/Channels/1201");
    }

    #[test]
    fn strips_host() {
        assert_eq!(bare_host("192.168.1.100:80"), "192.168.1.100");
        assert_eq!(bare_host("https://nvr.local/x"), "nvr.local");
    }

    /// Needs ffmpeg on PATH: reads frames from a generated test picture.
    #[test]
    fn reads_frames_from_ffmpeg() {
        let Some(ff) = ffmpeg_path() else { return };
        // A generated 4:3 test picture (lavfi) instead of a camera.
        let mut c = Command::new(&ff);
        let mut args = ffmpeg_args("testsrc=size=320x240:rate=15:duration=1", false);
        let i = args.iter().position(|a| a == "-i").unwrap();
        args.insert(i, "lavfi".into());
        args.insert(i, "-f".into());
        c.args(args).stdout(Stdio::piped()).stderr(Stdio::null());
        let child = c.spawn().unwrap();
        let mut st = Stream { child, w: 640, h: 360 };
        let f = st.next().unwrap();
        assert_eq!(f.size, [640, 360]);
        // Letter-boxed 4:3 picture: left edge is padding (black), middle is not.
        assert_eq!(f.pixels[360 / 2 * 640].r(), 0);
    }
}

#[cfg(test)]
mod rtsp_e2e {
    /// Manual check against a real stream:
    /// `SAFEVIEW_TEST_RTSP=rtsp://user:pass@192.168.1.100:554/Streaming/Channels/102 cargo test rtsp_e2e -- --ignored`
    #[test]
    #[ignore]
    fn plays_from_rtsp() {
        let Ok(url) = std::env::var("SAFEVIEW_TEST_RTSP") else { return };
        let ff = super::ffmpeg_path().expect("ffmpeg");
        let mut n = 0;
        let got = super::play(&ff, &url, false, || true, |img| {
            assert_eq!(img.size, [640, 360]);
            n += 1;
            n < 30
        })
        .unwrap();
        assert_eq!(got, 30);
    }
}

/// Hikvision recording: channel 1 → track 101, from `start` (local time, written with a Z as the NVR expects).
pub fn playback_url(host: &str, user: &str, pass: &str, channel: u32, start_lsec: i64) -> String {
    let t = chrono::DateTime::from_timestamp(start_lsec, 0)
        .map(|d| d.naive_utc().format("%Y%m%dT%H%M%SZ").to_string())
        .unwrap_or_default();
    let auth = if user.is_empty() || crate::vault::is_sealed(pass) { String::new() } else { format!("{}:{}@", enc(user), enc(pass)) };
    format!("rtsp://{auth}{}:{RTSP_PORT}/Streaming/tracks/{channel}01?starttime={t}", bare_host(host))
}

/// A recording being played in the background; frames arrive on `rx`.
pub struct Background {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub rx: std::sync::mpsc::Receiver<Result<ColorImage, String>>,
}

impl Background {
    /// `frames`: Some(1) = just one picture (paused / seeking), None = keep playing.
    pub fn start(url: String, hd: bool, frames: Option<u64>) -> Background {
        use std::sync::atomic::{AtomicBool, Ordering};
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let s2 = stop.clone();
        std::thread::spawn(move || {
            let Some(ff) = ffmpeg_path() else {
                let _ = tx.send(Err("ffmpeg was not found next to SafeView.".into()));
                return;
            };
            let mut left = frames;
            let r = play(&ff, &url, hd, || !s2.load(Ordering::Relaxed), |img| {
                if tx.send(Ok(img)).is_err() {
                    return false;
                }
                match &mut left {
                    Some(n) => {
                        *n -= 1;
                        *n > 0
                    }
                    None => true,
                }
            });
            if let Err(e) = r {
                if !s2.load(Ordering::Relaxed) {
                    let _ = tx.send(Err(e));
                }
            }
        });
        Background { stop, rx }
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(test)]
mod playback_tests {
    #[test]
    fn builds_playback_url_in_local_time() {
        // 2026-12-08 14:30:05 local
        let t = chrono::NaiveDate::from_ymd_opt(2026, 12, 8).unwrap().and_hms_opt(14, 30, 5).unwrap().and_utc().timestamp();
        assert_eq!(
            super::playback_url("192.168.1.100", "cctvapi", "pw", 1, t),
            "rtsp://cctvapi:pw@192.168.1.100:554/Streaming/tracks/101?starttime=20261208T143005Z"
        );
    }
}

/// Command line: save a recording from the NVR as an MP4 file (no re-encoding).
/// `safeview clip --host 192.168.1.100 --user cctvapi --pass ... --ch 1 --from "2026-12-09 10:30:00" --secs 120 -o clip.mp4`
pub fn clip_cli(args: &[String]) -> Result<String, String> {
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let host = get("--host").unwrap_or_else(|| "192.168.1.100".into());
    let user = get("--user").unwrap_or_else(|| "cctvapi".into());
    let pass = get("--pass").or_else(|| std::env::var("SAFEVIEW_PASS").ok()).ok_or("Please give --pass (or set SAFEVIEW_PASS).")?;
    let ch: u32 = get("--ch").unwrap_or_else(|| "1".into()).parse().map_err(|_| "--ch must be a number")?;
    let from = get("--from").ok_or("Please give --from \"YYYY-MM-DD HH:MM:SS\" (shop time).")?;
    let secs: u32 = get("--secs").unwrap_or_else(|| "60".into()).parse().map_err(|_| "--secs must be a number")?;
    let start = chrono::NaiveDateTime::parse_from_str(&from, "%Y-%m-%d %H:%M:%S").map_err(|_| "--from must look like 2026-12-09 10:30:00")?;
    let out = get("-o").unwrap_or_else(|| format!("clip_ch{ch}_{}.mp4", start.format("%Y%m%d_%H%M%S")));
    let url = playback_url(&host, &user, &pass, ch, start.and_utc().timestamp());
    save_clip(&url, secs, std::path::Path::new(&out))?;
    Ok(out)
}

/// ffmpeg repeats the address, sign-in included, in its messages; take the sign-in out.
fn hide_sign_in(text: &str, url: &str) -> String {
    match url.strip_prefix("rtsp://").and_then(|u| u.rsplit_once('@')) {
        Some((auth, _)) => text.replace(&format!("{auth}@"), ""),
        None => text.to_string(),
    }
}

fn recording_error(stderr: &[u8], url: &str) -> String {
    let text = hide_sign_in(&String::from_utf8_lossy(stderr), url);
    if text.contains("401") {
        return "Wrong user name or password.".into();
    }
    if ["Connection refused", "timed out", "No route to host", "unreachable", "Host is down"].iter().any(|m| text.contains(m)) {
        return "Device connection exception: the recorder did not answer.".into();
    }
    let last = text.lines().last().unwrap_or("").trim();
    format!("No recording could be read at that time. {last}").trim().to_string()
}

/// Saves `secs` seconds of a recording as MP4 without re-encoding. Blocking, about as long as the clip itself.
/// The file only appears under its own name once it is complete.
pub fn save_clip(url: &str, secs: u32, out: &std::path::Path) -> Result<(), String> {
    let ff = ffmpeg_path().ok_or("ffmpeg was not found (put ffmpeg next to safeview or on PATH).")?;
    let mut part = out.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let mut c = Command::new(ff);
    c.args(["-hide_banner", "-loglevel", "error", "-y", "-rtsp_transport", "tcp", "-timeout", "10000000", "-i", url])
        .args(["-t", &secs.to_string(), "-an", "-c:v", "copy", "-movflags", "+faststart", "-f", "mp4"])
        .arg(&part)
        .stdin(Stdio::null());
    hide_window(&mut c);
    let r = c.output().map_err(|e| format!("Could not start ffmpeg: {e}"))?;
    let size = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if !r.status.success() || size == 0 {
        let _ = std::fs::remove_file(&part);
        return Err(recording_error(&r.stderr, url));
    }
    std::fs::rename(&part, out).map_err(|e| format!("Could not save {}: {e}", out.display()))
}

/// One picture (JPEG) out of a recording.
pub fn recorded_picture(url: &str) -> Result<Vec<u8>, String> {
    let ff = ffmpeg_path().ok_or("ffmpeg was not found (put ffmpeg next to safeview or on PATH).")?;
    let mut c = Command::new(ff);
    c.args(["-hide_banner", "-loglevel", "error", "-rtsp_transport", "tcp", "-timeout", "10000000", "-i", url])
        .args(["-an", "-frames:v", "1", "-q:v", "3", "-c:v", "mjpeg", "-f", "image2pipe", "-"])
        .stdin(Stdio::null());
    hide_window(&mut c);
    let r = c.output().map_err(|e| format!("Could not start ffmpeg: {e}"))?;
    if !r.status.success() || r.stdout.is_empty() {
        return Err(recording_error(&r.stderr, url));
    }
    Ok(r.stdout)
}

#[cfg(test)]
mod clip_tests {
    use super::*;

    #[test]
    fn password_never_shows_in_errors() {
        let url = playback_url("192.168.1.100", "cctvapi", "p@ss", 1, 0);
        let e = recording_error(format!("Error opening input file {url}.").as_bytes(), &url);
        assert!(!e.contains("p%40ss") && !e.contains("cctvapi"), "{e}");
        assert!(e.contains("192.168.1.100"));
        assert_eq!(recording_error(b"method DESCRIBE failed: 401 Unauthorized", &url), "Wrong user name or password.");
    }
}
