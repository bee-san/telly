//! Telly's Tauri app: the window, the `media://` protocol the player and the
//! library load from, and Hachidori. Everything else the UI asks for goes
//! through `call`, into backend.rs, which the development server shares.

// Much of the PC's work never runs on the phone (phone.rs says what does).
#![cfg_attr(target_os = "android", allow(dead_code))]

pub mod anilist;
pub mod anilist_list;
pub mod aniskip;
pub mod anki;
pub mod ask;
pub mod backend;
pub mod backup;
pub mod cards;
pub mod claude;
pub mod clip;
pub mod covers;
pub mod db;
pub mod drives;
pub mod follow;
pub mod games;
mod hachidori;
pub mod jimaku;
pub mod heard;
pub mod jobs;
pub mod kanaria;
pub mod known;
pub mod library;
pub mod lookups;
pub mod log;
pub mod matching;
pub mod media;
pub mod michi;
pub mod mining;
pub mod names;
pub mod nyaa;
pub mod openrouter;
pub mod opus;
pub mod own_hachidori;
pub mod parts;
pub mod phone;
pub mod premine;
pub mod recommend;
pub mod relay;
pub mod relink;
pub mod scan;
pub mod search;
pub mod series;
pub mod stats;
pub mod subs;
pub mod sync;
pub mod tmdb;
pub mod tools;
pub mod torrents;
pub mod update;
pub mod util;

use backend::{Backend, Dirs};
use hachidori::HostStatus;
use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{http, AppHandle, Emitter, Manager, State, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent};

struct HachidoriState {
    hachidori: hachidori::Hachidori,
    /// What the engine host page last reported.
    status: Mutex<Option<HostStatus>>,
    /// Counts hachidori_start calls, so a start's timeout can tell whether it is still the latest.
    starts: AtomicU64,
}

/// How long the host page has to report before Settings says something went wrong.
const HOST_TIMEOUT: Duration = Duration::from_secs(20);
/// Setting: link Telly's Hachidori to the one in your browser (off: it has
/// your dictionaries and Anki setup itself; see own_hachidori.rs).
const LINK_SETTING: &str = "hachidori.link";
/// Setting: run the built-in relay (when Anki isn't running).
const RELAY_SETTING: &str = "hachidori.relay";
const HOST_WINDOW: &str = "hachidori-host";
const SETTINGS_WINDOW: &str = "hachidori-settings";

struct RelayStatus(Arc<Mutex<relay::RelayState>>);

#[tauri::command]
fn relay_status(status: State<'_, RelayStatus>) -> relay::RelayState {
    status.0.lock().map(|s| s.clone()).unwrap_or(relay::RelayState::Off)
}

/// Answers the UI's requests (see backend.rs), off the main thread, since some
/// (scanning a folder, AniList) take a while.
#[tauri::command]
async fn call(backend: State<'_, Arc<Backend>>, cmd: String, args: Value) -> Result<Value, String> {
    let backend = backend.inner().clone();
    tauri::async_runtime::spawn_blocking(move || backend.call(&cmd, args).map_err(|e| format!("{e:#}")))
        .await
        .map_err(|e| e.to_string())?
}

/// Starts Telly again, once Restore has unpacked a backup: it takes the
/// library's place as Telly starts (backup.rs). Synchronous, so it runs on the
/// main thread, where restarting needs no round through the event loop.
#[tauri::command]
fn restart(app: AppHandle) {
    app.restart();
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HachidoriInfo {
    /// False where Chrome extensions cannot load (anywhere but WebView2).
    supported: bool,
    prepared: bool,
    id: Option<String>,
    version: Option<String>,
    link: bool,
    status: Option<HostStatus>,
}

fn link_wanted(backend: &Backend) -> bool {
    backend.db.setting_bool(LINK_SETTING, false)
}

#[tauri::command]
fn hachidori_info(backend: State<'_, Arc<Backend>>, state: State<'_, HachidoriState>) -> HachidoriInfo {
    let p = state.hachidori.prepared.as_ref();
    HachidoriInfo {
        supported: cfg!(windows),
        prepared: p.is_some(),
        id: p.map(|p| p.id.clone()),
        version: p.map(|p| p.version.clone()),
        link: link_wanted(&backend),
        status: state.status.lock().ok().and_then(|s| s.clone()),
    }
}

fn set_host_status(app: &AppHandle, status: HostStatus) {
    let state = app.state::<HachidoriState>();
    if let Ok(mut current) = state.status.lock() {
        if current.as_ref() == Some(&status) {
            return;
        }
        *current = Some(status.clone());
    }
    let _ = app.emit_to("main", "hachidori-status", status);
}

/// WebView2's browser arguments, for every window (WebView2 refuses windows that
/// share a data folder but not their arguments): Tauri's own, and AudioVideoTracks,
/// which gives the player a rip's audio tracks to choose from (a rip that plays
/// as it is keeps all of them). Passing any makes WebView2 ignore
/// WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS, so that's added here
/// (`--remote-debugging-port=9222` lets DevTools drive the app).
fn browser_args() -> String {
    let extra = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").unwrap_or_default();
    format!("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required --enable-blink-features=AudioVideoTracks {extra}")
}

/// Opens (or reloads) the hidden window that keeps Hachidori's engine running
/// and linked. The UI calls this once the main page has loaded, and again when
/// the link setting changes.
///
/// Async, like every command that builds a window: a synchronous command runs
/// on the main thread, where building a WebView2 window deadlocks (wry#583).
#[tauri::command]
async fn hachidori_start(app: AppHandle, backend: State<'_, Arc<Backend>>, state: State<'_, HachidoriState>) -> Result<bool, String> {
    let Some(prepared) = &state.hachidori.prepared else {
        return Ok(false);
    };
    let page = format!("telly/host.html?link={}", if link_wanted(&backend) { 1 } else { 0 });
    let url = hachidori::page_url(prepared, &page).parse::<Url>().map_err(|e| e.to_string())?;
    set_host_status(&app, HostStatus { state: "starting".into(), detail: String::new(), host: String::new() });
    let start = state.starts.fetch_add(1, Ordering::SeqCst) + 1;
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(HOST_TIMEOUT);
        let state = handle.state::<HachidoriState>();
        let still_starting = state.starts.load(Ordering::SeqCst) == start
            && state.status.lock().is_ok_and(|s| s.as_ref().is_some_and(|s| s.state == "starting"));
        if still_starting {
            set_host_status(
                &handle,
                HostStatus {
                    state: "error".into(),
                    detail: "Hachidori’s engine page never opened. Try Restart Hachidori, or restart Telly.".into(),
                    host: String::new(),
                },
            );
        }
    });
    if let Some(window) = app.get_webview_window(HOST_WINDOW) {
        window.navigate(url).map_err(|e| e.to_string())?;
        return Ok(true);
    }
    #[cfg(mobile)]
    return Err(format!("Hachidori needs WebView2, so it can't open {url} here"));
    #[cfg(desktop)]
    WebviewWindowBuilder::new(&app, HOST_WINDOW, WebviewUrl::External(url))
        .title("Hachidori engine")
        .visible(false)
        .skip_taskbar(true)
        .browser_extensions_enabled(true)
        .additional_browser_args(&browser_args())
        .on_document_title_changed(|window, title| {
            if let Some(status) = HostStatus::from_title(&title) {
                set_host_status(window.app_handle(), status);
            }
        })
        .build()
        .map_err(|e| e.to_string())?;
    #[cfg(desktop)]
    Ok(true)
}

/// Hachidori's own settings page, in a normal window.
#[tauri::command]
async fn open_hachidori_settings(app: AppHandle, state: State<'_, HachidoriState>) -> Result<(), String> {
    let Some(prepared) = &state.hachidori.prepared else {
        return Err(if cfg!(windows) {
            "Hachidori is not set up yet. Run `npm run prepare:hachidori`, then restart Telly.".into()
        } else {
            "Hachidori needs WebView2, so it only runs on Windows.".into()
        });
    };
    if let Some(window) = app.get_webview_window(SETTINGS_WINDOW) {
        window.set_focus().map_err(|e| e.to_string())?;
        return Ok(());
    }
    let url = hachidori::page_url(prepared, "settings.html").parse::<Url>().map_err(|e| e.to_string())?;
    WebviewWindowBuilder::new(&app, SETTINGS_WINDOW, WebviewUrl::External(url))
        .title("Hachidori settings — Telly")
        .inner_size(1100.0, 820.0)
        .browser_extensions_enabled(true)
        .additional_browser_args(&browser_args())
        .build()
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Answers a `media://` request: an episode, a cover or a clip (see Backend::serve).
fn serve_media(backend: &Backend, path: &str, range: Option<&str>) -> http::Response<Vec<u8>> {
    let response = http::Response::builder()
        .header("Access-Control-Allow-Origin", "*")
        .header("Access-Control-Expose-Headers", "Content-Range, Accept-Ranges");
    let built = match backend.serve(path, range) {
        Ok(served) => {
            let response = response.header(http::header::CONTENT_TYPE, served.mime).header("Accept-Ranges", "bytes");
            match served.range {
                Some((start, end, total)) => response
                    .status(http::StatusCode::PARTIAL_CONTENT)
                    .header("Content-Range", format!("bytes {start}-{end}/{total}"))
                    .body(served.bytes),
                None => response.body(served.bytes),
            }
        }
        Err(e) => response
            .status(http::StatusCode::NOT_FOUND)
            .header(http::header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(format!("{e:#}").into_bytes()),
    };
    built.expect("valid response")
}

/// Answers a `media://` POST (Backend::receive).
fn receive_media(backend: &Backend, path: &str, body: &[u8]) -> http::Response<Vec<u8>> {
    let response = http::Response::builder().header("Access-Control-Allow-Origin", "*");
    let built = match backend.receive(path, body) {
        Ok(()) => response.header(http::header::CONTENT_TYPE, "application/json").body(b"{}".to_vec()),
        Err(e) => response
            .status(http::StatusCode::BAD_REQUEST)
            .header(http::header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(format!("{e:#}").into_bytes()),
    };
    built.expect("valid response")
}

/// Telly's data folders: %LOCALAPPDATA%\Telly and %APPDATA%\Telly, or
/// TELLY_DATA_DIR for both (development and tests).
fn data_dirs(app: &tauri::App) -> Result<Dirs, Box<dyn std::error::Error>> {
    if let Some(dir) = std::env::var_os("TELLY_DATA_DIR") {
        let dir = PathBuf::from(dir);
        return Ok(Dirs { local: dir.clone(), roaming: dir });
    }
    Ok(Dirs { local: app.path().local_data_dir()?.join("Telly"), roaming: app.path().data_dir()?.join("Telly") })
}

/// Says in a message box why Telly can't open.
#[cfg(windows)]
fn say_why_not(why: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, title) = (wide(why), wide("Telly can’t open your library"));
    // SAFETY: both are NUL-terminated UTF-16 strings that outlive the call, and the box has no owner window.
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

/// Elsewhere than Windows (where Telly is only developed), it's said where Telly was started from.
#[cfg(not(windows))]
fn say_why_not(why: &str) {
    eprintln!("Telly can’t open your library: {why}");
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    // Android keeps one Telly by itself.
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    }));
    // What Telly's pages ask of Android itself (TellyPlugin.kt): the player's whole screen, cards in AnkiDroid.
    #[cfg(mobile)]
    let builder = builder.plugin(
        tauri::plugin::Builder::<tauri::Wry, ()>::new("telly")
            .setup(|_app, _api| {
                #[cfg(target_os = "android")]
                _api.register_android_plugin("com.telly.player", "TellyPlugin")?;
                Ok(())
            })
            .build(),
    );
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        // Answered off the main thread: a video range is a disk read.
        .register_asynchronous_uri_scheme_protocol("media", |ctx, request, responder| {
            let backend = ctx.app_handle().state::<Arc<Backend>>().inner().clone();
            let path = request.uri().path().to_string();
            let query = request.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
            let range = request.headers().get(http::header::RANGE).and_then(|v| v.to_str().ok()).map(str::to_string);
            // Hachidori's engine page posts its answers to premining's questions.
            if request.method() == http::Method::POST {
                let body = request.body().clone();
                tauri::async_runtime::spawn_blocking(move || responder.respond(receive_media(&backend, &format!("{path}{query}"), &body)));
                return;
            }
            tauri::async_runtime::spawn_blocking(move || responder.respond(serve_media(&backend, &format!("{path}{query}"), range.as_deref())));
        })
        .setup(|app| {
            // A library that can't be opened (a newer Telly's, a disk that can't be written) is said
            // in a box: without a window there's nowhere else to say it, and Telly would just not open.
            let backend = Arc::new(Backend::open(data_dirs(app)?).inspect_err(|e| say_why_not(&format!("{e:#}")))?);
            backend.start();
            // The phone adds cards through AnkiDroid, not AnkiConnect.
            #[cfg(desktop)]
            backend.start_mining();
            let for_relay = backend.clone();
            app.manage(RelayStatus(relay::supervise(move || {
                for_relay.db.setting_bool(RELAY_SETTING, true) && for_relay.db.setting_bool(LINK_SETTING, false)
            })));
            app.manage(backend);

            let hachidori = hachidori::locate(app.handle());
            let main = WebviewWindowBuilder::new(app, "main", WebviewUrl::default());
            // On a phone the window is the whole screen, with no title bar and no extensions.
            #[cfg(desktop)]
            let mut main = main
                .title("Telly")
                .inner_size(1280.0, 820.0)
                // The small player (src/lib/compact.ts) lifts this, and puts it back.
                .min_inner_size(960.0, 600.0)
                .decorations(false)
                .browser_extensions_enabled(cfg!(windows))
                .additional_browser_args(&browser_args());
            #[cfg(desktop)]
            if let Some(dir) = &hachidori.extensions_dir {
                main = main.extensions_path(dir);
            }
            main.build()?;
            app.manage(HachidoriState { hachidori, status: Mutex::new(None), starts: AtomicU64::new(0) });
            Ok(())
        })
        // The hidden Hachidori windows would otherwise keep Telly running after its window closes.
        .on_window_event(|window, event| {
            if window.label() == "main" && matches!(event, WindowEvent::Destroyed) {
                window.app_handle().exit(0);
            }
        })
        .invoke_handler(tauri::generate_handler![call, hachidori_info, hachidori_start, open_hachidori_settings, relay_status, restart])
        .run(tauri::generate_context!())
        .expect("error while running Telly");
}
