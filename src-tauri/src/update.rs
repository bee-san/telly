//! A newer Telly: whether one is out, and installing it. Once a day Telly
//! asks GitHub for its releases, and when the newest is newer than this one
//! the title bar and Settings say so (on the phone, its page does). While one
//! waits to be installed Telly asks once an hour, as another may come out, and
//! Install asks once more: what's installed is the newest there is, whatever
//! came out in between. Install, in Settings → Backup and your data, downloads
//! the release's installer and runs it: it puts the newer Telly in this one's
//! place and opens it. On the phone, Install downloads the release's APK and
//! Android's installer asks you to update. Nothing is installed until you press it.
//!
//!   GET https://api.github.com/repos/bee-san/telly/releases?per_page=10
//!
//! The list and not releases/latest: a release is out for about 20 minutes before
//! its installers are built, and until then the one before it is offered.
//!
//! The Windows installer isn't signed, so what says it's Telly's is where it
//! comes from (Android also checks an APK is signed with the same key as the
//! Telly it replaces): only a file on this project's own releases page, fetched over
//! HTTPS, of the size and SHA-256 GitHub lists for it, is run. Nothing about you or your
//! library is sent: the request is the same from every Telly but for its
//! version, in the User-Agent GitHub asks for. Settings → Backup and your data turns the
//! asking off (updates.check).

use crate::backend::Backend;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const RELEASES: &str = "https://api.github.com/repos/bee-san/telly/releases?per_page=10";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const USER_AGENT: &str = concat!("Telly/", env!("CARGO_PKG_VERSION"));
const FIRST_LOOK: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// How often Telly asks while a newer one waits, and after GitHub didn't answer. GitHub answers 60 questions an hour from one address.
const LOOK_AGAIN: Duration = Duration::from_secs(60 * 60);
/// How often Telly asks while the newer one's installer is being built.
const LOOK_FOR_INSTALLER: Duration = Duration::from_secs(10 * 60);
/// How long GitHub has to answer, and to answer Install, which you're waiting for.
const PATIENCE: Duration = Duration::from_secs(30);
const PATIENCE_FOR_INSTALL: Duration = Duration::from_secs(5);
/// How this Telly's installer's name ends on a release: the PC's is the -setup.exe, the phone's the .apk.
const INSTALLER: &str = if cfg!(target_os = "android") { ".apk" } else { "-setup.exe" };
/// How this Telly's installer starts: a Windows program, or an APK (a zip).
const MAGIC: &[u8; 2] = if cfg!(target_os = "android") { b"PK" } else { b"MZ" };
/// Beside the phone's downloaded APK: the release it's from.
const KEPT: &str = "newer.json";

/// Whether an installer is downloading or running.
static INSTALLING: AtomicBool = AtomicBool::new(false);

/// A release of Telly newer than this one.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Newer {
    /// "0.10.3"
    pub version: String,
    /// Its page on GitHub, with what changed.
    pub page: String,
    /// Its installer, when the release has one yet (it's built after the release is published).
    pub installer: Option<String>,
    /// The installer's size in bytes, as GitHub lists it.
    pub size: Option<u64>,
    /// The installer's checksum, as GitHub lists it: "sha256:…".
    pub digest: Option<String>,
}

/// A version's numbers ("v0.10.2" is [0, 10, 2]). None for anything else (a pre-release's "0.11.0-beta").
fn numbers(version: &str) -> Option<Vec<u64>> {
    version.trim().trim_start_matches('v').split('.').map(|n| n.parse().ok()).collect()
}

/// A release of GitHub's, if it's a later version than `current`, with its
/// installer whose name ends in `installer`. Only addresses on github.com are
/// passed on: the page is opened in your browser.
fn newer(current: &str, release: &Value, installer: &str) -> Option<Newer> {
    if release["draft"] == true || release["prerelease"] == true {
        return None;
    }
    let version = release["tag_name"].as_str()?.trim().trim_start_matches('v').to_string();
    if numbers(&version)? <= numbers(current)? {
        return None;
    }
    let ours = |url: &&str| url.starts_with("https://github.com/bee-san/telly/");
    let mut found = Newer { version, page: release["html_url"].as_str().filter(ours)?.to_string(), installer: None, size: None, digest: None };
    let asset = release["assets"].as_array().into_iter().flatten().find(|asset| {
        asset["name"].as_str().is_some_and(|name| name.ends_with(installer)) && asset["browser_download_url"].as_str().filter(ours).is_some()
    });
    if let Some(asset) = asset {
        found.installer = asset["browser_download_url"].as_str().map(str::to_string);
        found.size = asset["size"].as_u64();
        found.digest = asset["digest"].as_str().map(str::to_string);
    }
    Some(found)
}

/// The newest of GitHub's `releases` later than `current`, by its number and not its place in the
/// list. One whose installer is still being built is passed over while one before it has its own.
fn newest(current: &str, releases: &Value, installer: &str) -> Result<Option<Newer>> {
    let releases = releases.as_array().context("GitHub sent something unexpected")?;
    let mut later: Vec<Newer> = releases.iter().filter_map(|release| newer(current, release, installer)).collect();
    later.sort_by_key(|newer| std::cmp::Reverse(numbers(&newer.version)));
    let built = later.iter().position(|newer| newer.installer.is_some()).unwrap_or(0);
    Ok(later.into_iter().nth(built))
}

/// Asks GitHub for the latest releases, waiting `patience` for the answer.
fn releases(patience: Duration) -> Result<Value> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(patience)).http_status_as_error(false).build().into();
    let mut response = agent
        .get(RELEASES)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| anyhow!("GitHub isn’t reachable ({e})"))?;
    if response.status().as_u16() != 200 {
        return Err(anyhow!("GitHub answered {}", response.status().as_u16()));
    }
    response.body_mut().with_config().limit(4 * 1024 * 1024).read_json().context("GitHub sent something unexpected")
}

/// Keeps the newest of the releases `ask` answers with, for the title bar and Settings. Without an
/// answer what was known stays. When there's nothing newer, what was downloaded into `folder` has
/// done its work, and goes.
fn look(backend: &Backend, folder: &Path, ask: impl FnOnce() -> Result<Value>) -> Result<()> {
    let found = newest(VERSION, &ask()?, INSTALLER)?;
    if found.is_none() && !INSTALLING.load(Ordering::SeqCst) {
        let _ = std::fs::remove_dir_all(folder);
    }
    backend.set_newer(found);
    Ok(())
}

/// Asks GitHub again, now that Install was pressed, and returns the Telly to install. When GitHub
/// doesn't answer within a few seconds, it's the one known already.
pub fn ask_again(backend: &Backend) -> Option<Newer> {
    if let Err(e) = look(backend, &folder(backend), || releases(PATIENCE_FOR_INSTALL)) {
        eprintln!("update: {e:#}; installing the one known");
    }
    backend.newer()
}

/// Where installers are downloaded: on the phone in Telly's own folder, on the PC not, as the installer writes to that.
fn folder(backend: &Backend) -> PathBuf {
    if cfg!(target_os = "android") { backend.dirs.local.join("update") } else { std::env::temp_dir().join("Telly-update") }
}

/// Installers bigger than this aren't Telly's.
const MAX_INSTALLER: u64 = 1024 * 1024 * 1024;

/// An installer on its way: its bytes, and how many there are when that's said.
type Coming = (Box<dyn Read>, Option<u64>);

/// Starts downloading what's at `url`.
fn get(url: &str) -> Result<Coming> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(3600))).http_status_as_error(false).build().into();
    let response = agent.get(url).header("User-Agent", USER_AGENT).call().map_err(|e| anyhow!("GitHub isn’t reachable ({e})"))?;
    if response.status().as_u16() != 200 {
        return Err(anyhow!("GitHub answered {} for the installer", response.status().as_u16()));
    }
    let listed = response.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
    Ok((Box::new(response.into_body().into_with_config().limit(MAX_INSTALLER).reader()), listed))
}

/// Downloads `newer`'s installer into `folder` as `name` with `get`, saying how far it's got, and returns where it is.
/// It has to be the size and checksum GitHub lists for it, and start as this Telly's installers do. One that's there
/// already isn't downloaded again, and an older one goes only once the newer one is whole.
fn download(newer: &Newer, folder: &Path, name: &str, get: impl FnOnce(&str) -> Result<Coming>, progress: impl Fn(f64)) -> Result<PathBuf> {
    let url = newer.installer.as_deref().ok_or_else(|| anyhow!("Telly {}’s installer isn’t built yet. Try again in a few minutes.", newer.version))?;
    if !url.starts_with("https://github.com/bee-san/telly/releases/download/") {
        return Err(anyhow!("That installer isn’t on Telly’s releases page"));
    }
    std::fs::create_dir_all(folder)?;
    let installer = folder.join(crate::util::safe_file_name(name));
    // Without a checksum there's no telling that it's still the same file.
    if newer.digest.is_none() || check(&installer, newer, MAGIC).is_err() {
        let partial = installer.with_extension("part");
        let got = save(newer, get(url)?, &partial, progress).and_then(|()| check(&partial, newer, MAGIC));
        if let Err(e) = got {
            let _ = std::fs::remove_file(&partial);
            return Err(e);
        }
        std::fs::rename(&partial, &installer)?;
    }
    for old in std::fs::read_dir(folder)?.flatten().filter(|old| old.path() != installer) {
        let _ = std::fs::remove_file(old.path());
    }
    Ok(installer)
}

/// Writes an installer that's `coming` to `file`.
fn save(newer: &Newer, coming: Coming, file: &Path, progress: impl Fn(f64)) -> Result<()> {
    let (mut reader, listed) = coming;
    let total = newer.size.or(listed).unwrap_or(0);
    let mut file = std::fs::File::create(file)?;
    let mut buffer = vec![0u8; 1 << 20];
    let mut done = 0u64;
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        std::io::Write::write_all(&mut file, &buffer[..n])?;
        done += n as u64;
        if total > 0 {
            progress((done as f64 / total as f64).min(1.0));
        }
    }
    file.sync_all()?;
    Ok(())
}

/// Whether `file` is `newer`'s installer: of the size and checksum GitHub lists for it, starting with `magic`.
fn check(file: &Path, newer: &Newer, magic: &[u8; 2]) -> Result<()> {
    let got = std::fs::metadata(file)?.len();
    if newer.size.is_some_and(|size| size != got) {
        return Err(anyhow!("The installer didn’t download whole ({got} bytes of {})", newer.size.unwrap_or(0)));
    }
    let mut start = [0u8; 2];
    std::fs::File::open(file)?.read_exact(&mut start).map_err(|_| anyhow!("The installer that downloaded is empty"))?;
    if &start != magic {
        return Err(anyhow!("What downloaded isn’t an installer"));
    }
    if let Some(listed) = newer.digest.as_deref().and_then(|digest| digest.strip_prefix("sha256:")) {
        if !sha256(file)?.eq_ignore_ascii_case(listed.trim()) {
            return Err(anyhow!("What downloaded isn’t the installer GitHub lists. Try again."));
        }
    }
    Ok(())
}

fn sha256(file: &Path) -> Result<String> {
    use sha2::Digest;
    let mut sum = sha2::Sha256::new();
    std::io::copy(&mut std::fs::File::open(file)?, &mut sum)?;
    Ok(sum.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Downloads the newer Telly's installer and runs it, in the background: the
/// title bar shows the download, then this Telly closes and the installer
/// puts the newer one in its place and opens it (/P: without questions, /R:
/// opening Telly after, /UPDATE: over the Telly that's here). What goes wrong
/// is said in a note, and this Telly stays open. The page has had GitHub asked
/// again before (`ask_again`), so that it can say which Telly is coming.
pub fn install(backend: Arc<Backend>) -> Result<Value> {
    let newer = backend.newer().ok_or_else(|| anyhow!("There’s no newer Telly to install"))?;
    if cfg!(target_os = "android") {
        return download_apk(&backend, &newer);
    }
    if !cfg!(windows) {
        return Err(anyhow!("Telly installs itself only on Windows. Its installer is on {}", newer.page));
    }
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err(anyhow!("Telly {} is being installed already", newer.version));
    }
    std::thread::spawn(move || {
        let label = format!("Downloading Telly {}", newer.version);
        let task = |progress: f64| {
            let task = crate::jobs::Task { show_id: 0, episode_id: 0, number: 0, title: "Telly".into(), label: label.clone(), progress };
            crate::jobs::set_task(&backend.jobs.download, Some(task));
        };
        task(0.0);
        let name = format!("Telly_{}_x64-setup.exe", newer.version);
        let ran = download(&newer, &folder(&backend), &name, get, task).and_then(|installer| {
            std::process::Command::new(&installer).args(["/P", "/R", "/UPDATE"]).spawn().with_context(|| format!("starting {}", installer.display()))
        });
        crate::jobs::set_task(&backend.jobs.download, None);
        match ran {
            // The installer takes it from here: it waits for this Telly to close.
            Ok(_) => {
                std::thread::sleep(Duration::from_millis(500));
                std::process::exit(0);
            }
            Err(e) => {
                INSTALLING.store(false, Ordering::SeqCst);
                backend.push_event("failed", &format!("Telly {} wasn’t installed", newer.version), &format!("{e:#}"), 0, 0);
            }
        }
    });
    Ok(serde_json::json!({}))
}

/// On the phone: downloads the newer Telly's APK into Telly's own folder and
/// returns where it is and which Telly it has ({apk, version}), for the page to hand to Android's installer.
fn download_apk(backend: &Backend, newer: &Newer) -> Result<Value> {
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err(anyhow!("Telly {} is downloading already", newer.version));
    }
    let label = format!("Downloading Telly {}", newer.version);
    let task = |progress: f64| {
        let task = crate::jobs::Task { show_id: 0, episode_id: 0, number: 0, title: "Telly".into(), label: label.clone(), progress };
        crate::jobs::set_task(&backend.jobs.download, Some(task));
    };
    let got = download_or_kept(newer, &folder(backend), get, task);
    crate::jobs::set_task(&backend.jobs.download, None);
    INSTALLING.store(false, Ordering::SeqCst);
    let (apk, version) = got?;
    Ok(serde_json::json!({ "apk": apk, "version": version }))
}

/// Downloads `newer`'s APK and keeps it, with what GitHub says of it beside it, until a Telly that new is installed:
/// Android may ask first whether Telly may install apps, and Install then works without the internet too. When it can't
/// be downloaded, one before it that was kept will do. Returns the APK and its version.
fn download_or_kept(newer: &Newer, folder: &Path, get: impl FnOnce(&str) -> Result<Coming>, progress: impl Fn(f64)) -> Result<(PathBuf, String)> {
    match download(newer, folder, &apk_name(&newer.version), get, progress) {
        Ok(apk) => {
            std::fs::write(folder.join(KEPT), serde_json::to_vec(newer)?)?;
            Ok((apk, newer.version.clone()))
        }
        Err(e) => match kept(VERSION, folder) {
            Some(older) if numbers(&older.version) < numbers(&newer.version) => {
                eprintln!("update: {e:#}; installing Telly {}, which is here", older.version);
                Ok((folder.join(apk_name(&older.version)), older.version))
            }
            _ => Err(e),
        },
    }
}

fn apk_name(version: &str) -> String {
    crate::util::safe_file_name(&format!("Telly_{version}.apk"))
}

/// The release whose APK is in `folder`, whole, when it's later than `current`.
fn kept(current: &str, folder: &Path) -> Option<Newer> {
    let newer: Newer = serde_json::from_slice(&std::fs::read(folder.join(KEPT)).ok()?).ok()?;
    let later = numbers(&newer.version)? > numbers(current)?;
    (later && check(&folder.join(apk_name(&newer.version)), &newer, MAGIC).is_ok()).then_some(newer)
}

/// What's in `folder` as Telly opens: the release whose APK is there to install. An APK that has been installed, or is damaged, goes.
fn opened(current: &str, folder: &Path) -> Option<Newer> {
    let found = kept(current, folder);
    if found.is_none() {
        let _ = std::fs::remove_dir_all(folder);
    }
    found
}

/// How long to leave GitHub alone, by the newer Telly that's known and whether it `answered` last time.
fn wait(newer: Option<&Newer>, answered: bool) -> Duration {
    match newer {
        Some(newer) if newer.installer.is_none() => LOOK_FOR_INSTALLER,
        Some(_) => LOOK_AGAIN,
        None if !answered => LOOK_AGAIN,
        None => LOOK_EVERY,
    }
}

/// Whether `wait` has passed since GitHub was `asked`, by the clock on the wall: a computer or phone asleep counts too.
fn due(now: SystemTime, asked: Option<SystemTime>, wait: Duration) -> bool {
    // A time still to come was noted before the clock was put back.
    asked.is_none_or(|asked| now.duration_since(asked).map_or(true, |since| since >= wait))
}

/// Looks for a newer Telly a minute after it opens, once a day after and more often while one waits, unless Settings says not to.
pub fn start(backend: Arc<Backend>) {
    let looking = move || {
        let folder = folder(&backend);
        let wanted = || backend.db.setting_bool("updates.check", true);
        // An APK the phone has already can be installed without the internet.
        if cfg!(target_os = "android") && wanted() {
            backend.set_newer(opened(VERSION, &folder));
        }
        let (mut asked, mut answered) = (None, true);
        loop {
            // A minute at a time, as sleeping stops while the computer or phone is asleep.
            std::thread::sleep(FIRST_LOOK);
            if !wanted() {
                backend.set_newer(None);
                asked = None;
            } else if due(SystemTime::now(), asked, wait(backend.newer().as_ref(), answered)) {
                asked = Some(SystemTime::now());
                let looked = look(&backend, &folder, || releases(PATIENCE));
                answered = looked.is_ok();
                if let Err(e) = looked {
                    eprintln!("update: {e:#}; asking again in an hour");
                }
            }
        }
    };
    std::thread::Builder::new().name("telly-update".into()).spawn(looking).ok();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Dirs;
    use serde_json::json;

    fn release(tag: &str) -> Value {
        json!({
            "tag_name": tag,
            "draft": false,
            "prerelease": false,
            "html_url": format!("https://github.com/bee-san/telly/releases/tag/{tag}"),
            "assets": [
                { "name": "notes.txt", "browser_download_url": "https://github.com/bee-san/telly/releases/download/x/notes.txt" },
                { "name": "Telly_0.10.3_x64-setup.exe", "size": 48_000_000u64, "browser_download_url": format!("https://github.com/bee-san/telly/releases/download/{tag}/Telly_0.10.3_x64-setup.exe") },
            ],
        })
    }

    /// A release published a moment ago: its installers are still being built.
    fn unbuilt(tag: &str) -> Value {
        let mut release = release(tag);
        release["assets"] = json!([]);
        release
    }

    /// An empty folder of the test's own.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("telly-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// What a release's installer holds in these tests.
    fn bytes(version: &str) -> Vec<u8> {
        [MAGIC, format!(" Telly {version}").as_bytes()].concat()
    }

    /// A release later than any Telly, with its installer as GitHub lists it.
    fn with_installer(version: &str) -> Newer {
        let dir = scratch(&format!("sum-{version}-{:?}", std::thread::current().id()));
        std::fs::write(dir.join("it"), bytes(version)).unwrap();
        let digest = Some(format!("sha256:{}", sha256(&dir.join("it")).unwrap()));
        let _ = std::fs::remove_dir_all(dir);
        let installer = Some(format!("https://github.com/bee-san/telly/releases/download/v{version}/Telly_{version}{INSTALLER}"));
        Newer { version: version.into(), page: String::new(), installer, size: Some(bytes(version).len() as u64), digest }
    }

    /// GitHub sending the installer an address names.
    fn sends(url: &str) -> Result<Coming> {
        let version = url.split('/').nth(7).unwrap().trim_start_matches('v');
        Ok((Box::new(std::io::Cursor::new(bytes(version))), None))
    }

    fn offline(_: &str) -> Result<Coming> {
        Err(anyhow!("GitHub isn’t reachable"))
    }

    fn files(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder).unwrap().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_later_release_is_newer_and_the_same_or_an_earlier_one_isn_t() {
        let found = newer("0.10.2", &release("v0.10.3"), "-setup.exe").unwrap();
        assert_eq!(found.version, "0.10.3");
        assert_eq!(found.page, "https://github.com/bee-san/telly/releases/tag/v0.10.3");
        assert_eq!(found.installer.as_deref(), Some("https://github.com/bee-san/telly/releases/download/v0.10.3/Telly_0.10.3_x64-setup.exe"));
        assert_eq!(found.size, Some(48_000_000));
        assert_eq!(newer("0.10.3", &release("v0.10.3"), "-setup.exe"), None);
        assert_eq!(newer("0.11.0", &release("v0.10.3"), "-setup.exe"), None);
        // By its numbers, not its letters: 0.10 is after 0.9.
        assert!(newer("0.9.1", &release("v0.10.0"), "-setup.exe").is_some());
        assert_eq!(newer("0.10.0", &release("v0.9.1"), "-setup.exe"), None);
    }

    #[test]
    fn a_draft_a_pre_release_or_a_page_elsewhere_isn_t_offered() {
        let mut draft = release("v0.11.0");
        draft["draft"] = json!(true);
        assert_eq!(newer("0.10.2", &draft, "-setup.exe"), None);
        let mut early = release("v0.11.0");
        early["prerelease"] = json!(true);
        assert_eq!(newer("0.10.2", &early, "-setup.exe"), None);
        assert_eq!(newer("0.10.2", &release("v0.11.0-beta"), "-setup.exe"), None);
        let mut elsewhere = release("v0.11.0");
        elsewhere["html_url"] = json!("https://example.com/telly");
        assert_eq!(newer("0.10.2", &elsewhere, "-setup.exe"), None);
        // A release whose installer isn't built yet still has its page.
        assert_eq!(newer("0.10.2", &unbuilt("v0.11.0"), "-setup.exe").map(|n| n.installer), Some(None));
    }

    #[test]
    fn the_phone_takes_the_release_s_apk() {
        let mut with_apk = release("v0.11.0");
        with_apk["assets"].as_array_mut().unwrap().push(json!({ "name": "Telly_0.11.0_android.apk", "size": 90_000_000u64, "digest": "sha256:abc", "browser_download_url": "https://github.com/bee-san/telly/releases/download/v0.11.0/Telly_0.11.0_android.apk" }));
        let phone = newer("0.10.2", &with_apk, ".apk").unwrap();
        assert_eq!(phone.installer.as_deref(), Some("https://github.com/bee-san/telly/releases/download/v0.11.0/Telly_0.11.0_android.apk"));
        assert_eq!((phone.size, phone.digest.as_deref()), (Some(90_000_000), Some("sha256:abc")));
        // A release with only the PC's installer has none for the phone yet.
        assert_eq!(newer("0.10.2", &release("v0.11.0"), ".apk").map(|n| n.installer), Some(None));
    }

    #[test]
    fn a_telly_many_versions_behind_goes_to_the_newest_at_once() {
        let version = |current: &str, releases: Value| newest(current, &releases, "-setup.exe").unwrap().map(|n| (n.version, n.installer.is_some()));
        let some = |version: &str, built: bool| Some((version.to_string(), built));
        assert_eq!(version("0.9.8", json!([release("v0.10.1"), release("v0.10.0"), release("v0.9.9"), release("v0.9.8")])), some("0.10.1", true));
        // GitHub's list is by date: an older one published late doesn't go first, and 0.10.10 is after 0.10.9.
        assert_eq!(version("0.10.2", json!([release("v0.9.9"), release("v0.10.9"), release("v0.10.10"), release("v0.10.3")])), some("0.10.10", true));
        // One whose installers are still being built waits, and one before it is offered, when there is one.
        assert_eq!(version("0.10.1", json!([unbuilt("v0.10.4"), release("v0.10.3"), release("v0.10.2")])), some("0.10.3", true));
        assert_eq!(version("0.10.3", json!([unbuilt("v0.10.5"), unbuilt("v0.10.4"), release("v0.10.3")])), some("0.10.5", false));
        assert_eq!(version("0.10.4", json!([release("v0.10.4"), release("v0.10.3")])), None);
        assert_eq!(version("0.10.4", json!([])), None);
        // What isn't a list of releases isn't "nothing newer".
        assert!(newest("0.10.4", &json!({ "message": "API rate limit exceeded" }), "-setup.exe").is_err());
    }

    #[test]
    fn install_takes_the_newest_there_is_now_or_the_one_known_when_github_doesn_t_answer() {
        let dir = scratch("update-look");
        let backend = Backend::open(Dirs { local: dir.clone(), roaming: dir.clone() }).unwrap();
        let folder = dir.join("update");
        let known = || backend.newer().map(|n| n.version);
        look(&backend, &folder, || Ok(json!([release("v900.0.1")]))).unwrap();
        assert_eq!(known().as_deref(), Some("900.0.1"));
        // Install, hours later: two more are out.
        look(&backend, &folder, || Ok(json!([release("v900.0.3"), release("v900.0.2"), release("v900.0.1")]))).unwrap();
        assert_eq!(known().as_deref(), Some("900.0.3"));
        // Offline, or GitHub has had enough questions: the one known stays.
        assert!(look(&backend, &folder, || Err(anyhow!("GitHub isn’t reachable"))).is_err());
        assert!(look(&backend, &folder, || Ok(json!({ "message": "API rate limit exceeded" }))).is_err());
        assert_eq!(known().as_deref(), Some("900.0.3"));
        // Installed (nothing is newer): what was downloaded goes.
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Telly_0.0.1_x64-setup.exe"), b"MZ").unwrap();
        look(&backend, &folder, || Ok(json!([release("v0.0.1")]))).unwrap();
        assert!(known().is_none() && !folder.exists());
        drop(backend);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn github_is_asked_once_a_day_and_more_often_while_a_newer_telly_waits() {
        let there = with_installer("900.1.0");
        let being_built = Newer { installer: None, ..there.clone() };
        assert_eq!(wait(None, true), LOOK_EVERY);
        assert_eq!(wait(Some(&there), true), LOOK_AGAIN);
        assert_eq!(wait(Some(&being_built), true), LOOK_FOR_INSTALLER);
        assert_eq!(wait(None, false), LOOK_AGAIN);
        // Well within the 60 questions an hour GitHub answers.
        assert!(LOOK_FOR_INSTALLER.as_secs() >= 600);

        let now = SystemTime::now();
        assert!(due(now, None, LOOK_EVERY));
        assert!(!due(now, Some(now - Duration::from_secs(3599)), LOOK_AGAIN));
        assert!(due(now, Some(now - LOOK_AGAIN), LOOK_AGAIN));
        // A clock put back doesn't stop the asking.
        assert!(due(now, Some(now + LOOK_EVERY), LOOK_EVERY));
    }

    #[test]
    fn a_newer_installer_takes_the_older_one_s_place_once_it_is_whole() {
        let folder = scratch("update-replaced");
        let (older, newer) = (with_installer("900.2.1"), with_installer("900.2.3"));
        let first = download(&older, &folder, "older.exe", sends, |_| {}).unwrap();
        assert_eq!(std::fs::read(&first).unwrap(), bytes("900.2.1"));
        // There already: nothing is downloaded again.
        assert_eq!(download(&older, &folder, "older.exe", offline, |_| {}).unwrap(), first);
        // Offline, cut short or not what GitHub lists: the older one stays, and nothing else.
        assert!(download(&newer, &folder, "newer.exe", offline, |_| {}).is_err());
        assert!(download(&newer, &folder, "newer.exe", |_| Ok((Box::new(std::io::Cursor::new(b"MZ")), None)), |_| {}).is_err());
        let other = download(&newer, &folder, "newer.exe", |_| Ok((Box::new(std::io::Cursor::new(bytes("900.2.4"))), None)), |_| {});
        assert!(other.unwrap_err().to_string().contains("isn’t the installer GitHub lists"));
        assert_eq!(files(&folder), ["older.exe"]);
        let second = download(&newer, &folder, "newer.exe", sends, |_| {}).unwrap();
        assert_eq!(std::fs::read(&second).unwrap(), bytes("900.2.3"));
        assert_eq!(files(&folder), ["newer.exe"]);
        // Damaged since, it's downloaded again.
        std::fs::write(&second, bytes("900.2.4")).unwrap();
        download(&newer, &folder, "newer.exe", sends, |_| {}).unwrap();
        assert_eq!(std::fs::read(&second).unwrap(), bytes("900.2.3"));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn the_phone_keeps_its_apk_until_it_is_installed() {
        let folder = scratch("update-kept");
        let (older, newer) = (with_installer("900.3.1"), with_installer("900.3.3"));
        assert_eq!(kept("0.18.2", &folder), None);
        let got = |newer: &Newer, get: fn(&str) -> Result<Coming>| download_or_kept(newer, &folder, get, |_| {}).map(|(apk, version)| (std::fs::read(apk).unwrap(), version));
        assert_eq!(got(&older, sends).unwrap(), (bytes("900.3.1"), "900.3.1".to_string()));
        // Telly opened again with no internet still offers it, and Install takes it from here.
        assert_eq!(kept("0.18.2", &folder), Some(older.clone()));
        assert_eq!(got(&older, offline).unwrap().1, "900.3.1");
        // The newer one doesn't come: the one that's here will do. Once it does, it's the only one.
        assert_eq!(got(&newer, offline).unwrap(), (bytes("900.3.1"), "900.3.1".to_string()));
        assert_eq!(got(&newer, sends).unwrap(), (bytes("900.3.3"), "900.3.3".to_string()));
        assert_eq!(files(&folder), ["Telly_900.3.3.apk", KEPT]);
        // One GitHub has taken back since isn't installed in place of an earlier one.
        assert!(got(&older, offline).is_err());
        // Damaged, or installed: it isn't offered, and goes as Telly opens.
        assert_eq!(opened("0.18.2", &folder), Some(newer.clone()));
        std::fs::write(folder.join("Telly_900.3.3.apk"), bytes("900.3.4")).unwrap();
        assert_eq!(kept("0.18.2", &folder), None);
        std::fs::write(folder.join("Telly_900.3.3.apk"), bytes("900.3.3")).unwrap();
        assert_eq!(opened("900.3.3", &folder), None);
        assert!(!folder.exists());
    }

    #[test]
    fn only_a_whole_installer_from_telly_s_releases_is_run() {
        let dir = scratch("update-whole");
        let file = dir.join("setup.part");
        let listed = |size: Option<u64>| Newer { version: "9.9.9".into(), page: String::new(), installer: None, size, digest: None };
        // The size GitHub lists, and a Windows program.
        std::fs::write(&file, b"MZ\x90\x00 the rest").unwrap();
        assert!(check(&file, &listed(Some(13)), b"MZ").is_ok() && check(&file, &listed(None), b"MZ").is_ok());
        // Cut short, or a page saying it can't be found.
        assert!(check(&file, &listed(Some(48_000_000)), b"MZ").unwrap_err().to_string().contains("didn’t download whole"));
        std::fs::write(&file, b"<html>Not Found</html>").unwrap();
        assert!(check(&file, &listed(None), b"MZ").unwrap_err().to_string().contains("isn’t an installer"));
        // An installer anywhere but the project's releases is never fetched.
        let elsewhere = Newer { installer: Some("https://example.com/Telly_9.9.9_x64-setup.exe".into()), ..listed(None) };
        assert!(download(&elsewhere, &dir.join("to"), "setup.exe", sends, |_| {}).unwrap_err().to_string().contains("isn’t on Telly’s releases page"));
        assert!(download(&listed(None), &dir.join("to"), "setup.exe", sends, |_| {}).unwrap_err().to_string().contains("isn’t built yet"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
