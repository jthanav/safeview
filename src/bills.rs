//! Bills, bills to check and load bills from CC.OS (GET /api/safeview/…), to open the right camera at the right time.
use crate::model::CcosSettings;
use serde::{de::DeserializeOwned, Deserialize};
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

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CheckKind {
    Cancelled,
    Returned,
    Discount,
}

/// Something on a bill that is worth a look at the cashier camera.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Check {
    pub kind: CheckKind,
    /// The document of this event: the return itself for a return, else the bill.
    pub no: Option<String>,
    pub bill_no: Option<String>,
    pub at: String,
    /// When the bill was closed; not known for bills brought over from the old system.
    pub bill_at: Option<String>,
    pub customer: String,
    /// What was cancelled, given back or taken off.
    pub amount: f64,
    pub bill_total: f64,
    pub by: String,
    pub reason: String,
    pub refund: String,
    /// A return that nobody has approved yet.
    pub waiting: bool,
}

impl Check {
    pub fn at_lsec(&self) -> Option<i64> {
        to_lsec(&self.at)
    }

    pub fn bill_lsec(&self) -> Option<i64> {
        to_lsec(self.bill_at.as_deref()?)
    }

    pub fn percent(&self) -> f64 {
        if self.bill_total > 0.0 { self.amount / self.bill_total * 100.0 } else { 0.0 }
    }

    pub fn what(&self) -> &'static str {
        match (self.kind, self.refund.as_str()) {
            (CheckKind::Cancelled, _) => "Cancelled",
            (CheckKind::Returned, "payment") => "Returned, money back",
            (CheckKind::Returned, "reduce_debt") => "Returned, off the debt",
            (CheckKind::Returned, "credit") => "Returned, store credit",
            (CheckKind::Returned, _) => "Returned",
            (CheckKind::Discount, _) => "Discount",
        }
    }
}

/// Every cancelled bill and return; discounts only from the given size.
pub fn worth_checking(list: Vec<Check>, pct: f64, baht: f64) -> Vec<Check> {
    list.into_iter().filter(|c| c.kind != CheckKind::Discount || c.percent() >= pct || c.amount >= baht).collect()
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct LoadItem {
    pub name: String,
    pub unit: String,
    pub qty: f64,
    /// Cancelled or given back; CC.OS counts it as loaded.
    pub cut: f64,
    pub loaded: f64,
}

/// A load bill (LD): goods to hand over at one warehouse.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Load {
    pub no: Option<String>,
    /// The sales bill, or the stock transfer, it belongs to.
    pub bill_no: String,
    pub customer: String,
    pub warehouse: Option<i64>,
    pub warehouse_name: String,
    pub opened_at: Option<String>,
    /// When everything was marked as loaded.
    pub loaded_at: Option<String>,
    pub loader: String,
    pub items: Vec<LoadItem>,
}

impl Load {
    pub fn loaded_lsec(&self) -> Option<i64> {
        to_lsec(self.loaded_at.as_deref()?)
    }

    pub fn opened_lsec(&self) -> Option<i64> {
        to_lsec(self.opened_at.as_deref()?)
    }
}

/// Load bill numbers start with the warehouse digit and LD, such as 1LD26120010.
pub fn is_load_no(no: &str) -> bool {
    let no = no.trim().trim_start_matches(|c: char| c.is_ascii_digit());
    no.get(..2).map_or(false, |p| p.eq_ignore_ascii_case("LD"))
}

/// A whole document number of today's form, such as 1CS26120001.
pub fn is_doc_no(no: &str) -> bool {
    let b = no.trim().as_bytes();
    b.len() == 11 && b[0].is_ascii_digit() && b[1..3].iter().all(u8::is_ascii_alphabetic) && b[3..].iter().all(u8::is_ascii_digit)
}

#[derive(Deserialize)]
struct Answer<T> {
    ok: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default = "Vec::new", alias = "bills", alias = "checks", alias = "loads")]
    rows: Vec<T>,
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

/// Address of one of the CC.OS lists; empty values are left out.
fn list_url(base: &str, what: &str, params: &[(&str, &str)]) -> String {
    let base = base.trim().trim_end_matches('/');
    let base = if base.starts_with("http://") || base.starts_with("https://") { base.to_string() } else { format!("https://{base}") };
    let query: Vec<String> = params.iter().filter(|(_, v)| !v.trim().is_empty()).map(|(k, v)| format!("{k}={}", enc(v.trim()))).collect();
    format!("{base}/api/safeview/{what}?{}", query.join("&"))
}

/// Blocking; call off the UI thread.
pub fn fetch(c: &CcosSettings, date: &str, q: &str) -> Result<Vec<Bill>, String> {
    get(c, "bills", &[("date", date), ("branch", &c.branch), ("q", q)])
}

/// Cancelled bills, returns and large discounts of one day.
pub fn fetch_checks(c: &CcosSettings, date: &str) -> Result<Vec<Check>, String> {
    Ok(worth_checking(get(c, "checks", &[("date", date), ("branch", &c.branch)])?, c.discount_pct, c.discount_baht))
}

/// Load bills loaded or opened on one day.
pub fn fetch_loads(c: &CcosSettings, date: &str, q: &str) -> Result<Vec<Load>, String> {
    get(c, "loads", &[("date", date), ("branch", &c.branch), ("q", q)])
}

/// The load bill with this number, or all load bills of this sales bill, from any day and branch:
/// goods sold here can be loaded at the other branch.
pub fn find_loads(c: &CcosSettings, no: &str) -> Result<Vec<Load>, String> {
    get(c, "loads", &[("no", no)])
}

fn get<T: DeserializeOwned>(c: &CcosSettings, what: &str, params: &[(&str, &str)]) -> Result<Vec<T>, String> {
    if c.token.trim().is_empty() {
        return Err("Please enter the CC.OS key in Settings › CC.OS.".into());
    }
    if crate::vault::is_sealed(&c.token) {
        return Err("The saved CC.OS key could not be read. Type it in again in Settings › CC.OS.".into());
    }
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(6)).timeout(Duration::from_secs(20)).build();
    let r = agent.get(&list_url(&c.url, what, params)).set("Authorization", &format!("Bearer {}", c.token.trim())).call();
    let text = match r {
        Ok(r) => r.into_string().map_err(|e| e.to_string())?,
        Err(ureq::Error::Status(401, _)) => return Err("CC.OS did not accept the key.".into()),
        Err(ureq::Error::Status(404, _)) => return Err("This CC.OS does not send that list yet; it needs an update.".into()),
        Err(ureq::Error::Status(503, _)) => return Err("Bills for SafeView are not switched on in CC.OS yet.".into()),
        Err(ureq::Error::Status(c, r)) => return Err(format!("CC.OS answered with error {c}: {}", r.into_string().unwrap_or_default())),
        Err(e) => return Err(format!("Could not reach CC.OS: {e}")),
    };
    parse(&text)
}

fn parse<T: DeserializeOwned>(text: &str) -> Result<Vec<T>, String> {
    let a: Answer<T> = serde_json::from_str(text).map_err(|e| format!("Unexpected answer from CC.OS: {e}"))?;
    if !a.ok {
        return Err(a.error.unwrap_or_else(|| "CC.OS error".into()));
    }
    Ok(a.rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_url() {
        assert_eq!(
            list_url("cherdchai-os.vercel.app/", "bills", &[("date", "2026-12-08"), ("branch", " "), ("q", "1CS 26")]),
            "https://cherdchai-os.vercel.app/api/safeview/bills?date=2026-12-08&q=1CS%2026"
        );
    }

    #[test]
    fn parses_answer() {
        let t = r#"{"ok":true,"date":"2026-12-08","bills":[{"id":"a","branch":1,"no":"1CS-2612-00012","type":"cash","cancelled":false,"customer":"ร้าน ก","total":1250.5,"at":"2026-12-08T03:10:05.123+00:00","cashier":"Nok"}]}"#;
        let b: Vec<Bill> = parse(t).unwrap();
        assert_eq!(b[0].no.as_deref(), Some("1CS-2612-00012"));
        assert_eq!(b[0].customer, "ร้าน ก");
        assert!(b[0].at_lsec().is_some());
        assert_eq!(parse::<Bill>(r#"{"ok":false,"error":"token"}"#).unwrap_err(), "token");
    }

    #[test]
    fn keeps_what_is_worth_checking() {
        let row = |kind: &str, amount: f64, total: f64| {
            format!(r#"{{"kind":"{kind}","id":"x","branch":1,"no":"1SR26120001","bill_no":"1CS26120001","at":"2026-12-24T03:00:00Z","bill_at":null,"customer":"","amount":{amount},"bill_total":{total},"by":"","reason":"","refund":"payment","waiting":true}}"#)
        };
        let text = format!(r#"{{"ok":true,"checks":[{},{},{},{},{}]}}"#, row("cancelled", 1.0, 1.0), row("returned", 1.0, 0.0), row("discount", 49.0, 1000.0), row("discount", 50.0, 1000.0), row("discount", 1000.0, 90000.0));
        let list: Vec<Check> = parse(&text).unwrap();
        assert_eq!(list[1].what(), "Returned, money back");
        assert_eq!(list[1].bill_lsec(), None);
        let kept: Vec<f64> = worth_checking(list.clone(), 5.0, 1000.0).iter().map(|c| c.amount).collect();
        assert_eq!(kept, [1.0, 1.0, 50.0, 1000.0]);
        assert_eq!(worth_checking(list, 0.0, 0.0).len(), 5);
    }

    #[test]
    fn reads_loads() {
        let t = r#"{"ok":true,"loads":[{"id":"a","branch":1,"no":"2LD26120332","bill_no":"1CS26120001","customer":"","warehouse":2,"warehouse_name":"โกดัง","opened_at":"2026-12-24T03:00:00Z","loaded_at":null,"loader":"","items":[{"name":"ปูน","unit":"ถุง","qty":10,"cut":0,"loaded":4}]}]}"#;
        let l: Vec<Load> = parse(t).unwrap();
        assert_eq!((l[0].warehouse, l[0].loaded_lsec(), l[0].items[0].loaded), (Some(2), None, 4.0));
        assert!(is_load_no("2LD26120332") && is_load_no(" 1ld2") && !is_load_no("1CS26120001") && !is_load_no("ปูน"));
        assert!(is_doc_no("1cs26120001 ") && !is_doc_no("1CS2612") && !is_doc_no("ปูนซีเมน"));
    }
}
