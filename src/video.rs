//! Smooth live video: runs ffmpeg on the camera's RTSP stream and reads raw frames.
//! Falls back to still pictures (netcam) when ffmpeg is missing or the stream fails.
use egui::{Color32, ColorImage};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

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
pub fn live_url(host: &str, port: u16, user: &str, pass: &str, channel: u32, hd: bool) -> String {
    let stream = if hd { 1 } else { 2 };
    let auth = if user.is_empty() || crate::vault::is_sealed(pass) { String::new() } else { format!("{}:{}@", enc(user), enc(pass)) };
    format!("rtsp://{auth}{}:{port}/Streaming/Channels/{channel}0{stream}", bare_host(host))
}

pub fn ffmpeg_args(input: &str, hd: bool) -> Vec<String> {
    let (w, h) = frame_size(hd);
    let vf = format!("fps={FPS},scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2");
    let mut a: Vec<String> = vec!["-hide_banner".into(), "-loglevel".into(), "error".into()];
    if input.starts_with("rtsp://") {
        // 5 s without data = give up (microseconds).
        a.extend(["-rtsp_transport", "tcp", "-timeout", "5000000"].map(String::from));
    }
    // Without these, ffmpeg watches the stream for a while to guess its frame rate and then throws
    // those frames away, so the first picture comes one or two key frames (seconds) later.
    a.extend(["-fpsprobesize", "0", "-flags", "low_delay"].map(String::from));
    if !hd {
        // The small stream is easy work; many cameras play at once.
        a.extend(["-threads", "1"].map(String::from));
    }
    a.extend(["-i".into(), input.into()]);
    a.extend(["-an", "-vf"].map(String::from));
    a.push(vf);
    a.extend(["-pix_fmt", "rgba", "-f", "rawvideo", "-"].map(String::from));
    a
}

/// A panic in another thread must not take the app down with it.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The end of what ffmpeg wrote to stderr. It has to be read all the time, or ffmpeg stops when the pipe is full.
type Said = std::thread::JoinHandle<Vec<u8>>;
const SAID_MAX: usize = 4096;

fn listen(mut err: impl Read + Send + 'static) -> Said {
    std::thread::spawn(move || {
        let mut tail = Vec::new();
        let mut buf = [0u8; 1024];
        while let Ok(n) = err.read(&mut buf) {
            if n == 0 {
                break;
            }
            tail.extend_from_slice(&buf[..n]);
            if tail.len() > SAID_MAX {
                tail.drain(..tail.len() - SAID_MAX);
            }
        }
        tail
    })
}

pub struct Stream {
    child: Arc<Mutex<Child>>,
    out: ChildStdout,
    said: Option<Said>,
    w: usize,
    h: usize,
}

impl Stream {
    pub fn open(ffmpeg: &PathBuf, input: &str, hd: bool) -> Result<Stream, String> {
        Self::start(ffmpeg, ffmpeg_args(input, hd), hd)
    }

    fn start(ffmpeg: &PathBuf, args: Vec<String>, hd: bool) -> Result<Stream, String> {
        let (w, h) = frame_size(hd);
        let mut c = Command::new(ffmpeg);
        c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        hide_window(&mut c);
        let mut child = c.spawn().map_err(|e| format!("Could not start ffmpeg: {e}"))?;
        let out = child.stdout.take().ok_or("no video output")?;
        let said = child.stderr.take().map(listen);
        Ok(Stream { child: Arc::new(Mutex::new(child)), out, said, w, h })
    }

    /// Next frame; None when the stream ended or broke.
    pub fn next(&mut self) -> Option<ColorImage> {
        // ffmpeg writes opaque RGBA, which is how egui keeps its pixels: read them where they will stay.
        let mut pixels = vec![Color32::TRANSPARENT; self.w * self.h];
        self.out.read_exact(bytemuck::cast_slice_mut(&mut pixels)).ok()?;
        Some(ColorImage { size: [self.w, self.h], pixels })
    }

    /// What ffmpeg said about a stream that ended.
    fn last_words(&mut self) -> Vec<u8> {
        end(&self.child);
        self.said.take().and_then(|s| s.join().ok()).unwrap_or_default()
    }
}

fn end(child: &Mutex<Child>) {
    let mut c = lock(child);
    let _ = c.kill();
    let _ = c.wait();
}

impl Drop for Stream {
    fn drop(&mut self) {
        end(&self.child);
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
        let Some(img) = s.next() else { return Err("The video stream stopped.".into()) };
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
            live_url("192.168.1.100", 554, "cctvapi", "p@ss:1", 1, false),
            "rtsp://cctvapi:p%40ss%3A1@192.168.1.100:554/Streaming/Channels/102"
        );
        assert_eq!(live_url("http://10.0.0.5:8080/", 8554, "a", "b", 12, true), "rtsp://a:b@10.0.0.5:8554/Streaming/Channels/1201");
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
        let mut args = ffmpeg_args("testsrc=size=320x240:rate=15:duration=1", false);
        let i = args.iter().position(|a| a == "-i").unwrap();
        args.insert(i, "lavfi".into());
        args.insert(i, "-f".into());
        let mut st = Stream::start(&ff, args, false).unwrap();
        let f = st.next().unwrap();
        assert_eq!(f.size, [640, 360]);
        // Letter-boxed 4:3 picture: left edge is padding (black), middle is not.
        assert_eq!(f.pixels[360 / 2 * 640], Color32::BLACK);
        assert!(f.pixels.iter().all(|p| p.a() == 255));
        assert!(f.pixels[360 / 2 * 640..][..640].iter().any(|p| p.r() > 100));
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
pub fn playback_url(host: &str, port: u16, user: &str, pass: &str, channel: u32, start_lsec: i64) -> String {
    let t = chrono::DateTime::from_timestamp(start_lsec, 0)
        .map(|d| d.naive_utc().format("%Y%m%dT%H%M%SZ").to_string())
        .unwrap_or_default();
    let auth = if user.is_empty() || crate::vault::is_sealed(pass) { String::new() } else { format!("{}:{}@", enc(user), enc(pass)) };
    format!("rtsp://{auth}{}:{port}/Streaming/tracks/{channel}01?starttime={t}", bare_host(host))
}

/// The newest picture of a stream. Older ones are dropped, so nothing piles up while the window is not drawn.
#[derive(Default)]
struct Playing {
    picture: Option<ColorImage>,
    /// Frames so far. ffmpeg fills gaps to a steady `FPS`, so this is also how far into the recording we are.
    frames: u64,
    ended: Option<Result<(), String>>,
    child: Option<Arc<Mutex<Child>>>,
}

/// A recording being played in the background.
pub struct Background {
    stop: Arc<AtomicBool>,
    now: Arc<Mutex<Playing>>,
}

pub struct News {
    /// The newest picture, if there is a new one, and its time in seconds after the start.
    pub picture: Option<(ColorImage, f64)>,
    /// Ok = the recording ended, Err = why it could not be played.
    pub ended: Option<Result<(), String>>,
}

impl Background {
    pub fn start(url: String, hd: bool) -> Background {
        let args = ffmpeg_args(&url, hd);
        Self::start_with(args, url, hd)
    }

    fn start_with(args: Vec<String>, url: String, hd: bool) -> Background {
        let stop = Arc::new(AtomicBool::new(false));
        let now = Arc::new(Mutex::new(Playing::default()));
        let (stop2, now2) = (stop.clone(), now.clone());
        std::thread::spawn(move || {
            let r = Self::run(args, &url, hd, &stop2, &now2);
            lock(&now2).ended = Some(r);
        });
        Background { stop, now }
    }

    fn run(args: Vec<String>, url: &str, hd: bool, stop: &AtomicBool, now: &Mutex<Playing>) -> Result<(), String> {
        let ff = ffmpeg_path().ok_or("ffmpeg was not found next to the app.")?;
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut s = Stream::start(&ff, args, hd)?;
        lock(now).child = Some(s.child.clone());
        // `drop` sets `stop` before it looks for the child, so one of the two always ends it.
        while !stop.load(Ordering::SeqCst) {
            let Some(img) = s.next() else {
                let said = s.last_words();
                let shown = lock(now).frames > 0;
                return if shown || stop.load(Ordering::SeqCst) { Ok(()) } else { Err(recording_error(&said, url)) };
            };
            let mut n = lock(now);
            n.picture = Some(img);
            n.frames += 1;
        }
        Ok(())
    }

    pub fn news(&self) -> News {
        let mut n = lock(&self.now);
        let at = n.frames.saturating_sub(1) as f64 / FPS as f64;
        News { picture: n.picture.take().map(|p| (p, at)), ended: n.ended.take() }
    }
}

impl Drop for Background {
    /// Ends the connection to the recorder now, not when its next picture arrives: it allows only a few.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(c) = lock(&self.now).child.take() {
            let _ = lock(&c).kill();
        }
    }
}

#[cfg(test)]
mod playback_tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
        let from = Instant::now();
        while !done() {
            assert!(from.elapsed() < Duration::from_secs(15), "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A generated picture instead of a recorder.
    fn generated(source: &str) -> Background {
        let mut args = ffmpeg_args(source, false);
        let i = args.iter().position(|a| a == "-i").unwrap();
        args.splice(i..i, ["-re", "-f", "lavfi"].map(String::from));
        Background::start_with(args, String::new(), false)
    }

    #[test]
    fn keeps_only_the_newest_picture_and_counts_time() {
        if ffmpeg_path().is_none() {
            return;
        }
        let b = generated("testsrc=size=320x240:rate=15:duration=1");
        let mut ended = None;
        wait_for("the end", || {
            ended = lock(&b.now).ended.clone();
            ended.is_some()
        });
        assert_eq!(ended, Some(Ok(())));
        let n = b.news();
        let (_, at) = n.picture.expect("the last picture");
        assert!((0.8..1.1).contains(&at), "{at}");
        assert!(b.news().picture.is_none());
    }

    #[test]
    fn leaving_a_recording_ends_ffmpeg_at_once() {
        if ffmpeg_path().is_none() {
            return;
        }
        let b = generated("testsrc=size=320x240:rate=15");
        wait_for("a picture", || lock(&b.now).frames > 0);
        let child = lock(&b.now).child.clone().unwrap();
        drop(b);
        wait_for("ffmpeg to end", || matches!(lock(&child).try_wait(), Ok(Some(_))));
    }

    #[test]
    fn says_why_a_recording_does_not_play() {
        if ffmpeg_path().is_none() {
            return;
        }
        let b = Background::start("rtsp://u:secret@127.0.0.1:1/Streaming/tracks/101".into(), false);
        let mut ended = None;
        wait_for("an answer", || {
            ended = b.news().ended;
            ended.is_some()
        });
        let e = ended.unwrap().unwrap_err();
        assert!(e.contains("did not answer") && !e.contains("secret"), "{e}");
    }

    #[test]
    fn builds_playback_url_in_local_time() {
        // 2026-12-08 14:30:05 local
        let t = chrono::NaiveDate::from_ymd_opt(2026, 12, 8).unwrap().and_hms_opt(14, 30, 5).unwrap().and_utc().timestamp();
        assert_eq!(
            playback_url("192.168.1.100", 554, "cctvapi", "pw", 1, t),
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
    let port: u16 = get("--rtsp-port").map_or(Ok(RTSP_PORT), |p| p.parse()).map_err(|_| "--rtsp-port must be a number")?;
    let url = playback_url(&host, port, &user, &pass, ch, start.and_utc().timestamp());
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
    // Not only "401": the address in the message has it too, for camera 4 or at 14:01.
    if text.contains("401 Unauthorized") {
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
        let url = playback_url("192.168.1.100", 554, "cctvapi", "p@ss", 1, 0);
        let e = recording_error(format!("Error opening input file {url}.").as_bytes(), &url);
        assert!(!e.contains("p%40ss") && !e.contains("cctvapi"), "{e}");
        assert!(e.contains("192.168.1.100"));
        assert_eq!(recording_error(b"method DESCRIBE failed: 401 Unauthorized", &url), "Wrong user name or password.");
        let url = playback_url("192.168.1.100", 554, "cctvapi", "p", 4, 0);
        let e = recording_error(format!("Connection refused\nError opening input file {url}.").as_bytes(), &url);
        assert!(e.contains("did not answer"), "{e}");
    }
}
