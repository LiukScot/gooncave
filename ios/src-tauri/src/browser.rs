//! The WebKit engine the core sends FurAffinity and Rule34 page requests through, so they
//! pass Cloudflare's browser check, and the sheet where the person signs in to them.
//! The requests run on the core's tasks; every UIKit and WebKit call hops to the main thread.
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::BTreeSet,
    future::Future,
    ptr::NonNull,
    rc::Rc,
    sync::Arc,
};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use gooncave_core::browser::{
    cookie_domain, cookie_pairs, media_origin, origin, site, within, Browser, FilePage, Page,
    Pending, Site, CHALLENGED, FETCH, FETCH_FILE, REQUEST_LIMIT, STOPPED, UNREACHABLE, USERNAME,
};
use gooncave_core::eprintln;
use objc2::{
    define_class, extern_class, extern_methods, msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject},
    DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSHTTPCookie, NSHTTPCookieDomain, NSHTTPCookieName,
    NSHTTPCookiePath, NSHTTPCookieSecure, NSHTTPCookieValue, NSHTTPURLResponse, NSString,
    NSURLErrorCancelled, NSURLRequest, NSURL,
};
use objc2_ui_kit::{
    NSDirectionalEdgeInsets, UIAction, UIBarButtonItem, UIBarButtonSystemItem, UIColor, UILabel,
    UILayoutConstraintAxis, UINavigationController, UIRectEdge, UIResponder, UIStackView, UIView,
    UIViewController,
};
use objc2_web_kit::{
    WKContentWorld, WKFrameInfo, WKNavigation, WKNavigationDelegate, WKNavigationResponse,
    WKNavigationResponsePolicy, WKWebViewConfiguration, WKWebsiteDataStore,
};
use tokio::sync::{mpsc, oneshot};

type SignIn = Option<(String, Option<String>)>;

extern_class!(
    // objc2-web-kit declares WKWebView for macOS only; on iOS it is a UIView.
    #[unsafe(super(UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    struct WKWebView;
);

impl WKWebView {
    extern_methods!(
        #[unsafe(method(initWithFrame:configuration:))]
        fn init_with_frame(
            this: Allocated<Self>,
            frame: CGRect,
            configuration: &WKWebViewConfiguration,
        ) -> Retained<Self>;

        #[unsafe(method(setNavigationDelegate:))]
        unsafe fn set_navigation_delegate(
            &self,
            delegate: Option<&ProtocolObject<dyn WKNavigationDelegate>>,
        );

        #[unsafe(method(loadRequest:))]
        fn load_request(&self, request: &NSURLRequest) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(URL))]
        fn url(&self) -> Option<Retained<NSURL>>;

        #[unsafe(method(callAsyncJavaScript:arguments:inFrame:inContentWorld:completionHandler:))]
        fn call_async_javascript(
            &self,
            function_body: &NSString,
            arguments: Option<&NSDictionary<NSString, AnyObject>>,
            frame: Option<&WKFrameInfo>,
            content_world: &WKContentWorld,
            completion_handler: Option<&block2::DynBlock<dyn Fn(*mut AnyObject, *mut NSError)>>,
        );
    );
}

/// What a web view or its sheet reports while the person works in it.
enum Event {
    Loaded,
    Failed,
    Closed,
}

define_class!(
    /// Turns a web view's navigation callbacks and its sheet's Close button into events.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GoonCaveBrowserWatcher"]
    #[ivars = Watching]
    struct Watcher;

    unsafe impl NSObjectProtocol for Watcher {}

    unsafe impl WKNavigationDelegate for Watcher {
        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(
            &self,
            _view: &WKWebView,
            response: &WKNavigationResponse,
            decide: &block2::DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            // SAFETY: WebKit passes a live navigation response.
            if unsafe { response.isForMainFrame() } {
                let http = unsafe { response.response() }
                    .downcast::<NSHTTPURLResponse>()
                    .ok();
                let status = http
                    .as_ref()
                    .and_then(|response| u16::try_from(response.statusCode()).ok());
                self.ivars().status.set(status);
                // Cloudflare's documented mark of its check; the page's title is translated.
                let challenge = http.is_some_and(|response| {
                    response
                        .valueForHTTPHeaderField(&NSString::from_str("cf-mitigated"))
                        .is_some_and(|value| value.to_string() == "challenge")
                });
                self.ivars().challenge.set(challenge);
            }
            // WebKit's own choice when this method is missing: open only what it can show.
            let policy = if unsafe { response.canShowMIMEType() } {
                WKNavigationResponsePolicy::Allow
            } else {
                WKNavigationResponsePolicy::Cancel
            };
            decide.call((policy,));
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, _view: &WKWebView, _navigation: Option<&WKNavigation>) {
            self.send(Event::Loaded);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn failed(&self, _view: &WKWebView, _navigation: Option<&WKNavigation>, error: &NSError) {
            self.report_failure(error);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed_to_start(
            &self,
            _view: &WKWebView,
            _navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            self.report_failure(error);
        }
    }
);

/// Where a web view's events go, and the HTTP status of the last page it opened and whether
/// Cloudflare answered it with its check.
#[derive(Default)]
struct Watching {
    events: RefCell<Option<mpsc::UnboundedSender<Event>>>,
    status: Cell<Option<u16>>,
    challenge: Cell<bool>,
}

impl Watcher {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Watching::default());
        // SAFETY: NSObject's `init` is the designated initializer.
        unsafe { msg_send![super(this), init] }
    }

    fn send(&self, event: Event) {
        if let Some(sender) = self.ivars().events.borrow().as_ref() {
            let _ = sender.send(event);
        }
    }

    /// A navigation that a newer one replaced is not a failure: the newer one reports.
    fn report_failure(&self, error: &NSError) {
        if error.code() != NSURLErrorCancelled {
            self.send(Event::Failed);
        }
    }

    /// Sends the events from now on to the returned receiver only.
    fn watch(&self) -> mpsc::UnboundedReceiver<Event> {
        let (sender, events) = mpsc::unbounded_channel();
        *self.ivars().events.borrow_mut() = Some(sender);
        events
    }
}

/// Lives on the main thread for the app's lifetime.
struct Engine {
    root: Retained<UIViewController>,
    /// Stays on a page of the last site it fetched so its scripts can fetch other pages of it.
    worker: Retained<WKWebView>,
    worker_watcher: Retained<Watcher>,
    sheet: RefCell<Option<Retained<UINavigationController>>>,
    signing_in: RefCell<Option<(Retained<WKWebView>, Retained<Watcher>)>>,
}

thread_local! {
    static ENGINE: OnceCell<Engine> = const { OnceCell::new() };
}

/// Registers the engine with the core. `root` is the app window's view controller.
pub(crate) fn start(root: Retained<UIViewController>, mtm: MainThreadMarker) {
    let worker_watcher = Watcher::new(mtm);
    let worker = web_view(&worker_watcher, mtm);
    let engine = Engine {
        root,
        worker,
        worker_watcher,
        sheet: RefCell::default(),
        signing_in: RefCell::default(),
    };
    engine.hide_worker();
    if ENGINE.with(|cell| cell.set(engine)).is_ok() {
        gooncave_core::browser::register(Box::new(Remote::default()));
    }
}

/// The core's handle on the engine. One sheet at a time, and no request while it is open.
#[derive(Default)]
struct Remote(Arc<tokio::sync::Mutex<()>>);

impl Browser for Remote {
    fn fetch(&self, url: String, cookie: Option<String>) -> Pending<Page> {
        let busy = self.0.clone();
        Box::pin(async move {
            let _busy = busy.lock().await;
            fetch(&url, cookie.as_deref()).await
        })
    }

    fn fetch_file(&self, url: String) -> Pending<Option<FilePage>> {
        let busy = self.0.clone();
        Box::pin(async move {
            let Some((site, origin)) = media_origin(&url) else {
                return Ok(None);
            };
            let _busy = busy.lock().await;
            fetch_file(site, &origin, &url).await.map(Some)
        })
    }

    fn sign_in(&self, base: String) -> Pending<SignIn> {
        let busy = self.0.clone();
        Box::pin(async move {
            let _busy = busy.lock().await;
            sign_in(&base).await
        })
    }
}

/// Runs `work` with the engine on the main thread.
fn main_thread<T: Send + 'static>(
    work: impl FnOnce(&Engine, MainThreadMarker) -> T + Send + 'static,
) -> impl Future<Output = Result<T, String>> + Send {
    let (reply, answer) = oneshot::channel();
    DispatchQueue::main().exec_async(move || {
        let mtm = MainThreadMarker::new().expect("the main queue runs on the main thread");
        ENGINE.with(|engine| {
            if let Some(engine) = engine.get() {
                let _ = reply.send(work(engine, mtm));
            }
        });
    });
    async move { answer.await.map_err(|_| STOPPED.to_owned()) }
}

/// Like `main_thread`, for work WebKit finishes later through a completion handler.
async fn main_thread_later<T: Send + 'static>(
    work: impl FnOnce(&Engine, MainThreadMarker) -> oneshot::Receiver<Result<T, String>>
        + Send
        + 'static,
) -> Result<T, String> {
    main_thread(work)
        .await?
        .await
        .map_err(|_| STOPPED.to_owned())?
}

fn web_view(watcher: &Watcher, mtm: MainThreadMarker) -> Retained<WKWebView> {
    // SAFETY: a new configuration uses the default website data store, shared by every view.
    let view = unsafe {
        let configuration = WKWebViewConfiguration::new(mtm);
        WKWebView::init_with_frame(WKWebView::alloc(mtm), CGRect::default(), &configuration)
    };
    // SAFETY: the watcher outlives the view: the engine holds both.
    unsafe { view.set_navigation_delegate(Some(ProtocolObject::from_ref(watcher))) };
    view
}

fn load(view: &WKWebView, url: &str) -> Result<(), String> {
    let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else {
        eprintln!("GoonCave's browser cannot open {url}");
        return Err(UNREACHABLE.to_owned());
    };
    view.load_request(&NSURLRequest::requestWithURL(&url));
    Ok(())
}

/// [`within`] for a load or fetch of the worker at `url`. On timeout the worker leaves the page
/// for a blank one, which ends its loads and fetches, so the next request loads the site again.
async fn in_time<T>(url: &str, work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    within(REQUEST_LIMIT, url, work, || {
        // The work is queued on the main thread at once; nothing waits for it.
        drop(main_thread(|engine, _| load(&engine.worker, "about:blank")));
    })
    .await
}

/// Waits for the worker's page to finish loading.
async fn loaded(events: &mut mpsc::UnboundedReceiver<Event>) -> Result<(), String> {
    match events.recv().await {
        Some(Event::Loaded) => Ok(()),
        _ => Err(UNREACHABLE.to_owned()),
    }
}

/// Runs a script of the core's in the page and returns its result as JSON.
fn run(
    view: &WKWebView,
    script: &str,
    url: Option<&str>,
    mtm: MainThreadMarker,
) -> oneshot::Receiver<Result<String, String>> {
    let (reply, answer) = oneshot::channel();
    let reply = Cell::new(Some(reply));
    let done = RcBlock::new(move |result: *mut AnyObject, error: *mut NSError| {
        // SAFETY: WebKit passes a valid NSError or null.
        if let Some(error) = unsafe { error.as_ref() } {
            eprintln!("Browser script failed: {error}");
        }
        // SAFETY: WebKit passes the script's result or null; JSON.stringify returns a string.
        let json = unsafe { result.as_ref() }
            .and_then(|result| result.downcast_ref::<NSString>())
            .map(|json| json.to_string())
            .ok_or_else(|| UNREACHABLE.to_owned());
        if let Some(reply) = reply.take() {
            let _ = reply.send(json);
        }
    });
    let body = NSString::from_str(&format!(
        "return JSON.stringify(await (async () => {{ {script} }})());"
    ));
    let key = NSString::from_str("url");
    let arguments = url.map(|url| {
        let url = NSString::from_str(url);
        NSDictionary::<NSString, AnyObject>::from_slices(&[&*key], &[&*url])
    });
    // SAFETY: the arguments are strings, which WebKit turns into JavaScript strings.
    unsafe {
        view.call_async_javascript(
            &body,
            arguments.as_deref(),
            None,
            &WKContentWorld::pageWorld(mtm),
            Some(&done),
        );
    }
    answer
}

impl Engine {
    fn view(&self) -> Option<Retained<UIView>> {
        self.root.view()
    }

    /// Keeps the worker in the window, behind the app, where WebKit lets it run.
    fn hide_worker(&self) {
        self.worker.removeFromSuperview();
        self.worker
            .setTranslatesAutoresizingMaskIntoConstraints(true);
        self.worker
            .setFrame(CGRect::new(CGPoint::ZERO, CGSize::new(1.0, 1.0)));
        if let Some(view) = self.view() {
            view.insertSubview_atIndex(&self.worker, 0);
        }
    }

    /// Shows `view` in a sheet under `message`; its Close button reports `Event::Closed`.
    fn present(
        &self,
        title: &str,
        message: &str,
        view: &WKWebView,
        watcher: &Retained<Watcher>,
        mtm: MainThreadMarker,
    ) {
        view.removeFromSuperview();
        let label = UILabel::new(mtm);
        label.setText(Some(&NSString::from_str(message)));
        label.setNumberOfLines(0);
        let header = UIStackView::initWithArrangedSubviews(
            UIStackView::alloc(mtm),
            &NSArray::from_slice(&[label.as_ref() as &UIView]),
        );
        header.setLayoutMarginsRelativeArrangement(true);
        header.setDirectionalLayoutMargins(NSDirectionalEdgeInsets {
            top: 12.0,
            leading: 16.0,
            bottom: 12.0,
            trailing: 16.0,
        });
        let content = UIStackView::initWithArrangedSubviews(
            UIStackView::alloc(mtm),
            &NSArray::from_slice(&[header.as_ref() as &UIView, view.as_ref()]),
        );
        content.setAxis(UILayoutConstraintAxis::Vertical);
        content.setBackgroundColor(Some(&UIColor::systemBackgroundColor()));

        let controller = UIViewController::new(mtm);
        controller.setView(Some(&content));
        controller.setTitle(Some(&NSString::from_str(title)));
        // Starts the message below the navigation bar instead of under it.
        controller.setEdgesForExtendedLayout(UIRectEdge::empty());
        let closer = watcher.clone();
        let closed = RcBlock::new(move |_: NonNull<UIAction>| closer.send(Event::Closed));
        // SAFETY: UIKit copies the handler block.
        let close = unsafe { UIAction::actionWithHandler(RcBlock::as_ptr(&closed), mtm) };
        let button = UIBarButtonItem::initWithBarButtonSystemItem_primaryAction(
            UIBarButtonItem::alloc(mtm),
            UIBarButtonSystemItem::Close,
            Some(&close),
        );
        controller
            .navigationItem()
            .setRightBarButtonItem(Some(&button));

        let sheet = UINavigationController::initWithRootViewController(
            UINavigationController::alloc(mtm),
            &controller,
        );
        // A swipe down would hide the sheet without telling the waiting request.
        sheet.setModalInPresentation(true);
        let mut top = self.root.clone();
        while let Some(presented) = top.presentedViewController() {
            top = presented;
        }
        top.presentViewController_animated_completion(&sheet, true, None);
        *self.sheet.borrow_mut() = Some(sheet);
    }

    /// Closes the sheet and puts the worker back. Without animation, so the next sheet
    /// can open at once: UIKit refuses to present while a dismissal is running.
    fn close_sheet(&self) {
        if let Some(sheet) = self.sheet.take() {
            sheet.dismissViewControllerAnimated_completion(false, None);
        }
        self.signing_in.take();
        self.hide_worker();
    }

    fn worker_url(&self) -> Option<String> {
        let url = self.worker.url()?;
        Some(url.absoluteString()?.to_string())
    }

    /// Stores the session (`a=…; b=…`) for `base` in the cookies every web view shares.
    /// The receiver gets one message per cookie WebKit has stored; returns how many to wait for.
    fn store(
        &self,
        base: &str,
        header: &str,
        mtm: MainThreadMarker,
    ) -> (mpsc::UnboundedReceiver<()>, usize) {
        let domain = NSString::from_str(&cookie_domain(base));
        let path = NSString::from_str("/");
        let yes = NSString::from_str("TRUE");
        // Foundation has no constant for this key; NSHTTPCookie reads it by this name.
        let http_only = NSString::from_str("HttpOnly");
        let (stored, receiver) = mpsc::unbounded_channel();
        // SAFETY: the data store is WebKit's own and lives for the app's lifetime.
        let store = unsafe { WKWebsiteDataStore::defaultDataStore(mtm).httpCookieStore() };
        let mut count = 0;
        for (name, value) in cookie_pairs(header) {
            let name = NSString::from_str(name);
            let value = NSString::from_str(value);
            // SAFETY: the keys are constants exported by Foundation, and every value is a
            // string, as Foundation expects for them.
            let cookie = unsafe {
                let properties = NSDictionary::<NSString, AnyObject>::from_slices(
                    &[
                        NSHTTPCookieName,
                        NSHTTPCookieValue,
                        NSHTTPCookieDomain,
                        NSHTTPCookiePath,
                        NSHTTPCookieSecure,
                        &http_only,
                    ],
                    &[&*name, &*value, &*domain, &*path, &*yes, &*yes],
                );
                NSHTTPCookie::cookieWithProperties(&properties)
            };
            let Some(cookie) = cookie else {
                eprintln!("Cannot store the session in GoonCave's browser.");
                continue;
            };
            let stored = stored.clone();
            let done = RcBlock::new(move || {
                let _ = stored.send(());
            });
            // SAFETY: WebKit copies the completion block.
            unsafe { store.setCookie_completionHandler(&cookie, Some(&done)) };
            count += 1;
        }
        (receiver, count)
    }

    /// The session cookie (`a=…; b=…`) the web views hold for `site` at `base`, when they
    /// hold all of it.
    fn session_cookie(
        &self,
        site: &'static Site,
        base: &str,
        mtm: MainThreadMarker,
    ) -> oneshot::Receiver<Result<Option<String>, String>> {
        let (reply, answer) = oneshot::channel();
        let reply = Cell::new(Some(reply));
        let host = base.strip_prefix("https://").unwrap_or(base).to_owned();
        let read = RcBlock::new(move |jar: NonNull<NSArray<NSHTTPCookie>>| {
            // SAFETY: WebKit passes a valid array.
            let jar = unsafe { jar.as_ref() };
            let mine = |cookie: &NSHTTPCookie| {
                let domain = cookie.domain().to_string();
                let domain = domain.trim_start_matches('.');
                host == domain || host.ends_with(&format!(".{domain}"))
            };
            let session: Vec<String> = site
                .session
                .iter()
                .filter_map(|name| {
                    let cookie = jar
                        .iter()
                        .find(|cookie| cookie.name().to_string() == *name && mine(cookie))?;
                    Some(format!("{name}={}", cookie.value()))
                })
                .collect();
            if let Some(reply) = reply.take() {
                let _ = reply.send(Ok((session.len() == 2).then(|| session.join("; "))));
            }
        });
        // SAFETY: the data store is WebKit's own and lives for the app's lifetime.
        unsafe {
            WKWebsiteDataStore::defaultDataStore(mtm)
                .httpCookieStore()
                .getAllCookies(&read);
        }
        answer
    }

    /// Deletes the session cookies the web views hold for `site` at `base`.
    fn forget_session(
        &self,
        site: &'static Site,
        base: &str,
        mtm: MainThreadMarker,
    ) -> oneshot::Receiver<Result<(), String>> {
        let (reply, answer) = oneshot::channel();
        let reply = Rc::new(Cell::new(Some(reply)));
        let host = base.strip_prefix("https://").unwrap_or(base).to_owned();
        let read = RcBlock::new(move |jar: NonNull<NSArray<NSHTTPCookie>>| {
            // SAFETY: WebKit passes a valid array.
            let jar = unsafe { jar.as_ref() };
            let session: Vec<_> = jar
                .iter()
                .filter(|cookie| {
                    let domain = cookie.domain().to_string();
                    let domain = domain.trim_start_matches('.');
                    (host == domain || host.ends_with(&format!(".{domain}")))
                        && site.session.contains(&cookie.name().to_string().as_str())
                })
                .collect();
            let left = Rc::new(Cell::new(session.len()));
            if session.is_empty() {
                if let Some(reply) = reply.take() {
                    let _ = reply.send(Ok(()));
                }
                return;
            }
            // SAFETY: the data store is WebKit's own and lives for the app's lifetime.
            let store = unsafe { WKWebsiteDataStore::defaultDataStore(mtm).httpCookieStore() };
            for cookie in session {
                let (left, reply) = (left.clone(), reply.clone());
                let done = RcBlock::new(move || {
                    left.set(left.get() - 1);
                    if left.get() == 0 {
                        if let Some(reply) = reply.take() {
                            let _ = reply.send(Ok(()));
                        }
                    }
                });
                // SAFETY: WebKit copies the completion block.
                unsafe { store.deleteCookie_completionHandler(&cookie, Some(&done)) };
            }
        });
        // SAFETY: the data store is WebKit's own and lives for the app's lifetime.
        unsafe {
            WKWebsiteDataStore::defaultDataStore(mtm)
                .httpCookieStore()
                .getAllCookies(&read);
        }
        answer
    }
}

/// The cookies WebKit holds for `origin`, by name, each marked when it ends with the app.
/// Names only: values are sessions.
async fn cookie_names(origin: &str) -> Result<String, String> {
    let host = origin.strip_prefix("https://").unwrap_or(origin).to_owned();
    main_thread_later(move |_, mtm| {
        let (reply, answer) = oneshot::channel();
        let reply = Cell::new(Some(reply));
        let read = RcBlock::new(move |jar: NonNull<NSArray<NSHTTPCookie>>| {
            // SAFETY: WebKit passes a valid array.
            let jar = unsafe { jar.as_ref() };
            let names: Vec<String> = jar
                .iter()
                .filter(|cookie| {
                    let domain = cookie.domain().to_string();
                    let domain = domain.trim_start_matches('.');
                    host == domain || host.ends_with(&format!(".{domain}"))
                })
                .map(|cookie| {
                    let name = cookie.name().to_string();
                    if cookie.isSessionOnly() {
                        format!("{name} (until the app closes)")
                    } else {
                        name
                    }
                })
                .collect();
            if let Some(reply) = reply.take() {
                let _ = reply.send(Ok(if names.is_empty() {
                    "none".to_owned()
                } else {
                    names.join(", ")
                }));
            }
        });
        // SAFETY: the data store is WebKit's own and lives for the app's lifetime.
        unsafe {
            WKWebsiteDataStore::defaultDataStore(mtm)
                .httpCookieStore()
                .getAllCookies(&read);
        }
        answer
    })
    .await
}

/// Which web view a script runs in.
#[derive(Clone, Copy)]
enum On {
    Worker,
    SignIn,
}

async fn script(on: On, script: &'static str, url: Option<String>) -> Result<String, String> {
    main_thread_later(move |engine, mtm| {
        let signing_in = engine.signing_in.borrow();
        let view = match (on, signing_in.as_ref()) {
            (On::Worker, _) => &engine.worker,
            (On::SignIn, Some((view, _))) => view,
            (On::SignIn, None) => {
                let (reply, answer) = oneshot::channel();
                let _ = reply.send(Err(STOPPED.to_owned()));
                return answer;
            }
        };
        run(view, script, url.as_deref(), mtm)
    })
    .await
}

/// Whether the worker shows Cloudflare's check. An error means the page no longer runs
/// scripts, for example because iOS ended its web process.
async fn challenged() -> Result<bool, String> {
    let (header, page) = check_signs().await?;
    Ok(header || page?)
}

/// Whether the last page's `cf-mitigated` header and the page itself show Cloudflare's check.
async fn check_signs() -> Result<(bool, Result<bool, String>), String> {
    let header = main_thread(|engine, _| engine.worker_watcher.ivars().challenge.get()).await?;
    let page = script(On::Worker, CHALLENGED, None)
        .await
        .map(|json| json == "true");
    Ok((header, page))
}

/// Closes the open sheet when dropped, also when the core drops the request waiting on it.
struct Sheet;

impl Drop for Sheet {
    fn drop(&mut self) {
        // The work is queued on the main thread at once; nothing waits for it.
        drop(main_thread(|engine, _| engine.close_sheet()));
    }
}

/// Puts the worker on `origin`, showing Cloudflare's check to the person when it asks for one.
async fn ready(site: &'static Site, origin: &str, force: bool) -> Result<(), String> {
    let on_origin = main_thread(|engine, _| engine.worker_url())
        .await?
        .is_some_and(|url| url.starts_with(origin) && url[origin.len()..].starts_with('/'));
    if on_origin && !force && challenged().await == Ok(false) {
        return Ok(());
    }
    let home = format!("{origin}/");
    // One receiver for the whole check, so no load is missed between the steps.
    let mut events = main_thread(move |engine, _| {
        let events = engine.worker_watcher.watch();
        load(&engine.worker, &home).map(|()| events)
    })
    .await??;
    in_time(origin, loaded(&mut events)).await?;
    pass_check(site, origin, events).await
}

/// Shows Cloudflare's check to the person when the page the worker just loaded is one, and
/// waits until it lets them through.
async fn pass_check(
    site: &'static Site,
    origin: &str,
    mut events: mpsc::UnboundedReceiver<Event>,
) -> Result<(), String> {
    if !challenged().await.unwrap_or(false) {
        return Ok(());
    }
    match cookie_names(origin).await {
        Ok(names) => eprintln!(
            "[developer] {} asked GoonCave's browser for its check; the browser holds the cookies {names}",
            site.name
        ),
        Err(error) => eprintln!("[developer] Cannot list the cookies of GoonCave's browser: {error}"),
    }
    let _sheet = Sheet;
    main_thread(move |engine, mtm| {
        engine.present(
            &site.check_title(),
            &site.check_message(),
            &engine.worker,
            &engine.worker_watcher,
            mtm,
        );
    })
    .await?;
    loop {
        match events.recv().await {
            Some(Event::Loaded) => match check_signs().await {
                Ok((false, Ok(false) | Err(_))) | Err(_) => return Ok(()),
                Ok((header, page)) => eprintln!(
                    "[developer] {} loaded another page during its check and it still counts as one (cf-mitigated: {header}, page: {page:?})",
                    site.name
                ),
            },
            Some(Event::Failed) => {}
            Some(Event::Closed) | None => return Err(site.check_closed()),
        }
    }
}

async fn fetch(url: &str, cookie: Option<&str>) -> Result<Page, String> {
    let origin = origin(url).ok_or_else(|| UNREACHABLE.to_owned())?;
    let site = site(origin).ok_or_else(|| UNREACHABLE.to_owned())?;
    if let Some(cookie) = cookie {
        let (base, cookie) = (origin.to_owned(), cookie.to_owned());
        let (mut stored, count) =
            main_thread(move |engine, mtm| engine.store(&base, &cookie, mtm)).await?;
        for _ in 0..count {
            stored.recv().await.ok_or_else(|| STOPPED.to_owned())?;
        }
    }
    let mut force = false;
    loop {
        ready(site, origin, force).await?;
        let json = in_time(url, script(On::Worker, FETCH, Some(url.to_owned()))).await?;
        let value: serde_json::Value = serde_json::from_str(&json).map_err(|error| {
            eprintln!("Browser script returned no page: {error}");
            UNREACHABLE.to_owned()
        })?;
        let challenged = value["challenged"].as_bool() == Some(true);
        let pages_only = PAGES_ONLY
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(origin);
        if challenged && !force && !pages_only {
            // The clearance expired since the worker's page loaded; get a new one.
            force = true;
            continue;
        }
        if challenged {
            // The site lets the page itself through but still checks the page's own requests.
            // A new check did not help before, so later requests skip it; the page shows the
            // check itself when the clearance expired.
            if !pages_only {
                eprintln!("[developer] {origin} still checked a request of GoonCave's browser after a new check, so it opens pages instead");
                PAGES_ONLY
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(origin.to_owned());
            }
            return open_as_page(site, origin, url).await;
        }
        if pages_only {
            eprintln!("[developer] {origin} lets requests of GoonCave's browser through again");
            PAGES_ONLY
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(origin);
        }
        let status = value["status"]
            .as_u64()
            .and_then(|status| u16::try_from(status).ok())
            .ok_or_else(|| UNREACHABLE.to_owned())?;
        if status >= 400 {
            let cookies = cookie_names(origin)
                .await
                .unwrap_or_else(|error| format!("unknown ({error})"));
            eprintln!("[developer] {origin} answered {status} to GoonCave's browser (cf-mitigated: {challenged}, after a new check: {force}); the browser holds the cookies {cookies}");
        }
        return Ok(Page {
            status,
            body: value["body"].as_str().unwrap_or_default().to_owned(),
        });
    }
}

/// Sites whose requests stay checked after a new check, so the worker opens their pages instead.
static PAGES_ONLY: std::sync::Mutex<BTreeSet<String>> = std::sync::Mutex::new(BTreeSet::new());

/// What a page opened in the worker holds: its HTML, or the text a browser shows for JSON and
/// other text.
const PAGE: &str = "return document.contentType === 'text/html' ? document.documentElement.outerHTML : (document.body?.textContent ?? '');";

/// Opens `url` in the worker as a person would, showing Cloudflare's check when it asks for one,
/// and returns what the page shows.
async fn open_as_page(site: &'static Site, origin: &str, url: &str) -> Result<Page, String> {
    let target = url.to_owned();
    let mut events = main_thread(move |engine, _| {
        let events = engine.worker_watcher.watch();
        engine.worker_watcher.ivars().status.set(None);
        load(&engine.worker, &target).map(|()| events)
    })
    .await??;
    in_time(url, loaded(&mut events)).await?;
    pass_check(site, origin, events).await?;
    let status = main_thread(|engine, _| engine.worker_watcher.ivars().status.get())
        .await?
        .ok_or_else(|| UNREACHABLE.to_owned())?;
    let body: String = serde_json::from_str(&in_time(url, script(On::Worker, PAGE, None)).await?)
        .map_err(|error| {
        eprintln!("[developer] The page GoonCave's browser opened returned nothing: {error}");
        UNREACHABLE.to_owned()
    })?;
    if status >= 400 {
        eprintln!("[developer] {origin} answered {status} to a page GoonCave's browser opened");
    }
    Ok(Page { status, body })
}

/// GETs a picture or video from a media host. Its check clears a request only from a page of
/// that host, so the worker moves there first, as it does for a site's pages.
async fn fetch_file(site: &'static Site, origin: &str, url: &str) -> Result<FilePage, String> {
    let mut force = false;
    loop {
        ready(site, origin, force).await?;
        let file = request_file(url).await?;
        if file.challenged && !force {
            // The clearance expired since the worker's page loaded; get a new one.
            force = true;
            continue;
        }
        // A fault of the host is the same for the picture opened as a page, and opening it keeps
        // every other request waiting.
        if file.page.status < 400 || (file.page.status >= 500 && !file.challenged) {
            return Ok(file.page);
        }
        eprintln!(
            "[developer] {}'s file host answered {} ({}) to a file request of GoonCave's browser (cf-mitigated: {}), so it opens the picture instead",
            site.name, file.page.status, file.kind, file.challenged
        );
        return open_file_as_page(site, url).await;
    }
}

/// What [`FETCH_FILE`] read: the file, whether Cloudflare checked the request, and its type.
struct FileRequest {
    page: FilePage,
    challenged: bool,
    kind: String,
}

async fn request_file(url: &str) -> Result<FileRequest, String> {
    let json = in_time(url, script(On::Worker, FETCH_FILE, Some(url.to_owned()))).await?;
    let value: serde_json::Value = serde_json::from_str(&json).map_err(|error| {
        eprintln!("[developer] GoonCave's browser read no file: {error}");
        UNREACHABLE.to_owned()
    })?;
    let status = value["status"]
        .as_u64()
        .and_then(|status| u16::try_from(status).ok())
        .ok_or_else(|| UNREACHABLE.to_owned())?;
    let body = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        value["body"].as_str().unwrap_or_default(),
    )
    .map_err(|_| UNREACHABLE.to_owned())?;
    Ok(FileRequest {
        page: FilePage { status, body },
        challenged: value["challenged"].as_bool() == Some(true),
        kind: value["type"].as_str().unwrap_or("no type").to_owned(),
    })
}

/// Opens the picture itself in the worker, as a person opening its link would, then reads it
/// from there: a host that refuses the request from another page may still serve its own.
async fn open_file_as_page(site: &'static Site, url: &str) -> Result<FilePage, String> {
    let target = url.to_owned();
    let mut events = main_thread(move |engine, _| {
        let events = engine.worker_watcher.watch();
        engine.worker_watcher.ivars().status.set(None);
        load(&engine.worker, &target).map(|()| events)
    })
    .await??;
    in_time(url, loaded(&mut events)).await?;
    let opened = main_thread(|engine, _| engine.worker_watcher.ivars().status.get()).await?;
    let file = request_file(url).await?;
    eprintln!(
        "[developer] {}'s file host answered {} to the picture opened as a page, then {} ({}) to the request from it",
        site.name,
        opened.map_or_else(|| "nothing".to_owned(), |status| status.to_string()),
        file.page.status,
        file.kind
    );
    Ok(file.page)
}

async fn session_cookie(site: &'static Site, base: &str) -> Result<Option<String>, String> {
    let base = base.to_owned();
    main_thread_later(move |engine, mtm| engine.session_cookie(site, &base, mtm)).await
}

async fn sign_in(base: &str) -> Result<SignIn, String> {
    let base = base.trim_end_matches('/').to_owned();
    let site = site(&base).ok_or_else(|| UNREACHABLE.to_owned())?;
    // A session already held, even an expired one, would count as signing in at the first
    // page and close the window before the person signs in.
    let forget = base.clone();
    main_thread_later(move |engine, mtm| engine.forget_session(site, &forget, mtm)).await?;
    let login = format!("{base}{}", site.login);
    let _sheet = Sheet;
    let mut events = main_thread(move |engine, mtm| {
        let watcher = Watcher::new(mtm);
        let view = web_view(&watcher, mtm);
        let events = watcher.watch();
        load(&view, &login)?;
        engine.present(
            &site.sign_in_title(),
            &site.sign_in_message(),
            &view,
            &watcher,
            mtm,
        );
        *engine.signing_in.borrow_mut() = Some((view, watcher));
        Ok::<_, String>(events)
    })
    .await??;
    loop {
        match events.recv().await {
            Some(Event::Loaded) => {}
            Some(Event::Failed) => continue,
            Some(Event::Closed) | None => return Ok(None),
        }
        let Some(session) = session_cookie(site, &base).await? else {
            continue;
        };
        let username = match site.account {
            Some(account) => cookie_pairs(&session)
                .find(|(name, _)| *name == account)
                .map(|(_, value)| value.to_owned()),
            None => script(On::SignIn, USERNAME, None)
                .await
                .ok()
                .and_then(|json| serde_json::from_str::<String>(&json).ok()),
        }
        .filter(|name| !name.is_empty());
        return Ok(Some((session, username)));
    }
}
