//! Bills from CC.OS (GET /api/safeview/bills), to open the cashier camera at the time of each bill.
use serde::Deserialize;
use std::time::Duration;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Bill {
    pub id: String,
    pub branch: i64,
    pub no: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub cancelled: bool,
    pub customer: String,
    pub total: f64,
    /// ISO time the bill was closed.
    pub at: String,
    pub cashier: String,
}

#[derive(Deserialize)]
struct Answer {
    ok: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    bills: Vec<Bill>,
}

impl Bill {
    /// Bill time as "local seconds" (the app's clock: local wall time counted like UTC).
    pub fn at_lsec(&self) -> Option<i64> {
        to_lsec(&self.at)
    }
}

pub fn to_lsec(iso: &str) -> Option<i64> {
    let t = chrono::DateTime::parse_from_rfc3339(iso).ok()?;
    Some(t.with_timezone(&chrono::Local).naive_local().and_utc().timestamp())
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn list_url(base: &str, branch: &str, date: &str, q: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    let base = if base.starts_with("http://") || base.starts_with("https://") { base.to_string() } else { format!("https://{base}") };
    let mut u = format!("{base}/api/safeview/bills?date={}", enc(date));
    if !branch.trim().is_empty() {
        u.push_str(&format!("&branch={}", enc(branch.trim())));
    }
    if !q.trim().is_empty() {
        u.push_str(&format!("&q={}", enc(q.trim())));
    }
    u
}

/// Blocking; call off the UI thread.
pub fn fetch(base: &str, token: &str, branch: &str, date: &str, q: &str) -> Result<Vec<Bill>, String> {
    if token.trim().is_empty() {
        return Err("Please enter the CC.OS key in Settings › CC.OS.".into());
    }
    if crate::vault::is_sealed(token) {
        return Err("The saved CC.OS key could not be read. Type it in again in Me › CC.OS.".into());
    }
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(6)).timeout(Duration::from_secs(20)).build();
    let r = agent.get(&list_url(base, branch, date, q)).set("Authorization", &format!("Bearer {}", token.trim())).call();
    let text = match r {
        Ok(r) => r.into_string().map_err(|e| e.to_string())?,
        Err(ureq::Error::Status(401, _)) => return Err("CC.OS did not accept the key.".into()),
        Err(ureq::Error::Status(503, _)) => return Err("Bills for SafeView are not switched on in CC.OS yet.".into()),
        Err(ureq::Error::Status(c, r)) => return Err(format!("CC.OS answered with error {c}: {}", r.into_string().unwrap_or_default())),
        Err(e) => return Err(format!("Could not reach CC.OS: {e}")),
    };
    parse(&text)
}

pub fn parse(text: &str) -> Result<Vec<Bill>, String> {
    let a: Answer = serde_json::from_str(text).map_err(|e| format!("Unexpected answer from CC.OS: {e}"))?;
    if !a.ok {
        return Err(a.error.unwrap_or_else(|| "CC.OS error".into()));
    }
    Ok(a.bills)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_url() {
        assert_eq!(
            list_url("cherdchai-os.vercel.app/", "1", "2026-12-08", "1CS 26"),
            "https://cherdchai-os.vercel.app/api/safeview/bills?date=2026-12-08&branch=1&q=1CS%2026"
        );
    }

    #[test]
    fn parses_answer() {
        let t = r#"{"ok":true,"date":"2026-12-08","bills":[{"id":"a","branch":1,"no":"1CS-2612-00012","type":"cash","cancelled":false,"customer":"ร้าน ก","total":1250.5,"at":"2026-12-08T03:10:05.123+00:00","cashier":"Nok"}]}"#;
        let b = parse(t).unwrap();
        assert_eq!(b[0].no.as_deref(), Some("1CS-2612-00012"));
        assert_eq!(b[0].customer, "ร้าน ก");
        assert!(b[0].at_lsec().is_some());
        assert_eq!(parse(r#"{"ok":false,"error":"token"}"#).unwrap_err(), "token");
    }
}
