//! How `vigil` (command line and MCP) reaches the open app: one line of JSON each way over a
//! loopback connection. The port and a random key are in `control.json` in the data folder,
//! which only this user can read.
use crate::model::data_dir;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const ANSWER_WAIT: Duration = Duration::from_secs(8);
/// A window that hangs must not keep a new one from opening.
const HAND_OVER_WAIT: Duration = Duration::from_secs(3);
const LAUNCH_WAIT: Duration = Duration::from_secs(20);
/// The app's answer to every order while it waits for the lock code.
pub const LOCKED: &str = "Vigil is locked. Open the app and type the lock code first.";
const MAX_LINE: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Screen {
    Map,
    /// The menu calls it Cameras.
    #[serde(alias = "cameras")]
    Home,
    Live,
    Playback,
    Bills,
    Messages,
    /// The menu calls it Settings.
    #[serde(alias = "settings")]
    Me,
}

/// What the app can be told to do. Times are "local seconds" (the app's clock).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum Order {
    State,
    /// Vigil was started a second time: come to the front, and take in the map file it was given.
    Front { map: Option<PathBuf> },
    Open { screen: Screen },
    Show { cameras: Vec<u32>, hd: Option<bool> },
    Play { camera: u32, at: i64 },
    Pause,
    Resume,
    Seek { at: i64 },
    Skip { secs: i64 },
    Speed { speed: f64 },
    Rename { camera: u32, name: String },
}

#[derive(Serialize, Deserialize)]
struct Contact {
    port: u16,
    key: String,
    pid: u32,
}

#[derive(Serialize, Deserialize)]
struct Letter {
    key: String,
    order: Order,
}

pub struct Request {
    pub order: Order,
    pub reply: mpsc::Sender<Result<Value, String>>,
}

fn contact_path() -> PathBuf {
    data_dir().join("control.json")
}

fn new_key() -> std::io::Result<String> {
    let mut b = [0u8; 32];
    getrandom::getrandom(&mut b).map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn write_contact(c: &Contact) -> std::io::Result<()> {
    let path = contact_path();
    std::fs::create_dir_all(data_dir())?;
    let tmp = path.with_extension(format!("{}.tmp", c.pid));
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(&tmp)?.write_all(serde_json::to_string(c)?.as_bytes())?;
    std::fs::rename(tmp, path)
}

fn read_contact() -> Option<Contact> {
    serde_json::from_str(&std::fs::read_to_string(contact_path()).ok()?).ok()
}

// ---------------------------------------------------------------- app side

pub struct Server {
    pub rx: mpsc::Receiver<Request>,
}

impl Server {
    pub fn start(ctx: egui::Context) -> std::io::Result<Server> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let key = new_key()?;
        write_contact(&Contact { port: listener.local_addr()?.port(), key: key.clone(), pid: std::process::id() })?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let (tx, key, ctx) = (tx.clone(), key.clone(), ctx.clone());
                std::thread::spawn(move || serve(s, &key, &tx, || ctx.request_repaint()));
            }
        });
        Ok(Server { rx })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // A second window may have taken over; leave its contact alone.
        if read_contact().map_or(false, |c| c.pid == std::process::id()) {
            let _ = std::fs::remove_file(contact_path());
        }
    }
}

fn serve(s: TcpStream, key: &str, tx: &mpsc::Sender<Request>, wake: impl Fn()) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let mut line = String::new();
    if BufReader::new((&s).take(MAX_LINE)).read_line(&mut line).is_err() {
        return;
    }
    let answer = match serde_json::from_str::<Letter>(&line) {
        Ok(l) if l.key == key => {
            let (reply, got) = mpsc::channel();
            if tx.send(Request { order: l.order, reply }).is_err() {
                return;
            }
            wake();
            got.recv_timeout(ANSWER_WAIT).unwrap_or_else(|_| Err("The app is open but did not answer in time.".into()))
        }
        _ => Err("Not allowed.".into()),
    };
    let v = match answer {
        Ok(v) => json!({ "ok": v }),
        Err(e) => json!({ "error": e }),
    };
    let _ = writeln!(&s, "{v}");
}

// ---------------------------------------------------------------- vigil side

#[derive(Debug, PartialEq)]
pub enum SendError {
    NotOpen,
    Failed(String),
}

fn deliver(c: &Contact, order: &Order, wait: Duration) -> Result<Value, SendError> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, c.port));
    let s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|_| SendError::NotOpen)?;
    let lost = |_| SendError::Failed("The app closed the connection without answering.".into());
    let _ = s.set_read_timeout(Some(wait));
    let letter = serde_json::to_string(&Letter { key: c.key.clone(), order: order.clone() }).map_err(|e| SendError::Failed(e.to_string()))?;
    writeln!(&s, "{letter}").map_err(lost)?;
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line).map_err(lost)?;
    let mut v: Value = serde_json::from_str(&line).map_err(|_| SendError::Failed("The app gave an answer that could not be read.".into()))?;
    match v.get("error").and_then(|e| e.as_str()) {
        Some(e) => Err(SendError::Failed(e.to_string())),
        None => Ok(v["ok"].take()),
    }
}

/// Gives the order to the open app.
pub fn send(order: &Order) -> Result<Value, SendError> {
    deliver(&read_contact().ok_or(SendError::NotOpen)?, order, ANSWER_WAIT + Duration::from_secs(2))
}

/// Two open windows would write over each other's settings, so a second start only brings the
/// first window to the front. False = no window answered; go on and open one.
pub fn hand_over(map: Option<PathBuf>) -> bool {
    let map = map.map(|m| std::path::absolute(&m).unwrap_or(m));
    read_contact().is_some_and(|c| deliver(&c, &Order::Front { map }, HAND_OVER_WAIT).is_ok())
}

/// Gives the order to the app, opening the app first when it is closed.
pub fn send_or_launch(order: &Order) -> Result<Value, String> {
    match send(order) {
        Err(SendError::NotOpen) => launch()?,
        Err(SendError::Failed(e)) => return Err(e),
        Ok(v) => return Ok(v),
    }
    let until = Instant::now() + LAUNCH_WAIT;
    loop {
        std::thread::sleep(Duration::from_millis(250));
        match send(order) {
            Ok(v) => return Ok(v),
            Err(SendError::Failed(e)) => return Err(e),
            Err(SendError::NotOpen) if Instant::now() > until => {
                return Err("The app was started but is not taking orders. Make sure safeview and vigil come from the same download.".into())
            }
            Err(SendError::NotOpen) => {}
        }
    }
}

fn launch() -> Result<(), String> {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let app = exe.with_file_name(if cfg!(windows) { "safeview.exe" } else { "safeview" });
    if !app.exists() {
        return Err(format!("The app is not open, and {} was not found to open it.", app.display()));
    }
    // Its own streams: the MCP client is reading ours.
    let mut c = Command::new(&app);
    #[cfg(unix)]
    {
        // Ctrl-C in the terminal, or Claude closing, must not close the app too.
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not open the app: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Contact, mpsc::Receiver<Request>) {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                serve(s, "secret", &tx, || {});
            }
        });
        (Contact { port, key: "secret".into(), pid: 0 }, rx)
    }

    #[test]
    fn order_reaches_the_app_and_the_answer_comes_back() {
        let (c, rx) = pair();
        std::thread::spawn(move || {
            let r = rx.recv().unwrap();
            assert_eq!(r.order, Order::Play { camera: 7, at: 1000 });
            r.reply.send(Ok(json!({ "playing": true }))).unwrap();
            rx.recv().unwrap().reply.send(Err("No such camera.".into())).unwrap();
        });
        assert_eq!(deliver(&c, &Order::Play { camera: 7, at: 1000 }, ANSWER_WAIT).unwrap(), json!({ "playing": true }));
        assert_eq!(deliver(&c, &Order::Pause, ANSWER_WAIT), Err(SendError::Failed("No such camera.".into())));
    }

    #[test]
    fn wrong_key_and_web_requests_are_refused() {
        let (mut c, rx) = pair();
        c.key = "guess".into();
        assert_eq!(deliver(&c, &Order::State, ANSWER_WAIT), Err(SendError::Failed("Not allowed.".into())));
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, c.port)).unwrap();
        s.write_all(b"POST / HTTP/1.1\r\n\r\n").unwrap();
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line).unwrap();
        assert!(line.contains("Not allowed"));
        assert!(rx.try_recv().is_err());
    }
}
