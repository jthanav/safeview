//! `vigil`: the command line.
use crate::commands::{self as c, Answer, Fail};
use crate::mcp;
use serde_json::{json, Map, Value};

struct Cmd {
    name: &'static str,
    /// Words after the command, in order; the last one takes the rest when it ends with "…".
    words: &'static [&'static str],
    flags: &'static [&'static str],
    usage: &'static str,
    about: &'static str,
}

const CMDS: [Cmd; 14] = [
    Cmd { name: "status", words: &[], flags: &[], usage: "status", about: "Is the app open, does the recorder answer, which cameras are offline" },
    Cmd { name: "cameras", words: &[], flags: &[], usage: "cameras", about: "List the cameras" },
    Cmd { name: "snapshot", words: &["camera…"], flags: &["at", "out"], usage: "snapshot <camera> [--at TIME] [--out FILE]", about: "Save a picture from now, or from the recording at TIME" },
    Cmd { name: "clip", words: &["camera…"], flags: &["from", "secs", "bill", "date", "out"], usage: "clip <camera> --from TIME [--secs 60] [--out FILE]\n  vigil clip --bill NO [--date DAY] [--secs N] [--out FILE]", about: "Save a recording as MP4, by time or by CC.OS bill" },
    Cmd { name: "bills", words: &["search…"], flags: &["date"], usage: "bills [SEARCH] [--date DAY]", about: "List bills from CC.OS" },
    Cmd { name: "checks", words: &[], flags: &["date"], usage: "checks [--date DAY]", about: "List cancelled bills, returns and large discounts" },
    Cmd { name: "loads", words: &["search…"], flags: &["date"], usage: "loads [SEARCH] [--date DAY]\n  vigil loads <bill or load bill number>    (any day)", about: "List load bills and what was loaded" },
    Cmd { name: "show", words: &["cameras…"], flags: &["quality"], usage: "show <camera>, <camera> … | all [--quality hd|basic]", about: "Show cameras in the app's Live View" },
    Cmd { name: "play", words: &["camera…"], flags: &["at", "bill", "date"], usage: "play <camera> --at TIME\n  vigil play --bill NO [--date DAY]", about: "Play a recording in the app" },
    Cmd { name: "player", words: &["action", "to…"], flags: &[], usage: "player pause | resume | seek TIME | forward 30s | back 5m | speed 2", about: "Control what is playing in the app" },
    Cmd { name: "open", words: &["screen"], flags: &[], usage: "open [map|live|playback|bills|messages|cameras|settings]", about: "Open the app on a screen" },
    Cmd { name: "rename", words: &["camera", "name…"], flags: &[], usage: "rename <camera> <new name>", about: "Rename a camera" },
    Cmd { name: "mcp", words: &[], flags: &[], usage: "mcp", about: "Run the MCP server (started by Claude, not by hand)" },
    Cmd { name: "mcp-setup", words: &[], flags: &[], usage: "mcp-setup", about: "Add Vigil to Claude Desktop on this computer" },
];

fn help() -> String {
    let mut t = String::from("vigil: control the Vigil (SafeView) camera app\n\nUsage: vigil <command> [--json]\n\n");
    for c in &CMDS {
        t += &format!("  {:<10} {}\n", c.name, c.about);
    }
    t + "\nTIME is 08:00, \"yesterday 08:00\", \"2026-12-24 08:00\" or -10m. DAY is today, yesterday or 2026-12-24.\nA camera is its name, part of its name, its id, or ch1.\nvigil <command> --help shows how to use one command."
}

fn wrong(text: String) -> Fail {
    Fail { code: c::CODE_USAGE, text }
}

/// Command words and flags → the same JSON arguments the MCP tools take.
fn read_args(cmd: &Cmd, rest: &[String]) -> Result<Map<String, Value>, Fail> {
    let mut m = Map::new();
    let mut words: Vec<&str> = Vec::new();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        let flag = if a == "-o" { Some("out") } else { a.strip_prefix("--") };
        let Some(flag) = flag else {
            words.push(a);
            continue;
        };
        let (flag, inline) = flag.split_once('=').map_or((flag, None), |(f, v)| (f, Some(v.to_string())));
        if !cmd.flags.contains(&flag) {
            return Err(wrong(format!("{} has no --{flag}.\nUsage: vigil {}", cmd.name, cmd.usage)));
        }
        let v = inline.or_else(|| it.next().cloned()).ok_or_else(|| wrong(format!("Please give a value after --{flag}.")))?;
        m.insert(flag.into(), json!(v));
    }
    for (i, w) in cmd.words.iter().enumerate() {
        if i >= words.len() {
            break;
        }
        match w.strip_suffix('…') {
            Some(w) => {
                let joined = words[i..].join(" ");
                let v = if w == "cameras" { json!(joined.split(',').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>()) } else { json!(joined) };
                m.insert(w.into(), v);
                return Ok(m);
            }
            None => {
                m.insert((*w).into(), json!(words[i]));
            }
        }
    }
    if words.len() > cmd.words.len() {
        return Err(wrong(format!("Too many words.\nUsage: vigil {}", cmd.usage)));
    }
    Ok(m)
}

fn run(cmd: &Cmd, args: Value, quiet: bool) -> Answer {
    let out = args["out"].as_str();
    match cmd.name {
        "status" => c::status(),
        "cameras" => c::cameras(),
        "snapshot" => c::snapshot(&args)?.save(out),
        "clip" => {
            let clip = c::clip(&args, out, c::MAX_CLIP_SECS)?;
            if !quiet {
                eprintln!("Saving {} s of video; this takes about as long as the clip…", clip.secs);
            }
            clip.save()?;
            Ok(clip.about)
        }
        "bills" => c::bill_list(&args),
        "checks" => c::check_list(&args),
        "loads" => c::load_list(&args),
        "show" => c::show(&args),
        "play" => c::play(&args),
        "player" => c::player(&args),
        "open" => c::open(&args),
        "rename" => c::rename(&args),
        "mcp-setup" => mcp::setup(),
        _ => Err(wrong(help())),
    }
}

fn s<'a>(v: &'a Value) -> &'a str {
    v.as_str().unwrap_or("-")
}

fn app_line(v: &Value) -> String {
    let names = |a: &Value| a.as_array().map(|a| a.iter().map(|c| s(&c["name"])).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let mut t = format!("App: on the {} screen", s(&v["screen"]));
    if v["live"].is_object() {
        t += &format!(", showing {} ({})", names(&v["live"]["cameras"]), s(&v["live"]["quality"]));
    }
    let p = &v["playback"];
    if p.is_object() {
        t += &format!(", {} at {} ({})", s(&p["camera"]["name"]), s(&p["time"]), if p["playing"] == true { "playing" } else { "paused" });
    }
    if let Some(n) = v["note"].as_str() {
        t += &format!("\n{n}");
    }
    t
}

fn plain(cmd: &str, v: &Value) -> String {
    let rows = |k: &str| v[k].as_array().cloned().unwrap_or_default();
    match cmd {
        "status" => {
            let app = &v["app"];
            let mut t = match (&app["state"], app["error"].as_str()) {
                (_, Some(e)) => format!("App: {e}"),
                (st, _) if st.is_object() => app_line(st),
                _ => "App: closed".into(),
            };
            for r in rows("recorders") {
                if r["ok"] == true {
                    t += &format!("\nRecorder {} ({}): {} of {} cameras online", s(&r["address"]), s(&r["model"]), r["online"], r["cameras"]);
                    for o in r["offline"].as_array().into_iter().flatten() {
                        t += &format!("\n  offline: ch{} {}", o["channel"], s(&o["name"]));
                    }
                } else {
                    t += &format!("\nRecorder {}: {}", s(&r["address"]), s(&r["error"]));
                }
            }
            if rows("recorders").is_empty() {
                t += "\nRecorder: none added in the app yet";
            }
            let yes = |b: &Value, y: &str, n: &str| if b == true { y.to_string() } else { n.to_string() };
            t += &format!("\nffmpeg: {}", yes(&v["ffmpeg"], "found", "not found (needed for clips and recordings)"));
            t += &format!("\nCC.OS bills: {}", yes(&v["bills"], "key is set", "no key yet (Settings › CC.OS)"));
            t + &format!("\nSaved files: {}", s(&v["saved_files"]))
        }
        "cameras" => {
            let mut t = format!("{:>4}  {:<8} {}", "ID", "CHANNEL", "NAME");
            for r in rows("cameras") {
                let ch = r["channel"].as_u64().map_or("demo".into(), |c| format!("ch{c}"));
                t += &format!("\n{:>4}  {:<8} {}", r["id"].to_string(), ch, s(&r["name"]));
            }
            t
        }
        "bills" => {
            let mut t = String::new();
            for b in rows("bills") {
                let time = s(&b["time"]).split(' ').last().unwrap_or("-").to_string();
                let gone = if b["cancelled"] == true { "  (cancelled)" } else { "" };
                t += &format!("{time}  {:<18} {:>12.2}  {}{gone}\n", s(&b["no"]), b["total"].as_f64().unwrap_or(0.0), s(&b["customer"]));
            }
            t + &format!("{} bills on {}, {:.2} baht", v["count"], s(&v["date"]), v["total"].as_f64().unwrap_or(0.0))
        }
        "checks" => {
            let mut t = String::new();
            for b in rows("checks") {
                let time = s(&b["time"]).split(' ').last().unwrap_or("-").to_string();
                let percent = b["percent"].as_f64().map(|p| format!(" ({p}%)")).unwrap_or_default();
                let waiting = if b["waiting_for_approval"] == true { ", not approved yet" } else { "" };
                t += &format!("{time}  {:<13} {:>12.2}  {}{percent}{waiting}  by {}\n", s(&b["no"]), b["amount"].as_f64().unwrap_or(0.0), s(&b["what"]), s(&b["by"]));
                if let Some(sale) = b["sale_no"].as_str().filter(|n| Some(*n) != b["no"].as_str()) {
                    t += &format!("          of {sale}, sold {}\n", s(&b["sale_time"]));
                }
            }
            t + &format!("{} to check on {}", v["count"], s(&v["date"]))
        }
        "loads" => {
            let mut t = String::new();
            for l in rows("loads") {
                let state = l["loaded"].as_str().map_or("not fully loaded".to_string(), |d| format!("loaded {d} by {}", s(&l["loaded_by"])));
                t += &format!("{:<13} for {:<13} {}, {state}  {}\n", s(&l["no"]), s(&l["bill_no"]), s(&l["warehouse"]), s(&l["customer"]));
                for i in l["items"].as_array().into_iter().flatten() {
                    t += &format!("    {} of {} {}  {}\n", i["loaded"].as_f64().unwrap_or(0.0), i["qty"].as_f64().unwrap_or(0.0), s(&i["unit"]), s(&i["name"]));
                }
            }
            t + &format!("{} load bills", v["count"])
        }
        "snapshot" => format!("Saved {}", s(&v["saved"])),
        "clip" => format!("Saved {}", s(&v["file"])),
        "rename" => format!("Renamed \"{}\" to \"{}\"", s(&v["was"]), s(&v["name"])),
        "mcp-setup" => s(&v["message"]).to_string(),
        _ => app_line(v),
    }
}

/// Returns the exit code.
pub fn main(mut args: Vec<String>) -> i32 {
    let mut take = |f: &str| {
        let n = args.len();
        args.retain(|a| a != f);
        args.len() != n
    };
    let as_json = take("--json");
    let want_help = take("--help") | take("-h");
    let name = args.first().cloned().unwrap_or_else(|| "help".into());
    if name == "help" || name == "--version" {
        println!("{}", if name == "help" { help() } else { format!("vigil {}", env!("CARGO_PKG_VERSION")) });
        return 0;
    }
    let Some(cmd) = CMDS.iter().find(|c| c.name == name) else {
        eprintln!("There is no command \"{name}\".\n\n{}", help());
        return c::CODE_USAGE;
    };
    if want_help {
        println!("{}\n\nUsage:\n  vigil {}", cmd.about, cmd.usage);
        return 0;
    }
    if name == "mcp" {
        mcp::serve();
        return 0;
    }
    match read_args(cmd, &args[1..]).and_then(|m| run(cmd, Value::Object(m), as_json)) {
        Ok(v) if as_json => println!("{v}"),
        Ok(v) => println!("{}", plain(cmd.name, &v)),
        Err(e) => {
            if as_json {
                println!("{}", json!({ "error": e.text, "code": e.code }));
            } else {
                eprintln!("{}", e.text);
            }
            return e.code;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &[&str]) -> Result<Value, Fail> {
        let cmd = CMDS.iter().find(|c| c.name == line[0]).unwrap();
        read_args(cmd, &line[1..].iter().map(|s| s.to_string()).collect::<Vec<_>>()).map(Value::Object)
    }

    #[test]
    fn reads_the_command_line() {
        assert_eq!(read(&["clip", "Front", "yard", "--from", "-10m", "--secs=30", "-o", "a.mp4"]).unwrap(), json!({ "camera": "Front yard", "from": "-10m", "secs": "30", "out": "a.mp4" }));
        assert_eq!(read(&["show", "Front", "yard,", "ch1"]).unwrap(), json!({ "cameras": ["Front yard", "ch1"] }));
        assert_eq!(read(&["rename", "ch1", "Cashier", "2"]).unwrap(), json!({ "camera": "ch1", "name": "Cashier 2" }));
        assert_eq!(read(&["player", "seek", "yesterday", "08:00"]).unwrap(), json!({ "action": "seek", "to": "yesterday 08:00" }));
        assert!(read(&["clip", "x", "--pass", "y"]).unwrap_err().text.contains("--pass"));
        assert_eq!(read(&["clip", "x", "--from"]).unwrap_err().code, 2);
        assert_eq!(read(&["status", "x"]).unwrap_err().code, 2);
    }
}
