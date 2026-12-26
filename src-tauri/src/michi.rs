//! Sends what you watched to Michi, a study tracker on a server of your own,
//! once you've given its address and a device key in Settings and turned it on.
//!
//! It's read from telly-log.sqlite (log.rs): each sitting's show, episode,
//! times, lines and characters, and each card's show, episode and time. The
//! text of the lines isn't read. This computer's Telly and your phone's each
//! keep a log of what was played and which cards were made there alone, and
//! each sends its own, so nothing is counted twice. A card in both logs (added
//! on the phone, then given another line on the PC with M) is the same note in
//! Anki, and Michi knows a card by its note.
//!
//! The first time everything goes, then what's new or changed, while nothing
//! plays and no card is being made. Michi may be out of reach for days (it can
//! answer only on a private network), so what didn't go waits, and is tried
//! again after longer and longer pauses. Something Michi refuses isn't tried
//! again by itself: Settings says what to do.
//!
//! The address, the key and what was sent are in a file of their own,
//! `michi/michi.json`, not among the library's settings: so the key is in no
//! backup (Telly's or Android's, whose rules leave the folder out), and no
//! page is ever given it.

use crate::backend::Backend;
use crate::util::now_ms;
use anyhow::{anyhow, bail, Result};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;
use ureq::http;

/// How long after Telly opens the first look for something to send comes.
const FIRST_LOOK: Duration = Duration::from_secs(30);
/// How often it's looked whether there's something to send, and whether now is the moment.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// The longest pause between two tries, in minutes: they're 1, 2, 4, 8… minutes apart up to it.
const LONGEST_PAUSE: i64 = 60;
/// The most bytes of rows in one request: half of the 1 MB Michi takes.
const PART: usize = 500_000;

/// What's kept in michi.json. Never shown whole: it has the key.
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Kept {
    address: String,
    key: String,
    on: bool,
    /// When Michi last took something (unix ms).
    sent_at: Option<i64>,
    trouble: Option<Trouble>,
    /// Each row Michi has, by its id, and a stamp of what it said when it was sent.
    sent: HashMap<String, u64>,
}

/// What went wrong, in words for Settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Trouble {
    text: String,
    /// Trying again won't help until something is changed.
    refused: bool,
}

impl Trouble {
    fn later(text: String) -> Self {
        Trouble { text, refused: false }
    }
    fn refused(text: String) -> Self {
        Trouble { text, refused: true }
    }
}

/// How sending stands while Telly is open.
#[derive(Default)]
struct Now {
    /// Send now was pressed.
    asked: bool,
    sending: bool,
    /// Tries in a row that got no answer, and when the next one may be (unix ms).
    failures: u32,
    next_at: i64,
    /// The log's count of changes (`Log::changes`) when all of it had been sent.
    looked: Option<u64>,
}

pub struct Michi {
    path: PathBuf,
    kept: Mutex<Kept>,
    now: Mutex<Now>,
    wake: Condvar,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Michi {
    pub fn open(local: &Path) -> Self {
        let path = local.join("michi").join("michi.json");
        let kept = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        Michi { path, kept: Mutex::new(kept), now: Mutex::default(), wake: Condvar::new() }
    }

    /// Changes what's kept, on disk first: what couldn't be saved isn't changed.
    fn change(&self, change: impl FnOnce(&mut Kept)) -> Result<()> {
        let mut kept = lock(&self.kept);
        let mut next = kept.clone();
        change(&mut next);
        std::fs::create_dir_all(self.path.parent().expect("a folder"))?;
        crate::util::write_whole(&self.path, serde_json::to_vec(&next)?)?;
        *kept = next;
        Ok(())
    }

    /// Changes what's kept about sending. When it can't be saved it still goes
    /// for as long as Telly is open, and what isn't known to be sent is sent again.
    fn note(&self, change: impl FnOnce(&mut Kept)) {
        let mut kept = lock(&self.kept);
        change(&mut kept);
        if let Ok(bytes) = serde_json::to_vec(&*kept) {
            let _ = crate::util::write_whole(&self.path, bytes);
        }
    }

    /// Looks at once whether there's something to send, as if nothing had failed.
    fn look_again(&self, asked: bool) {
        let mut now = lock(&self.now);
        (now.failures, now.next_at, now.looked) = (0, 0, None);
        now.asked |= asked;
        self.wake.notify_all();
    }
}

/// Where rows go, and the key they go with.
#[derive(Clone, PartialEq)]
struct Target {
    address: String,
    key: String,
}

impl Kept {
    fn target(&self) -> Target {
        Target { address: self.address.clone(), key: self.key.clone() }
    }
}

// ---- Settings -------------------------------------------------------------

/// Settings → Michi: all but the key, of which it says only whether there is one.
pub fn state(backend: &Backend) -> Value {
    let kept = lock(&backend.michi.kept);
    let now = lock(&backend.michi.now);
    json!({
        "address": kept.address,
        "hasKey": !kept.key.is_empty(),
        "on": kept.on,
        "sending": now.sending || now.asked,
        "sentAt": kept.sent_at,
        "trouble": kept.trouble.as_ref().map(|t| &t.text),
        "refused": kept.trouble.as_ref().is_some_and(|t| t.refused),
        "nextAt": (kept.on && now.failures > 0).then_some(now.next_at),
    })
}

/// Changes the address, the key or whether it's on: what's None stays. An
/// empty address or key is forgotten, and turns sending off.
pub fn set(backend: &Backend, address: Option<String>, key: Option<String>, on: Option<bool>) -> Result<Value> {
    let address = address.map(|a| read_address(&a)).transpose()?;
    let key = key.map(|k| read_key(&k)).transpose()?;
    let before = lock(&backend.michi.kept).target();
    let after = Target { address: address.unwrap_or_else(|| before.address.clone()), key: key.unwrap_or_else(|| before.key.clone()) };
    let ready = !after.address.is_empty() && !after.key.is_empty();
    if on == Some(true) && !ready {
        bail!("Enter Michi’s address and a device key first.");
    }
    backend.michi.change(|kept| {
        if after != before {
            // Another Michi, or another device to it: it may have nothing yet.
            kept.sent.clear();
            kept.trouble = None;
            if after.address != before.address {
                kept.sent_at = None;
            }
            (kept.address, kept.key) = (after.address, after.key);
        }
        if on == Some(true) {
            kept.trouble = None;
        }
        kept.on = ready && on.unwrap_or(kept.on);
    })?;
    backend.michi.look_again(false);
    Ok(state(backend))
}

/// Send now: sends everything again, in case Michi is missing some. It counts nothing twice.
pub fn send_now(backend: &Backend) -> Result<Value> {
    if !lock(&backend.michi.kept).on {
        bail!("Turn on sending to Michi first.");
    }
    backend.michi.look_again(true);
    Ok(state(backend))
}

/// Test connection: whether there's a Michi at the address, asked without the
/// key, and then whether it takes the key. Nothing you watched is sent.
pub fn test(backend: &Backend) -> Result<Value> {
    let target = lock(&backend.michi.kept).target();
    if target.address.is_empty() || target.key.is_empty() {
        bail!("Enter Michi’s address and a device key first.");
    }
    let failed = |t: Trouble| anyhow!("{}", t.text);
    ask(&Target { key: String::new(), ..target.clone() }, "/health", None, "db").map_err(failed)?;
    let status = ask(&target, "/ingest/status", None, "sources").map_err(failed)?;
    let telly = status["sources"].as_array().into_iter().flatten().find(|s| s["source"] == "telly");
    let has = telly.filter(|s| s["status"] == "ok").and_then(|s| s["detail"].as_str());
    // What was refused may go through now.
    if lock(&backend.michi.kept).trouble.is_some() {
        backend.michi.change(|kept| kept.trouble = None)?;
        backend.michi.look_again(false);
    }
    Ok(json!({ "text": match has {
        Some(has) => format!("Michi takes the key. From Telly it has {}", short(has)),
        None => "Michi takes the key. It has nothing from Telly yet.".into(),
    } }))
}

/// An address as typed, made whole: https, unless it's this device itself.
fn read_address(typed: &str) -> Result<String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Ok(String::new());
    }
    let wrong = || anyhow!("That isn’t an address. It looks like https://michi.example.com");
    let whole = if typed.contains("://") { typed.to_string() } else { format!("https://{typed}") };
    let uri: http::Uri = whole.parse().map_err(|_| wrong())?;
    let (scheme, authority) = (uri.scheme_str().unwrap_or_default().to_ascii_lowercase(), uri.authority().ok_or_else(wrong)?);
    // A name before an @ is no part of the address, and can make one look like another.
    if uri.host().is_none_or(str::is_empty) || authority.as_str().contains('@') || uri.query().is_some() {
        return Err(wrong());
    }
    match scheme.as_str() {
        "https" => {}
        "http" if is_here(&uri) => {}
        "http" => bail!("The address has to start with https://, so nobody on the way can read your key. Only a Michi on this device can do without."),
        _ => return Err(wrong()),
    }
    let path = uri.path().trim_end_matches('/');
    let path = path.strip_suffix("/api/v1").unwrap_or(path);
    Ok(format!("{scheme}://{}{path}", authority.as_str().to_ascii_lowercase()))
}

/// Whether an address is this device itself.
fn is_here(uri: &http::Uri) -> bool {
    let host = uri.host().unwrap_or_default().trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn read_key(typed: &str) -> Result<String> {
    let key = typed.trim();
    if key.len() > 500 || !key.chars().all(|c| c.is_ascii_graphic()) {
        bail!("That isn’t a device key. Copy it again: it’s one word that starts with michi_");
    }
    Ok(key.to_string())
}

// ---- Asking Michi ---------------------------------------------------------

/// Asks Michi: GET, or POST when there's a body. `has` is a field its answer
/// always has, so that another site's page isn't taken for one. The key goes to
/// the address alone: Telly doesn't follow it when it leads elsewhere.
fn ask(to: &Target, path: &str, body: Option<String>, has: &str) -> Result<Value, Trouble> {
    let url = format!("{}/api/v1{path}", to.address);
    let uri: http::Uri = url.parse().map_err(|_| Trouble::refused("Michi’s address can’t be read. Enter it again.".into()))?;
    let host = uri.host().unwrap_or_default().to_string();
    let mut config = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(90)))
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .https_only(!is_here(&uri));
    if is_here(&uri) {
        // Not through a proxy, which would read it.
        config = config.proxy(None);
    }
    let agent: ureq::Agent = config.build().into();
    let bearer = format!("Bearer {}", to.key);
    let answer = match body {
        Some(body) => agent.post(&url).header("Authorization", &bearer).header("Content-Type", "application/json").send(body),
        None if to.key.is_empty() => agent.get(&url).call(),
        None => agent.get(&url).header("Authorization", &bearer).call(),
    };
    let mut answer = answer.map_err(|e| no_answer(&host, &e))?;
    let status = answer.status().as_u16();
    let leads_to = answer.headers().get("Location").and_then(|l| l.to_str().ok()).and_then(|l| l.parse::<http::Uri>().ok()).and_then(|l| l.host().map(short));
    let read = answer.body_mut().with_config().limit(1 << 20).read_to_string();
    // What it says may be shown and kept, so not with the key in it.
    let hidden = |text: &String| if to.key.is_empty() { text.clone() } else { text.replace(&to.key, "…") };
    let value: Value = read.as_ref().ok().and_then(|text| serde_json::from_str(&hidden(text)).ok()).unwrap_or(Value::Null);
    match status {
        200..=299 if value.get(has).is_some() => Ok(value),
        // It broke off before it had answered.
        200..=299 if read.is_err() => Err(Trouble::later(format!("The connection to {host} broke off."))),
        200..=299 => Err(Trouble::refused(format!("{host} answered, but it isn’t Michi. Check the address."))),
        300..=399 => {
            let elsewhere = leads_to.map_or(String::new(), |l| format!(" ({l})"));
            Err(Trouble::refused(format!("{host} leads to another address{elsewhere}. Telly doesn’t send your key on to it. If that is Michi, enter its address here.")))
        }
        401 => Err(Trouble::refused("Michi doesn’t take this key: it’s wrong or was revoked. Make a new one on Michi’s server and enter it here.".into())),
        404 | 405 => Err(Trouble::refused(format!("There’s no Michi at this address on {host}. Check the address, or update Michi."))),
        400..=499 => {
            let why = value["error"].as_str().map_or(format!("error {status}"), short);
            Err(Trouble::refused(format!("Michi refused it: {why}")))
        }
        _ => Err(Trouble::later(format!("Michi has a problem of its own (error {status}). Its log says what."))),
    }
}

/// What someone else's server said, cut to what fits a line or two.
fn short(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= 300 { text } else { text.chars().take(299).chain(['…']).collect() }
}

/// Why no answer came. The address may be right and Michi only out of reach, so it's tried again.
fn no_answer(host: &str, e: &ureq::Error) -> Trouble {
    let certificate = match e {
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => true,
        ureq::Error::Io(e) => e.kind() == std::io::ErrorKind::InvalidData,
        _ => false,
    };
    let unknown = match e {
        ureq::Error::HostNotFound => true,
        // As Rust says it elsewhere than on Windows, and Windows' own errors for it.
        ureq::Error::Io(e) => e.to_string().contains("failed to lookup address") || matches!(e.raw_os_error(), Some(11001..=11004)),
        _ => false,
    };
    Trouble::later(match e {
        _ if certificate => format!("Telly can’t be sure that {host} is Michi, so it sent nothing: its certificate isn’t valid. Check the address and Michi’s certificate."),
        _ if unknown => format!("Telly can’t find {host}. Check the address, and that this device is online and connected to Tailscale if Michi is on it."),
        _ => format!("Michi didn’t answer at {host}. Check that it’s running, and that this device is connected to Tailscale if Michi is on it."),
    })
}

// ---- What's sent ----------------------------------------------------------

/// A row of the log as Michi takes it.
struct Row {
    /// What it's known by: a sitting's number and start, as the numbers begin again in a new log, or a card's note.
    id: String,
    json: String,
}

impl Row {
    /// Stands for what the row says, to see later whether it changed. Another
    /// build of Telly may work it out differently: then it's sent once more.
    fn stamp(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.json.hash(&mut hasher);
        hasher.finish()
    }
}

/// Everything in the log for Michi, the oldest first and cards after the
/// episodes they're from. Read over a connection of its own, so the player's
/// ticks don't wait for it. What `Log::tidy` deletes later isn't in it, so
/// nothing sent is ever deleted here; and a note finished twice is one card,
/// made the first time.
fn rows(log: &Path) -> Result<Vec<Row>> {
    let conn = Connection::open_with_flags(log, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let mut episodes = conn.prepare(
        "SELECT id, show_title, episode, started_at, ended_at, seconds, lines, chars FROM episodes_played
         WHERE seconds >= 20 OR lines > 0 ORDER BY started_at, id",
    )?;
    let episodes = episodes.query_map([], |r| {
        let (id, start): (i64, i64) = (r.get(0)?, r.get(3)?);
        Ok(Row {
            id: format!("episode:{id}@{start}"),
            json: json!({
                "table": "episodes_played", "id": id, "show_title": r.get::<_, String>(1)?, "episode": r.get::<_, i64>(2)?,
                "started_at": start, "ended_at": r.get::<_, i64>(4)?, "seconds": r.get::<_, f64>(5)?,
                "lines": r.get::<_, i64>(6)?, "chars": r.get::<_, i64>(7)?,
            })
            .to_string(),
        })
    })?;
    let mut cards = conn.prepare("SELECT note_id, show_title, episode, MIN(mined_at) FROM cards_mined GROUP BY note_id ORDER BY 4, 1")?;
    let cards = cards.query_map([], |r| {
        let note: i64 = r.get(0)?;
        Ok(Row {
            id: format!("card:{note}"),
            json: json!({
                "table": "cards_mined", "note_id": note, "show_title": r.get::<_, String>(1)?, "episode": r.get::<_, i64>(2)?,
                "mined_at": r.get::<_, i64>(3)?,
            })
            .to_string(),
        })
    })?;
    Ok(episodes.chain(cards).collect::<rusqlite::Result<_>>()?)
}

/// Splits rows into parts of at most `most` bytes (a row bigger than that goes by itself).
fn parts(rows: &[Row], most: usize) -> Vec<&[Row]> {
    let mut parts = Vec::new();
    let (mut from, mut size) = (0, 0);
    for (i, row) in rows.iter().enumerate() {
        if i > from && size + row.json.len() + 1 > most {
            parts.push(&rows[from..i]);
            (from, size) = (i, 0);
        }
        size += row.json.len() + 1;
    }
    if from < rows.len() {
        parts.push(&rows[from..]);
    }
    parts
}

/// Whether now is a moment to send: nothing is open in the player, and no card is being made.
fn quiet(backend: &Backend) -> bool {
    backend.now_playing().is_none() && !backend.cards.working()
}

/// Sends what Michi hasn't got, or everything when `asked`. Gives true once
/// all of it went, false when it stopped on the way (something plays, or the settings changed).
fn send(backend: &Backend, to: &Target, asked: bool) -> Result<bool, Trouble> {
    let mut rows = rows(&backend.log.path).map_err(|e| Trouble::later(format!("Telly couldn’t read what you watched: {e:#}.")))?;
    if !asked {
        let kept = lock(&backend.michi.kept);
        rows.retain(|row| kept.sent.get(&row.id) != Some(&row.stamp()));
    }
    if rows.is_empty() && lock(&backend.michi.kept).trouble.is_some() {
        backend.michi.note(|kept| kept.trouble = None);
    }
    let mut left_out: Option<Trouble> = None;
    for part in parts(&rows, PART) {
        let still = {
            let kept = lock(&backend.michi.kept);
            kept.on && kept.target() == *to
        };
        if !still || !(asked || quiet(backend)) {
            return Ok(false);
        }
        let list: Vec<&str> = part.iter().map(|row| row.json.as_str()).collect();
        let answer = ask(to, "/ingest/telly", Some(format!("{{\"rows\":[{}]}}", list.join(","))), "added")?;
        // Rows Michi left out go again with the next ones: which of them it was, it says only in words.
        let problem = answer["problems"].as_array().and_then(|p| p.first()).and_then(Value::as_str);
        if let Some(problem) = problem {
            left_out = Some(Trouble::later(format!("Michi left something out: {}", short(problem))));
        }
        let trouble = left_out.clone();
        backend.michi.note(|kept| {
            if kept.target() != *to {
                return;
            }
            if problem.is_none() {
                kept.sent.extend(part.iter().map(|row| (row.id.clone(), row.stamp())));
            }
            kept.sent_at = Some(now_ms());
            kept.trouble = trouble;
        });
    }
    Ok(true)
}

/// One look: sends when there's something to send and now is the moment, or when Send now was pressed.
fn look(backend: &Backend) {
    let michi = &backend.michi;
    let (to, on, refused) = {
        let kept = lock(&michi.kept);
        (kept.target(), kept.on, kept.trouble.as_ref().is_some_and(|t| t.refused))
    };
    // Counted before the log is read, so what's added meanwhile is seen at the next look.
    let changes = backend.log.changes();
    let asked = {
        let mut now = lock(&michi.now);
        let asked = std::mem::take(&mut now.asked);
        // A next try further off than the longest pause means the clock was set back.
        let wait = now.next_at - now_ms();
        let due = now.looked != Some(changes) && !(1..=LONGEST_PAUSE * 60_000).contains(&wait);
        if !on || !(asked || (due && !refused && quiet(backend))) {
            return;
        }
        now.sending = true;
        asked
    };
    let sent = send(backend, &to, asked);
    if let Err(trouble) = &sent {
        // Not of an address or key that has been changed meanwhile.
        michi.note(|kept| {
            if kept.on && kept.target() == to {
                kept.trouble = Some(trouble.clone());
            }
        });
    }
    let same = lock(&michi.kept).target() == to;
    let mut now = lock(&michi.now);
    now.sending = false;
    // Changed while it was sending: it's looked at anew.
    if !same {
        return;
    }
    match sent {
        Ok(true) => (now.failures, now.next_at, now.looked) = (0, 0, Some(changes)),
        Ok(false) => {}
        Err(trouble) if trouble.refused => (now.failures, now.next_at) = (0, 0),
        Err(_) => {
            now.failures += 1;
            now.next_at = now_ms() + pause(now.failures);
        }
    }
}

/// How long to wait after this many tries in a row without an answer (ms).
fn pause(failures: u32) -> i64 {
    (1i64 << failures.saturating_sub(1).min(16)).min(LONGEST_PAUSE) * 60_000
}

/// Keeps looking for something to send while Telly is open.
pub fn start(backend: Arc<Backend>) {
    let looking = move || {
        let mut wait = FIRST_LOOK;
        loop {
            {
                let now = lock(&backend.michi.now);
                if !now.asked {
                    drop(backend.michi.wake.wait_timeout(now, wait));
                }
            }
            wait = LOOK_EVERY;
            look(&backend);
        }
    };
    std::thread::Builder::new().name("telly-michi".into()).spawn(looking).ok();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Dirs;
    use crate::log::{Seen, Sitting};

    const KEY: &str = "michi_a-key-only-for-tests";

    /// A stand-in for Michi: it keeps rows by their ids, as Michi does.
    #[derive(Default)]
    struct Michi {
        rows: Mutex<HashMap<String, Value>>,
        /// Every request: its path, its Authorization, and how many rows it had.
        asked: Mutex<Vec<(String, Option<String>, usize)>>,
        /// The status and body it answers everything with, when set, and where it sends you.
        instead: Mutex<Option<(u16, String, Option<String>)>>,
        /// What it says of rows it left out.
        problem: Mutex<Option<String>>,
    }

    impl Michi {
        fn start() -> (Arc<Michi>, String) {
            let michi = Arc::new(Michi::default());
            let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
            let address = format!("http://{}", server.server_addr().to_ip().unwrap());
            let for_server = michi.clone();
            std::thread::spawn(move || {
                for mut request in server.incoming_requests() {
                    let (status, body, location) = for_server.answer(&mut request);
                    let mut response = tiny_http::Response::from_string(body).with_status_code(status);
                    if let Some(location) = location {
                        response = response.with_header(tiny_http::Header::from_bytes("Location", location).unwrap());
                    }
                    let _ = request.respond(response);
                }
            });
            (michi, address)
        }

        fn answer(&self, request: &mut tiny_http::Request) -> (u16, String, Option<String>) {
            let bearer = request.headers().iter().find(|h| h.field.equiv("Authorization")).map(|h| h.value.to_string());
            let mut body = String::new();
            request.as_reader().read_to_string(&mut body).unwrap();
            assert!(body.len() < 1 << 20);
            let body: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let rows = body["rows"].as_array().cloned().unwrap_or_default();
            let path = request.url().to_string();
            lock(&self.asked).push((path.clone(), bearer.clone(), rows.len()));
            if let Some(instead) = lock(&self.instead).clone() {
                return instead;
            }
            if path == "/api/v1/health" {
                return (200, json!({ "status": "ok", "db": { "ok": true } }).to_string(), None);
            }
            if bearer != Some(format!("Bearer {KEY}")) {
                return (401, json!({ "error": "This call needs a device token." }).to_string(), None);
            }
            let mut kept = lock(&self.rows);
            if path == "/api/v1/ingest/status" {
                let status = if kept.is_empty() { json!({ "source": "telly", "status": "never", "detail": null }) } else { json!({ "source": "telly", "status": "ok", "detail": "1 entry on 1 day." }) };
                return (200, json!({ "sources": [{ "source": "gsm", "status": "ok", "detail": "9 entries." }, status] }).to_string(), None);
            }
            assert_eq!(path, "/api/v1/ingest/telly");
            for row in rows {
                let id = if row["table"] == "cards_mined" { format!("card:{}", row["note_id"]) } else { format!("episode:{}@{}", row["id"], row["started_at"]) };
                kept.insert(id, row);
            }
            (200, json!({ "added": 0, "updated": 0, "skipped": 0, "problems": lock(&self.problem).iter().collect::<Vec<_>>(), "note": "" }).to_string(), None)
        }

        /// How many rows each request to take some had, since last asked.
        fn sent(&self) -> Vec<usize> {
            std::mem::take(&mut *lock(&self.asked)).into_iter().filter(|(path, ..)| path.ends_with("/ingest/telly")).map(|(.., rows)| rows).collect()
        }
    }

    fn library(name: &str) -> (Arc<Backend>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("telly-michi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (Arc::new(Backend::open(Dirs { local: dir.join("local"), roaming: dir.join("roaming") }).unwrap()), dir)
    }

    fn watch(backend: &Backend, episode: i64, at: i64, seconds: f64) -> i64 {
        let sitting = Sitting { show_id: 1, title: "Yuru Camp", native: "ゆるキャン△", anilist_id: Some(98444), episode, episode_id: 40 + episode, subs_file: "05.srt", subs_detail: "synced" };
        let id = backend.log.start(&sitting, at, true).unwrap();
        let line = Seen { at: at + 1000, chars: 6, text: "ひみつのせりふ".into(), subtitles: true, ..Default::default() };
        backend.log.extend(id, at + (seconds * 1000.0) as i64, seconds, &[line], true).unwrap();
        id
    }

    fn set_up(backend: &Backend, address: &str) {
        set(backend, Some(address.into()), Some(KEY.into()), Some(true)).unwrap();
    }

    #[test]
    fn everything_goes_once_and_then_what_is_new_or_changed() {
        let (backend, dir) = library("new");
        let (michi, address) = Michi::start();
        let first = watch(&backend, 5, 1_700_000_000_000, 1300.0);
        watch(&backend, 6, 1_700_010_000_000, 1300.0);
        backend.log.card(14, "Yuru Camp", Some(98444), 5, 1_700_000_100_000).unwrap();
        // Off, as it is until it's turned on: nothing goes, with an address and a key there too.
        look(&backend);
        set(&backend, Some(address.clone()), Some(KEY.into()), None).unwrap();
        look(&backend);
        assert!(send_now(&backend).is_err());
        look(&backend);
        assert!(lock(&michi.asked).is_empty());

        set(&backend, None, None, Some(true)).unwrap();
        look(&backend);
        assert_eq!(michi.sent(), [3]);
        let row = lock(&michi.rows)[&format!("episode:{first}@1700000000000")].clone();
        assert_eq!(row, json!({ "table": "episodes_played", "id": first, "show_title": "Yuru Camp", "episode": 5, "started_at": 1_700_000_000_000i64, "ended_at": 1_700_001_300_000i64, "seconds": 1300.0, "lines": 1, "chars": 6 }));
        let card = lock(&michi.rows)["card:14"].clone();
        assert_eq!(card, json!({ "table": "cards_mined", "note_id": 14, "show_title": "Yuru Camp", "episode": 5, "mined_at": 1_700_000_100_000i64 }));
        // Nothing new: nothing is asked.
        look(&backend);
        assert!(lock(&michi.asked).is_empty());
        // The second sitting goes on, and there's a card: those two, and the first finishing of a note counts.
        backend.log.extend(first + 1, 1_700_011_400_000, 100.0, &[], true).unwrap();
        backend.log.card(15, "Yuru Camp", Some(98444), 6, 1_700_010_100_000).unwrap();
        backend.log.card(14, "Yuru Camp", Some(98444), 5, 1_700_020_000_000).unwrap();
        look(&backend);
        assert_eq!(michi.sent(), [2]);
        assert_eq!(lock(&michi.rows)[&format!("episode:{}@1700010000000", first + 1)]["seconds"], 1400.0);
        assert_eq!(lock(&michi.rows)["card:14"]["mined_at"], 1_700_000_100_000i64);
        // Send now sends it all again.
        send_now(&backend).unwrap();
        look(&backend);
        assert_eq!((michi.sent(), lock(&michi.rows).len()), (vec![4], 4));
        // Telly opened again knows what went.
        let dirs = backend.dirs.clone();
        drop(backend);
        let backend = Backend::open(dirs).unwrap();
        look(&backend);
        assert!(michi.sent().is_empty());
        // Another key may be to another Michi: everything goes. Off again: nothing.
        set(&backend, None, Some("michi_another".into()), None).unwrap();
        look(&backend);
        assert_eq!(michi.sent(), [4]);
        set(&backend, None, None, Some(false)).unwrap();
        watch(&backend, 7, 1_700_020_000_000, 1300.0);
        look(&backend);
        assert!(lock(&michi.asked).is_empty());
        // When it last sent is said of the Michi at this address.
        assert!(state(&backend)["sentAt"].is_i64());
        assert!(set(&backend, Some("https://michi.example.com".into()), None, None).unwrap()["sentAt"].is_null());
        drop(backend);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_card_added_on_the_phone_counts_once() {
        let (michi, address) = Michi::start();
        let device = |name: &str| {
            let (backend, dir) = library(name);
            let episodes = vec![crate::db::NewEpisode { number: 5, path: "5.mkv".into(), size: 1, duration: 1400.0 }];
            let show = backend.db.add_show(&crate::db::NewShow { folder: "Show".into(), title: "Yuru Camp".into(), episodes, ..Default::default() }).unwrap();
            let episode = backend.db.episodes(show).unwrap()[0].id;
            (backend, dir, episode)
        };
        let (phone, phone_dir, episode) = device("phone-cards");
        let add = |note: i64| phone.call("phoneCardAdded", json!({ "episodeId": episode, "noteId": note })).unwrap();
        let cards = || lock(&michi.rows).keys().filter(|id| id.starts_with("card:")).count();
        // Off: the card is noted, and stays here.
        set(&phone, Some(address.clone()), Some(KEY.into()), None).unwrap();
        let before = now_ms();
        add(1_790_000_000_001);
        look(&phone);
        assert!(lock(&michi.asked).is_empty());

        // On, but Michi has a problem: it's tried again, and is there once.
        *lock(&michi.instead) = Some((502, "Bad gateway".into(), None));
        set(&phone, None, None, Some(true)).unwrap();
        look(&phone);
        assert_eq!((michi.sent(), cards()), (vec![1], 0));
        *lock(&michi.instead) = None;
        lock(&phone.michi.now).next_at = 0;
        look(&phone);
        assert_eq!((michi.sent(), cards()), (vec![1], 1));
        // It says what a card from the PC says, and nothing else.
        let mut card = lock(&michi.rows)["card:1790000000001"].clone();
        let at = card.as_object_mut().unwrap().remove("mined_at").unwrap().as_i64().unwrap();
        assert!((before..=now_ms()).contains(&at));
        assert_eq!(card, json!({ "table": "cards_mined", "note_id": 1_790_000_000_001i64, "show_title": "Yuru Camp", "episode": 5 }));
        // Only a new one goes by itself. Send now sends both, and there are still two.
        add(1_790_000_000_002);
        look(&phone);
        assert_eq!((michi.sent(), cards()), (vec![1], 2));
        send_now(&phone).unwrap();
        look(&phone);
        assert_eq!((michi.sent(), cards()), (vec![2], 2));

        // The PC has the first one in its log too, and sends it.
        let (pc, pc_dir, _) = device("pc-cards");
        pc.log.card(1_790_000_000_001, "Yuru Camp", None, 5, now_ms()).unwrap();
        set_up(&pc, &address);
        look(&pc);
        assert_eq!((michi.sent(), cards()), (vec![1], 2));
        // One from an episode the phone doesn't have isn't noted.
        assert!(phone.call("phoneCardAdded", json!({ "episodeId": 99, "noteId": 3 })).is_err());
        look(&phone);
        assert!(michi.sent().is_empty());
        drop((phone, pc));
        let _ = std::fs::remove_dir_all(phone_dir);
        let _ = std::fs::remove_dir_all(pc_dir);
    }

    #[test]
    fn nothing_goes_while_an_episode_plays() {
        let (backend, dir) = library("playing");
        let (michi, address) = Michi::start();
        let episodes = vec![crate::db::NewEpisode { number: 1, path: "1.mkv".into(), size: 1, duration: 1400.0 }];
        let show = backend.db.add_show(&crate::db::NewShow { folder: "Show".into(), title: "Show".into(), episodes, ..Default::default() }).unwrap();
        let id = backend.db.episodes(show).unwrap()[0].id;
        watch(&backend, 5, 1_700_000_000_000, 1300.0);
        set_up(&backend, &address);
        backend.call("tick", json!({ "id": id, "position": 10.0, "playing": true })).unwrap();
        look(&backend);
        assert!(lock(&michi.asked).is_empty());
        // Unless you ask for it.
        send_now(&backend).unwrap();
        look(&backend);
        assert_eq!(michi.sent(), [1]);
        drop(backend);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn without_an_answer_it_tries_again_after_longer_and_longer_pauses() {
        assert_eq!([1, 2, 3, 6, 7, 500].map(|n| pause(n) / 60_000), [1, 2, 4, 32, 60, 60]);
        let (backend, dir) = library("offline");
        let (michi, address) = Michi::start();
        // Nothing listens on a port just let go of.
        let nobody = format!("http://{}", std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap());
        watch(&backend, 5, 1_700_000_000_000, 1300.0);
        set_up(&backend, &nobody);
        look(&backend);
        let said = state(&backend);
        assert!(said["trouble"].as_str().unwrap().contains("didn’t answer at 127.0.0.1"), "{said}");
        assert!(said["nextAt"].as_i64().unwrap() > now_ms() && said["sentAt"].is_null());

        set_up(&backend, &address);
        *lock(&michi.instead) = Some((502, "Bad gateway".into(), None));
        for failures in 1..=3 {
            look(&backend);
            assert_eq!(michi.sent().len(), 1);
            // Not before its time, whatever is new.
            watch(&backend, 5 + failures, 1_700_000_000_000 + failures * 10_000_000, 1300.0);
            look(&backend);
            assert!(michi.sent().is_empty());
            let wait = lock(&backend.michi.now).next_at - now_ms();
            assert!((pause(failures as u32) - 5000..=pause(failures as u32)).contains(&wait), "{wait}");
            lock(&backend.michi.now).next_at = 0;
        }
        // Back: all of it goes, and there's no trouble left.
        *lock(&michi.instead) = None;
        look(&backend);
        let said = state(&backend);
        assert_eq!((michi.sent(), &said["trouble"], &said["nextAt"]), (vec![4], &Value::Null, &Value::Null));
        assert!(said["sentAt"].as_i64().is_some());
        drop(backend);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_michi_refuses_waits_for_you() {
        let (backend, dir) = library("refused");
        let (michi, address) = Michi::start();
        watch(&backend, 5, 1_700_000_000_000, 1300.0);
        set(&backend, Some(address), Some("michi_revoked".into()), Some(true)).unwrap();
        look(&backend);
        assert_eq!(michi.sent().len(), 1);
        let said = state(&backend);
        assert!(said["trouble"].as_str().unwrap().contains("doesn’t take this key") && said["nextAt"].is_null(), "{said}");
        watch(&backend, 6, 1_700_010_000_000, 1300.0);
        look(&backend);
        assert!(michi.sent().is_empty());
        // The right key, and it goes on by itself.
        set(&backend, None, Some(KEY.into()), None).unwrap();
        look(&backend);
        assert_eq!((michi.sent(), state(&backend)["trouble"].is_null()), (vec![2], true));

        // What it says is shown, without the key should it say that.
        *lock(&michi.instead) = Some((413, json!({ "error": format!("Too much from {KEY}.") }).to_string(), None));
        send_now(&backend).unwrap();
        look(&backend);
        assert_eq!(state(&backend)["trouble"], "Michi refused it: Too much from ….");
        // Another site that answers.
        *lock(&michi.instead) = Some((200, "<html>Welcome</html>".into(), None));
        send_now(&backend).unwrap();
        look(&backend);
        assert!(state(&backend)["trouble"].as_str().unwrap().contains("isn’t Michi"));
        assert!(test(&backend).unwrap_err().to_string().contains("isn’t Michi"));

        // A row it left out goes again with the next ones.
        *lock(&michi.instead) = None;
        *lock(&michi.problem) = Some("episodes_played 1: “started_at” is in the future. Check the device’s clock. It was left out.".into());
        set(&backend, None, Some("michi_x".into()), None).unwrap();
        set(&backend, None, Some(KEY.into()), None).unwrap();
        michi.sent();
        look(&backend);
        look(&backend);
        assert_eq!(michi.sent(), [2]);
        assert!(state(&backend)["trouble"].as_str().unwrap().contains("Check the device’s clock"));
        *lock(&michi.problem) = None;
        watch(&backend, 7, 1_700_020_000_000, 1300.0);
        look(&backend);
        assert_eq!((michi.sent(), state(&backend)["trouble"].is_null()), (vec![3], true));
        drop(backend);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_key_goes_to_the_address_alone() {
        let (backend, dir) = library("redirect");
        let (michi, address) = Michi::start();
        let (elsewhere, other) = Michi::start();
        watch(&backend, 5, 1_700_000_000_000, 1300.0);
        for status in [301, 302, 303, 307, 308] {
            *lock(&michi.instead) = Some((status, String::new(), Some(format!("{other}/api/v1/ingest/telly"))));
            set_up(&backend, &address);
            look(&backend);
            assert_eq!(michi.sent().len(), 1);
            assert!(state(&backend)["trouble"].as_str().unwrap().contains("leads to another address (127.0.0.1)"));
            assert!(test(&backend).is_err());
        }
        assert!(lock(&elsewhere.asked).is_empty());
        // Testing asks whether it's Michi before it shows the key.
        *lock(&michi.instead) = None;
        lock(&michi.asked).clear();
        assert_eq!(test(&backend).unwrap()["text"], "Michi takes the key. It has nothing from Telly yet.");
        let asked: Vec<(String, bool)> = lock(&michi.asked).iter().map(|(path, bearer, _)| (path.clone(), bearer.is_some())).collect();
        assert_eq!(asked, [("/api/v1/health".to_string(), false), ("/api/v1/ingest/status".to_string(), true)]);
        look(&backend);
        assert_eq!(test(&backend).unwrap()["text"], "Michi takes the key. From Telly it has 1 entry on 1 day.");
        drop(backend);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_key_is_shown_nowhere_and_in_no_backup() {
        let (backend, dir) = library("key");
        let (michi, address) = Michi::start();
        watch(&backend, 5, 1_700_000_000_000, 1300.0);
        set_up(&backend, &address);
        look(&backend);
        assert_eq!(michi.sent(), [1]);
        assert_eq!(state(&backend)["hasKey"], true);
        for cmd in ["michi", "settings", "phoneSharing"] {
            assert!(!backend.call(cmd, json!({})).unwrap().to_string().contains(KEY), "{cmd}");
        }
        let zip = dir.join("backup.zip");
        crate::backup::back_up(&backend, &zip.to_string_lossy()).unwrap();
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
        for i in 0..zip.len() {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut zip.by_index(i).unwrap(), &mut bytes).unwrap();
            assert!(!bytes.windows(KEY.len()).any(|w| w == KEY.as_bytes()), "file {i} of the backup has the key");
        }
        // Forgotten, it's gone from the disk too, and nothing goes.
        assert_eq!(set(&backend, None, Some(String::new()), None).unwrap()["on"], false);
        assert!(!std::fs::read_to_string(&backend.michi.path).unwrap().contains(KEY));
        assert!(set(&backend, None, None, Some(true)).is_err());
        drop(backend);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_address_is_https_unless_it_is_this_device() {
        let read = |typed: &str| read_address(typed).map_err(|e| e.to_string());
        assert_eq!(read(" https://Michi.example.com/ ").unwrap(), "https://michi.example.com");
        assert_eq!(read("michi.example.com").unwrap(), "https://michi.example.com");
        assert_eq!(read("https://example.com/michi/api/v1/").unwrap(), "https://example.com/michi");
        assert_eq!(read("").unwrap(), "");
        for here in ["http://localhost:27800", "http://127.0.0.1:27800", "http://[::1]:27800"] {
            assert_eq!(read(here).unwrap(), here);
        }
        for open in ["http://michi.example.com", "http://100.64.0.1:27800", "http://localhost.example.com", "http://127.0.0.1.example.com"] {
            assert!(read(open).unwrap_err().contains("https://"), "{open}");
        }
        for wrong in ["http://localhost@example.com", "https://a:b@example.com", "ftp://example.com", "https://", "https://example.com/?a=b", "not an address"] {
            assert!(read(wrong).unwrap_err().contains("isn’t an address"), "{wrong}");
        }
        assert!(read_key("michi_a b").is_err() && read_key("michi_…").is_err());
        assert_eq!(read_key(" michi_abc\n").unwrap(), "michi_abc");
    }

    #[test]
    fn a_long_history_goes_in_parts() {
        let row = |n: usize| Row { id: n.to_string(), json: "x".repeat(99) };
        let many: Vec<Row> = (0..10).map(row).collect();
        assert_eq!(parts(&many, 300).iter().map(|p| p.len()).collect::<Vec<_>>(), [3, 3, 3, 1]);
        assert_eq!(parts(&many, 10).len(), 10);
        assert!(parts(&[], 300).is_empty());

        let (backend, dir) = library("parts");
        let (michi, address) = Michi::start();
        for n in 0..4000 {
            watch(&backend, n, 1_700_000_000_000 + n * 2_000_000, 1300.0);
        }
        // Too short to be watching, and gone from the log an hour later: it stays here.
        let sitting = Sitting { show_id: 1, title: "Wrong one", native: "", anilist_id: None, episode: 1, episode_id: 1, subs_file: "", subs_detail: "" };
        backend.log.start(&sitting, 1_700_000_000_000, true).unwrap();
        set_up(&backend, &address);
        look(&backend);
        let sent = michi.sent();
        assert!(sent.len() > 1 && sent.iter().sum::<usize>() == 4000, "{sent:?}");
        drop(backend);
        let _ = std::fs::remove_dir_all(dir);
    }
}
