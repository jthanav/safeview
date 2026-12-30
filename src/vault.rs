//! Keeps camera passwords, the CC.OS key and the app lock code out of plain files.
//!
//! One entry in the system's credential store (Windows Credential Manager, macOS Keychain) holds a
//! random key and the hash of the lock code. Passwords stay in state.json, encrypted with that key.
//! One entry, because macOS asks the user for each entry again after every update of the app.
//! The lock code sits next to the key so that editing state.json cannot switch the lock off, and
//! deleting the entry also makes the passwords unreadable.
use crate::model::{DeviceKind, Saved};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use chacha20poly1305::aead::{rand_core::RngCore, Aead, AeadCore, KeyInit, OsRng};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

const SEALED: &str = "vigil-sealed:1:";
const NONCE_LEN: usize = 24;
const CODE_ROUNDS: u32 = 600_000;
pub const MIN_CODE_LEN: usize = 4;

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
struct Entry {
    key: String,
    #[serde(default)]
    lock: Option<LockHash>,
    /// Wrong codes since the last right one. Kept here so that opening the app again is no fresh start.
    #[serde(default)]
    tries: Tries,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Debug)]
pub struct Tries {
    pub wrong: u32,
    /// The app's clock ("local seconds").
    pub wait_until: i64,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
struct LockHash {
    salt: String,
    hash: String,
    rounds: u32,
}

/// What the credential store answered, asked once per run: a refused Keychain question must not
/// come back at every save.
static CACHE: Mutex<Option<Result<Option<Entry>, String>>> = Mutex::new(None);

// ------------------------------------------------------------ credential store

#[cfg(any(windows, target_os = "macos"))]
mod store {
    fn entry() -> Result<keyring::Entry, String> {
        let service = if cfg!(test) { "Vigil test" } else { "Vigil" };
        keyring::Entry::new(service, "vault").map_err(|e| e.to_string())
    }
    pub fn read() -> Result<Option<Vec<u8>>, String> {
        match entry()?.get_secret() {
            Ok(b) => Ok(Some(b)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    pub fn write(b: &[u8]) -> Result<(), String> {
        entry()?.set_secret(b).map_err(|e| e.to_string())
    }
    #[cfg(test)]
    pub fn delete() {
        let _ = entry().map(|e| e.delete_credential());
    }
}

/// Linux is only used for development: the entry is a file that only this user can read.
#[cfg(not(any(windows, target_os = "macos")))]
mod store {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    fn path() -> std::path::PathBuf {
        if cfg!(test) {
            std::env::temp_dir().join(format!("vigil-test-vault-{}.json", std::process::id()))
        } else {
            crate::model::data_dir().join("vault.json")
        }
    }
    pub fn read() -> Result<Option<Vec<u8>>, String> {
        match std::fs::read(path()) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    pub fn write(b: &[u8]) -> Result<(), String> {
        let p = path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(p).map_err(|e| e.to_string())?;
        f.write_all(b).map_err(|e| e.to_string())
    }
    #[cfg(test)]
    pub fn delete() {
        let _ = std::fs::remove_file(path());
    }
}

fn read_store() -> Result<Option<Entry>, String> {
    match store::read()? {
        None => Ok(None),
        Some(b) => serde_json::from_slice(&b).map(Some).map_err(|_| "The saved entry is damaged.".into()),
    }
}

fn entry() -> Result<Option<Entry>, String> {
    CACHE.lock().unwrap().get_or_insert_with(read_store).clone()
}

/// Writes the entry and reads it back, so a store that silently drops it is noticed.
fn write_entry(e: &Entry) -> Result<(), String> {
    store::write(&serde_json::to_vec(e).map_err(|e| e.to_string())?)?;
    if read_store()?.as_ref() != Some(e) {
        return Err("The entry was not kept.".into());
    }
    *CACHE.lock().unwrap() = Some(Ok(Some(e.clone())));
    Ok(())
}

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    OsRng.fill_bytes(&mut b);
    b
}

fn fresh_entry() -> Entry {
    Entry { key: B64.encode(random::<32>()), lock: None, tries: Tries::default() }
}

fn entry_or_new() -> Result<Entry, String> {
    if let Some(e) = entry()? {
        return Ok(e);
    }
    let e = fresh_entry();
    write_entry(&e)?;
    Ok(e)
}

/// Look again next time: a program that runs for days (`vigil mcp`) must notice a new lock code.
/// A refusal is remembered, so macOS does not ask again at every command.
pub fn look_again() {
    let mut c = CACHE.lock().unwrap();
    if matches!(*c, Some(Ok(_))) {
        *c = None;
    }
}

/// Why passwords cannot be protected right now, if so.
pub fn problem() -> Option<String> {
    entry().err()
}

// ------------------------------------------------------------ passwords

pub fn is_sealed(s: &str) -> bool {
    s.starts_with(SEALED)
}

fn cipher(e: &Entry) -> Result<XChaCha20Poly1305, String> {
    let key = B64.decode(&e.key).map_err(|e| e.to_string())?;
    XChaCha20Poly1305::new_from_slice(&key).map_err(|e| e.to_string())
}

fn seal(e: &Entry, text: &str) -> Result<String, String> {
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let mut out = nonce.to_vec();
    out.extend(cipher(e)?.encrypt(&nonce, text.as_bytes()).map_err(|e| e.to_string())?);
    Ok(format!("{SEALED}{}", B64.encode(out)))
}

fn unseal(e: &Entry, sealed: &str) -> Option<String> {
    let b = B64.decode(sealed.strip_prefix(SEALED)?).ok()?;
    if b.len() < NONCE_LEN {
        return None;
    }
    let (nonce, body) = b.split_at(NONCE_LEN);
    String::from_utf8(cipher(e).ok()?.decrypt(XNonce::from_slice(nonce), body).ok()?).ok()
}

fn secrets(s: &mut Saved) -> Vec<&mut String> {
    let mut v: Vec<&mut String> = s
        .devices
        .iter_mut()
        .filter_map(|d| match &mut d.kind {
            DeviceKind::NetCamera { password, .. } => Some(password),
            _ => None,
        })
        .collect();
    v.push(&mut s.ccos.token);
    v
}

/// After reading state.json. What cannot be opened stays sealed, so the next save keeps it.
pub fn open_secrets(s: &mut Saved) {
    let mut sealed: Vec<&mut String> = secrets(s).into_iter().filter(|p| is_sealed(p)).collect();
    if sealed.is_empty() {
        return;
    }
    if let Ok(Some(e)) = entry() {
        for p in sealed.iter_mut() {
            if let Some(t) = unseal(&e, p) {
                **p = t;
            }
        }
    }
}

/// The copy to write to state.json. When the credential store refuses, passwords are written as
/// they are rather than lost; `problem()` then tells the user.
pub fn sealed_copy(s: &Saved) -> Saved {
    let mut c = s.clone();
    let mut plain: Vec<&mut String> = secrets(&mut c).into_iter().filter(|p| !p.is_empty() && !is_sealed(p)).collect();
    if plain.is_empty() {
        return c;
    }
    match entry_or_new() {
        Ok(e) => {
            for p in plain.iter_mut() {
                if let Ok(t) = seal(&e, p) {
                    **p = t;
                }
            }
        }
        Err(why) => *CACHE.lock().unwrap() = Some(Err(why)),
    }
    c
}

// ------------------------------------------------------------ app lock

fn hash_code(code: &str, salt: &[u8], rounds: u32) -> String {
    B64.encode(pbkdf2::pbkdf2_hmac_array::<sha2::Sha256, 32>(code.as_bytes(), salt, rounds))
}

pub fn has_lock() -> bool {
    matches!(entry(), Ok(Some(Entry { lock: Some(_), .. })))
}

/// Slow on purpose (a fraction of a second).
pub fn check_code(code: &str) -> bool {
    let Ok(Some(Entry { lock: Some(l), .. })) = entry() else { return false };
    B64.decode(&l.salt).map_or(false, |salt| hash_code(code, &salt, l.rounds) == l.hash)
}

pub fn tries() -> Tries {
    entry().ok().flatten().map(|e| e.tries).unwrap_or_default()
}

pub fn set_tries(t: Tries) -> Result<(), String> {
    match entry()? {
        Some(e) if e.tries != t => write_entry(&Entry { tries: t, ..e }),
        _ => Ok(()),
    }
}

/// Sets, changes or (None) removes the lock code.
pub fn set_code(code: Option<&str>) -> Result<(), String> {
    let mut e = entry_or_new()?;
    e.lock = code.map(|c| {
        let salt = random::<16>();
        LockHash { salt: B64.encode(salt), hash: hash_code(c, &salt, CODE_ROUNDS), rounds: CODE_ROUNDS }
    });
    write_entry(&e)
}

/// For a forgotten code: the lock goes, and so do the passwords it protected.
pub fn reset(s: &mut Saved) -> Result<(), String> {
    write_entry(&fresh_entry())?;
    for p in secrets(s) {
        p.clear();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Device;

    fn saved(password: &str) -> Saved {
        let mut s = Saved::fresh(0);
        s.devices.push(Device {
            id: 9,
            name: "Cashier".into(),
            serial: "x".into(),
            kind: DeviceKind::NetCamera { host: "h".into(), user: "u".into(), password: password.into(), channel: 1, rtsp_port: 554, path: String::new() },
            favorite: false,
            notify: true,
        });
        s.ccos.token = "ccos-token".into();
        s
    }
    fn password(s: &Saved) -> &str {
        match &s.devices.last().unwrap().kind {
            DeviceKind::NetCamera { password, .. } => password,
            _ => panic!(),
        }
    }
    fn forget_cache() {
        *CACHE.lock().unwrap() = None;
    }

    /// One test, because it uses this computer's real credential store (on Windows and Mac).
    #[test]
    fn whole_life_of_the_vault() {
        store::delete();
        forget_cache();
        assert!(!has_lock());

        // Saving encrypts, and a later start of the app can read it back.
        let s = saved("รหัส-p@ss");
        let text = serde_json::to_string(&sealed_copy(&s)).unwrap();
        assert!(!text.contains("p@ss") && !text.contains("ccos-token"), "{text}");
        assert_eq!(problem(), None);
        forget_cache();
        let mut back: Saved = serde_json::from_str(&text).unwrap();
        assert!(is_sealed(password(&back)));
        open_secrets(&mut back);
        assert_eq!(password(&back), "รหัส-p@ss");
        assert_eq!(back.ccos.token, "ccos-token");

        // Lock code: survives a restart and leaves the passwords readable.
        set_code(Some("2468")).unwrap();
        forget_cache();
        assert!(has_lock() && check_code("2468") && !check_code("2469") && !check_code(""));
        let mut again: Saved = serde_json::from_str(&text).unwrap();
        open_secrets(&mut again);
        assert_eq!(password(&again), "รหัส-p@ss");
        // Wrong tries survive a restart too.
        set_tries(Tries { wrong: 6, wait_until: 99 }).unwrap();
        forget_cache();
        assert_eq!(tries(), Tries { wrong: 6, wait_until: 99 });
        assert!(check_code("2468"));
        set_tries(Tries::default()).unwrap();
        // An entry from an older version has no tries.
        assert_eq!(serde_json::from_str::<Entry>(r#"{"key":"k"}"#).unwrap().tries, Tries::default());
        set_code(None).unwrap();
        assert!(!has_lock() && !check_code("2468"));

        // A refusing store: sealed passwords are kept as they are, never emptied or sealed twice.
        *CACHE.lock().unwrap() = Some(Err("denied".into()));
        let mut refused: Saved = serde_json::from_str(&text).unwrap();
        open_secrets(&mut refused);
        assert!(is_sealed(password(&refused)));
        assert_eq!(password(&sealed_copy(&refused)), password(&refused));
        assert!(problem().is_some());
        forget_cache();

        // Forgotten code: lock and passwords are gone, and the old file no longer opens.
        set_code(Some("1357")).unwrap();
        reset(&mut back).unwrap();
        assert!(!has_lock());
        assert_eq!((password(&back), back.ccos.token.as_str()), ("", ""));
        let mut old: Saved = serde_json::from_str(&text).unwrap();
        open_secrets(&mut old);
        assert!(is_sealed(password(&old)));

        store::delete();
        forget_cache();
    }
}
