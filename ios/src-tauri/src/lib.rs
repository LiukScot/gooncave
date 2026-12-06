use gooncave_core::{
    db::Database,
    eprintln,
    http::{AssetLoader, Frontend, Server},
};
use include_dir::{include_dir, Dir};
use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tauri::{
    webview::PageLoadEvent, AppHandle, Manager, RunEvent, Url, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};
use tauri_plugin_opener::OpenerExt;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{oneshot, watch},
    task::JoinHandle,
};

#[cfg(target_os = "ios")]
mod background;
#[cfg(target_os = "ios")]
mod browser;
mod lock;
#[cfg(target_os = "ios")]
mod media;
#[cfg(target_os = "ios")]
mod motion;
mod photos;
mod share;
#[cfg(target_os = "ios")]
mod tagger;
#[cfg(target_os = "ios")]
mod transfers;

const WINDOW: &str = "main";
const PROBE_TIMEOUT: Duration = Duration::from_secs(1);
/// How long a page back from the background has to answer before it is loaded again.
#[cfg(mobile)]
const WINDOW_ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the library's page may take to load before a return from the background treats the
/// load as failed. An opening takes a few seconds.
const PAGE_LOAD_LIMIT: Duration = Duration::from_secs(20);
/// Where Tauri serves the bundled `ios/ui` pages on Apple platforms.
const BUNDLED_PAGES: &str = "tauri://localhost/";
static FRONTEND: Dir = include_dir!("$CARGO_MANIFEST_DIR/../../frontend/dist");

fn frontend_asset(path: &str) -> Option<(Vec<u8>, String)> {
    let path = if path == "/" || path == "/app" || path.starts_with("/app/") {
        "index.html"
    } else {
        path.trim_start_matches('/')
    };
    let file = FRONTEND.get_file(path)?;
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    Some((file.contents().to_vec(), mime.to_string()))
}

/// The bundled page that says why the library did not open; it reads `reason` from its query.
fn error_page(reason: &str) -> Url {
    Url::parse_with_params(BUNDLED_PAGES, [("reason", reason)])
        .expect("BUNDLED_PAGES is a valid URL")
}

/// Whether the server answers a request. A connection alone proves nothing: the kernel accepts
/// it into the backlog of a listening socket whose accept loop iOS froze while suspended.
async fn answers(address: SocketAddr) -> bool {
    let Ok(mut stream) = TcpStream::connect(address).await else {
        return false;
    };
    if stream
        .write_all(b"GET /health HTTP/1.0\r\n\r\n")
        .await
        .is_err()
    {
        return false;
    }
    let mut first = [0u8; 1];
    matches!(stream.read(&mut first).await, Ok(1))
}

/// What the window shows, as the check on each return from the background needs it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Page {
    /// A bundled page: the opening page, or the one that says why the library did not open.
    Bundled,
    /// The library's page, loading since then.
    Loading(Instant),
    Loaded,
}

/// What a return from the background does with the window.
#[derive(Debug, PartialEq)]
#[cfg_attr(not(mobile), allow(dead_code))]
enum Check {
    Leave,
    /// Ask the page whether the library is drawn.
    Ask,
    /// A load that never finished: a load that failed, for example while the server was down,
    /// leaves the window black and sends no event.
    Reload,
}

#[cfg_attr(not(mobile), allow(dead_code))]
fn check_for(page: Page, now: Instant) -> Check {
    match page {
        Page::Bundled => Check::Leave,
        Page::Loading(since) if now.duration_since(since) < PAGE_LOAD_LIMIT => Check::Leave,
        Page::Loading(_) => Check::Reload,
        Page::Loaded => Check::Ask,
    }
}

/// The server answering on the saved loopback port, and what stops it.
struct Serving {
    address: SocketAddr,
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

/// The core for the app's lifetime. The database stays open; only the server restarts.
struct Core {
    runtime: tokio::runtime::Runtime,
    data: PathBuf,
    /// `Library/Caches` on iOS: what the core keeps of the sites (`Database::open_with_cache`).
    cache: PathBuf,
    database: Mutex<Option<Database>>,
    serving: Mutex<Option<Serving>>,
    /// The library's address. The saved port keeps it the same across restarts.
    origin: OnceLock<String>,
    page: watch::Sender<Page>,
    /// Held while the server is checked and started again, so a page loaded after it finds it.
    reviving: tokio::sync::Mutex<()>,
    /// Held while shared files are added, so two openings of the app do not add them twice.
    #[cfg(target_os = "ios")]
    sharing: tokio::sync::Mutex<()>,
}

impl Core {
    /// Opens the library if needed and serves it. Returns the origin to load.
    fn start(&self) -> Result<String, String> {
        let mut database = self.database.lock().unwrap_or_else(|p| p.into_inner());
        if database.is_none() {
            let library = self.data.join("library");
            // iOS may empty the cache folder when space runs low and keeps it out of backups.
            *database = Some(
                Database::open_with_cache(&self.data, &library, &self.cache)
                    .map_err(|e| e.to_string())?,
            );
        }
        let database = database.clone().expect("opened above");
        #[cfg(target_os = "ios")]
        background::attach(&database);
        #[cfg(target_os = "ios")]
        transfers::attach(&database);
        let assets: AssetLoader = Arc::new(frontend_asset);
        let server = self
            .runtime
            .block_on(Server::bind(database, 0, Frontend::Embedded(assets)))
            .map_err(|e| e.to_string())?;
        let origin = server.origin.clone();
        let address = server.listener.local_addr().map_err(|e| e.to_string())?;
        let (shutdown, receiver) = oneshot::channel();
        let task = self.runtime.spawn(async move {
            if let Err(error) = server.serve(receiver).await {
                eprintln!("Local core stopped: {error}");
            }
        });
        let _ = self.origin.set(origin.clone());
        *self.serving.lock().unwrap_or_else(|p| p.into_inner()) = Some(Serving {
            address,
            shutdown,
            task,
        });
        Ok(origin)
    }

    /// iOS may take back a listening socket while the app is suspended (Apple TN2277).
    /// When the server no longer answers, start it again on the same port, or show why not.
    /// Returns whether the library is served.
    async fn serve_again(self: Arc<Self>, app: AppHandle) -> bool {
        let _reviving = self.reviving.lock().await;
        let address = (self.serving.lock().unwrap_or_else(|p| p.into_inner()))
            .as_ref()
            .map(|serving| serving.address);
        let Some(address) = address else { return false };
        if tokio::time::timeout(PROBE_TIMEOUT, answers(address))
            .await
            .is_ok_and(|answered| answered)
        {
            return true;
        }
        let asked = Instant::now();
        let stale = self
            .serving
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        let Some(stale) = stale else { return false };
        // A graceful stop waits for open connections, and the web view's frozen ones can
        // keep it waiting for seconds. The old server is dead; drop it and bind again.
        stale.task.abort();
        let _ = stale.task.await;
        let core = self.clone();
        let restarted = match tokio::task::spawn_blocking(move || core.start()).await {
            Ok(restarted) => restarted,
            Err(error) => Err(error.to_string()),
        };
        match restarted {
            Ok(_) => {
                eprintln!(
                    "[developer] Back from the background: the library's server did not answer, so it was started again in {} ms.",
                    asked.elapsed().as_millis()
                );
                true
            }
            Err(reason) => {
                eprintln!("Cannot restart the local core: {reason}");
                if let Some(window) = app.get_webview_window(WINDOW) {
                    if let Err(error) = window.navigate(error_page(&reason)) {
                        eprintln!("Cannot show why the library did not open: {error}");
                    }
                }
                false
            }
        }
    }

    /// Loads the window again once the library is served: a load sent while iOS still held the
    /// server's socket failed and left the window black.
    #[cfg(mobile)]
    async fn load_again(self: Arc<Self>, app: AppHandle) {
        if !self.clone().serve_again(app.clone()).await {
            return;
        }
        let Some(window) = app.get_webview_window(WINDOW) else {
            return;
        };
        let asked = Instant::now();
        self.page.send_replace(Page::Loading(asked));
        let mut page = self.page.subscribe();
        if let Err(error) = window.reload() {
            return eprintln!("[developer] Cannot load the window again: {error}");
        }
        let finished = page.wait_for(|page| *page == Page::Loaded);
        let finished = tokio::time::timeout(PAGE_LOAD_LIMIT, finished)
            .await
            .is_ok_and(|seen| seen.is_ok());
        if finished {
            eprintln!(
                "[developer] The window loaded again in {} ms.",
                asked.elapsed().as_millis()
            );
        } else {
            eprintln!(
                "[developer] The window loaded again did not finish within {} s.",
                PAGE_LOAD_LIMIT.as_secs()
            );
        }
    }

    /// iOS can end the web view's content process in the background, and the window then stays
    /// black. Back in the foreground the page is asked whether the library is drawn; one that does
    /// not answer, or answers from an empty page, is loaded again. A plain `1 + 1` was not enough:
    /// the blank page a new content process starts on answers it too.
    #[cfg(mobile)]
    fn check_window(self: &Arc<Self>, app: &AppHandle) {
        let Some(window) = app.get_webview_window(WINDOW) else {
            return;
        };
        let page = *self.page.borrow();
        match check_for(page, Instant::now()) {
            // The app also comes back to the foreground at launch, while the page loads:
            // reloading it then started the launch over.
            Check::Leave => {
                return eprintln!("[developer] Back from the background while the page still loads, so it is left to load.");
            }
            Check::Reload => {
                eprintln!(
                    "[developer] Back from the background: the page did not finish loading within {} s, so it is loaded again.",
                    PAGE_LOAD_LIMIT.as_secs()
                );
                self.runtime.spawn(self.clone().load_again(app.clone()));
                return;
            }
            Check::Ask => {}
        }
        let asked = Instant::now();
        let (answered, answer) = oneshot::channel();
        let answered = Mutex::new(Some(answered));
        if let Err(error) = window.eval_with_callback(
            "document.querySelector('#root > *') ? 2 : 0",
            move |result| {
                if let Some(answered) = answered.lock().unwrap_or_else(|p| p.into_inner()).take() {
                    let _ = answered.send(result);
                }
            },
        ) {
            eprintln!("[developer] Cannot ask the window whether it answers: {error}");
            return;
        }
        let core = self.clone();
        let app = app.clone();
        self.runtime.spawn(async move {
            match tokio::time::timeout(WINDOW_ANSWER_TIMEOUT, answer).await {
                Ok(Ok(result)) if result.trim() == "2" => eprintln!(
                    "[developer] Back from the background: the window answered in {} ms.",
                    asked.elapsed().as_millis()
                ),
                outcome => {
                    let why = match outcome {
                        Ok(Ok(result)) if result.trim() == "0" => "showed an empty page",
                        Ok(Ok(_)) => "answered with an error",
                        _ => "did not answer",
                    };
                    eprintln!(
                        "[developer] Back from the background: the window {why} within {} s, so it is loaded again.",
                        WINDOW_ANSWER_TIMEOUT.as_secs()
                    );
                    core.load_again(app).await;
                }
            }
        });
    }

    /// Back in the foreground: serves again if iOS took the socket, then adds what was shared.
    fn resumed(self: &Arc<Self>, app: AppHandle) {
        self.runtime.spawn(self.clone().serve_again(app.clone()));
        #[cfg(target_os = "ios")]
        self.import_shared(app);
    }

    /// Adds the files other apps sent through the share sheet.
    #[cfg(target_os = "ios")]
    fn import_shared(self: &Arc<Self>, app: AppHandle) {
        let Some(inbox) = share::inbox() else { return };
        let database = self
            .database
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(database) = database else { return };
        let core = self.clone();
        self.runtime.spawn(async move {
            let Ok(_adding) = core.sharing.try_lock() else {
                return;
            };
            share::import_shared(&database, &inbox, |detail| share::tell(&app, detail)).await;
        });
    }

    fn stop(&self) {
        let serving = self
            .serving
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(serving) = serving {
            let _ = serving.shutdown.send(());
            let _ = self.runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(10), serving.task).await
            });
        }
    }
}

/// Whether a navigation stays on the library's own pages.
fn is_app_url(url: &Url, origin: &str) -> bool {
    url.origin().ascii_serialization() == origin
}

/// Opens the library again from the error page. Off the main thread, like the first opening:
/// it can repair the database, and iOS ends an app whose main thread blocks too long.
#[tauri::command]
async fn retry(window: WebviewWindow, core: tauri::State<'_, Arc<Core>>) -> Result<(), String> {
    let core = core.inner().clone();
    let origin = tauri::async_runtime::spawn_blocking(move || core.start())
        .await
        .map_err(|e| e.to_string())??;
    let origin = Url::parse(&origin).map_err(|e| e.to_string())?;
    window.navigate(origin).map_err(|e| e.to_string())
}

/// One medium, short tap under the finger. Over IPC, not HTTP: the library's own requests fill
/// the web view's connections to the loopback server and a tap would wait behind them.
#[tauri::command]
fn haptic() -> Result<(), String> {
    #[cfg(target_os = "ios")]
    return photos::haptic();
    #[cfg(not(target_os = "ios"))]
    Err("Haptic feedback needs the iPhone app.".into())
}

/// Gives the FurAffinity browser the window's view controller, where its sheets open.
#[cfg(target_os = "ios")]
fn start_browser(window: &WebviewWindow) -> tauri::Result<()> {
    window.with_webview(|platform| {
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            return eprintln!(
                "FurAffinity is unavailable: its browser must start on the main thread."
            );
        };
        // SAFETY: `view_controller` is the window's live UIViewController.
        let root = unsafe {
            objc2::rc::Retained::retain(
                platform
                    .view_controller()
                    .cast::<objc2_ui_kit::UIViewController>(),
            )
        };
        match root {
            Some(root) => browser::start(root, mtm),
            None => eprintln!("FurAffinity is unavailable: the window has no view controller."),
        }
    })
}

/// Lets the page draw at the screen's rate. WebKit keeps pages near 60 fps, so on a 120 Hz
/// iPhone the page's own animations (menus, opening a post, the edge swipe) run at half the rate
/// of its scrolling and of the rest of iOS. Runs before the library page loads.
/// shortcut: a private WebKit preference, checked first so a future iOS only keeps 60 fps; replace
/// it if the app ever goes to the App Store, which rejects private selectors.
#[cfg(target_os = "ios")]
fn unlock_frame_rate(window: &WebviewWindow) -> tauri::Result<()> {
    use objc2::{class, msg_send, runtime::AnyObject, sel};
    use objc2_foundation::NSString;
    const KEY: &str = "PreferPageRenderingUpdatesNear60FPSEnabled";
    window.with_webview(|platform| {
        // SAFETY: `inner` is the window's live WKWebView, and each private selector is called only
        // after its receiver says it answers to it.
        unsafe {
            let web_view = platform.inner().cast::<AnyObject>();
            let configuration: *mut AnyObject = msg_send![web_view, configuration];
            let preferences: *mut AnyObject = msg_send![configuration, preferences];
            let class = class!(WKPreferences);
            let listed: bool = msg_send![class, respondsToSelector: sel!(_features)];
            let settable: bool =
                msg_send![preferences, respondsToSelector: sel!(_setEnabled:forFeature:)];
            if !listed || !settable {
                return;
            }
            let features: *mut AnyObject = msg_send![class, _features];
            let count: usize = msg_send![features, count];
            for index in 0..count {
                let feature: *mut AnyObject = msg_send![features, objectAtIndex: index];
                let key: *mut NSString = msg_send![feature, key];
                if !key.is_null() && (*key).to_string() == KEY {
                    let _: () = msg_send![preferences, _setEnabled: false, forFeature: feature];
                    return;
                }
            }
        }
    })
}

/// How round this iPhone's screen corners are, in points. iOS has no public way to ask.
/// shortcut: a private selector, checked first so a future iOS only loses the match; replace it
/// if the app ever goes to the App Store, which rejects private selectors.
#[cfg(target_os = "ios")]
fn screen_corner_radius() -> Option<f64> {
    use objc2::{class, msg_send, runtime::AnyObject, sel};
    // SAFETY: `mainScreen` returns the live UIScreen, and the selector is called only after the
    // screen says it answers to it.
    unsafe {
        let screen: *mut AnyObject = msg_send![class!(UIScreen), mainScreen];
        let answers: bool = msg_send![screen, respondsToSelector: sel!(_displayCornerRadius)];
        answers.then(|| msg_send![screen, _displayCornerRadius])
    }
}

/// Opens the window on the bundled "opening" page and the library on another thread: opening
/// can repair the database after an update, and iOS ends an app whose launch blocks too long.
fn open_window(app: &tauri::App, core: &Arc<Core>) -> Result<(), Box<dyn std::error::Error>> {
    let opening = Url::parse(&format!("{BUNDLED_PAGES}?opening"))?;
    let opener = app.handle().clone();
    let builder = WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::CustomProtocol(opening))
        .on_navigation(move |url| {
            let app_page = url.scheme() == "tauri"
                || opener
                    .try_state::<Arc<Core>>()
                    .and_then(|core| core.origin.get().map(|origin| is_app_url(url, origin)))
                    .unwrap_or(false);
            if app_page {
                return true;
            }
            // Booru links open in Safari; anything else leaving the app is dropped.
            if matches!(url.scheme(), "https" | "http") {
                if let Err(error) = opener.opener().open_url(url.as_str(), None::<&str>) {
                    eprintln!("Cannot open {url} in Safari: {error}");
                }
            }
            false
        })
        .on_page_load(|window, payload| {
            // Only the library's own page is checked; the bundled pages have no library to check,
            // and must not be reloaded on each return from the background.
            let page = match (payload.url().scheme(), payload.event()) {
                ("http" | "https", PageLoadEvent::Finished) => Page::Loaded,
                ("http" | "https", PageLoadEvent::Started) => Page::Loading(Instant::now()),
                _ => Page::Bundled,
            };
            if let Some(core) = window.try_state::<Arc<Core>>() {
                core.page.send_replace(page);
            }
        });
    #[cfg(target_os = "ios")]
    let builder = match screen_corner_radius() {
        Some(radius) => {
            builder.initialization_script(format!("window.gooncaveScreenCorner = {radius};"))
        }
        None => builder,
    };
    let window = builder.build()?;
    #[cfg(target_os = "ios")]
    {
        start_browser(&window)?;
        unlock_frame_rate(&window)?;
    }
    let core = core.clone();
    #[cfg(target_os = "ios")]
    let app = app.handle().clone();
    std::thread::spawn(move || {
        let page = match core.start() {
            Ok(origin) => Url::parse(&origin).map_err(|e| e.to_string()),
            Err(reason) => Err(reason),
        }
        .unwrap_or_else(|reason| error_page(&reason));
        if let Err(error) = window.navigate(page) {
            eprintln!("Cannot leave the opening page: {error}");
        }
        #[cfg(target_os = "ios")]
        core.import_shared(app);
    });
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // iOS throws if a background task is registered after launch has finished.
    #[cfg(target_os = "ios")]
    background::register();
    let builder = tauri::Builder::default();
    // Without this the window stays black until the next return from the background.
    #[cfg(target_os = "ios")]
    let builder = builder.on_web_content_process_terminate(|webview| {
        eprintln!(
            "[developer] iOS ended the web view's content process, so the page is loaded again."
        );
        let app = webview.app_handle().clone();
        if let Some(core) = app.try_state::<Arc<Core>>() {
            let core = core.inner().clone();
            core.runtime.spawn(core.clone().load_again(app));
        }
    });
    let app = builder
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![retry, haptic, lock::app_lock])
        .setup(|app| {
            #[cfg(target_os = "ios")]
            gooncave_core::decoder::register(Box::new(media::Native));
            let data = app.path().app_data_dir()?;
            // A folder of its own: the cache removes files it does not list, and WebKit keeps
            // its own caches in the same place.
            let cache = app.path().app_cache_dir()?.join("sites");
            // Before the Swift library loads, so a failure to load it reaches Report issue.
            gooncave_core::app_log::start(&data);
            #[cfg(target_os = "ios")]
            photos::start();
            #[cfg(target_os = "ios")]
            tagger::start();
            #[cfg(target_os = "ios")]
            transfers::start();
            let core = Arc::new(Core {
                runtime: tokio::runtime::Runtime::new()?,
                data,
                cache,
                database: Mutex::default(),
                serving: Mutex::default(),
                origin: OnceLock::new(),
                page: watch::Sender::new(Page::Bundled),
                reviving: tokio::sync::Mutex::new(()),
                #[cfg(target_os = "ios")]
                sharing: tokio::sync::Mutex::new(()),
            });
            app.manage(core.clone());
            open_window(app, &core)
        })
        .build(tauri::generate_context!())
        .expect("GoonCave could not start its window");
    app.run(|app, event| {
        let Some(core) = app.try_state::<Arc<Core>>() else {
            return;
        };
        match event {
            RunEvent::Resumed => core.resumed(app.clone()),
            // `RunEvent::Resumed` starts an event-loop poll. The return to the foreground
            // arrives as the window's own `Resumed`, which exists on mobile only.
            #[cfg(mobile)]
            RunEvent::WindowEvent {
                event: tauri::WindowEvent::Resumed,
                ..
            } => {
                core.resumed(app.clone());
                // Only here: `RunEvent::Resumed` also comes at launch, while the page loads.
                core.check_window(app);
            }
            RunEvent::Exit => core.stop(),
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_return_from_the_background_reloads_a_page_that_never_finished_loading() {
        let now = Instant::now();
        assert_eq!(check_for(Page::Bundled, now), Check::Leave);
        assert_eq!(check_for(Page::Loading(now), now), Check::Leave);
        let stuck = now - PAGE_LOAD_LIMIT;
        assert_eq!(check_for(Page::Loading(stuck), now), Check::Reload);
        assert_eq!(check_for(Page::Loaded, now), Check::Ask);
    }

    #[test]
    fn only_the_app_origin_stays_inside_the_window() {
        let origin = "http://127.0.0.1:3976";
        let inside = |raw: &str| is_app_url(&raw.parse().unwrap(), origin);
        assert!(inside("http://127.0.0.1:3976/app/gallery"));
        assert!(!inside("http://127.0.0.1:39761/"));
        assert!(!inside("http://127.0.0.1:3976@evil.test/"));
        assert!(!inside("https://e621.net/posts/1"));
    }

    #[test]
    fn app_routes_serve_the_index_and_assets_keep_their_type() {
        assert_eq!(frontend_asset("/app/gallery").unwrap().1, "text/html");
        assert_eq!(frontend_asset("/missing.js"), None);
    }

    #[test]
    fn the_error_page_carries_the_reason() {
        let page = error_page("disk full & locked");
        assert_eq!(page.scheme(), "tauri");
        let reason = page
            .query_pairs()
            .find(|(key, _)| key == "reason")
            .unwrap()
            .1;
        assert_eq!(reason, "disk full & locked");
    }
}
