//! The hidden browser in the Electron window, asked over stdout and answered over stdin.
use super::*;
use gooncave_core::eprintln;

/// The hidden browser in the Electron window, reached through [`send`].
pub(super) struct Remote {
    next: AtomicU64,
    /// `None` once the window closed: it answers nothing after its close request.
    waiting: Mutex<Option<HashMap<u64, oneshot::Sender<Value>>>>,
}

impl Default for Remote {
    fn default() -> Self {
        Self {
            next: AtomicU64::new(0),
            waiting: Mutex::new(Some(HashMap::new())),
        }
    }
}

impl Remote {
    /// Sends `request` under a new id; the receiver yields the reply line, or an error once
    /// the window has closed.
    pub(super) fn ask(&self, request: Value) -> oneshot::Receiver<Value> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (reply, answer) = oneshot::channel();
        match self
            .waiting
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_mut()
        {
            Some(waiting) => waiting.insert(id, reply),
            None => return answer,
        };
        let mut message = request;
        message["id"] = id.into();
        send(&message);
        answer
    }

    pub(super) fn answer(&self, reply: Value) {
        let Some(id) = reply.get("id").and_then(Value::as_u64) else {
            return eprintln!("The GoonCave window sent a reply without an id: {reply}");
        };
        let waiting = self
            .waiting
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_mut()
            .and_then(|waiting| waiting.remove(&id));
        match waiting {
            Some(waiting) => {
                let _ = waiting.send(reply);
            }
            None => eprintln!("The GoonCave window answered request {id}, which is not waiting."),
        }
    }

    /// Fails every waiting and later request, so none holds up the shutdown.
    pub(super) fn close(&self) {
        self.waiting
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
    }
}

/// The `ok` value of a reply, or the message for its error; `closed` names the site's message.
pub(super) fn outcome(
    reply: Result<Value, oneshot::error::RecvError>,
    closed: &str,
) -> Result<Value, String> {
    let mut reply = reply.map_err(|_| STOPPED.to_owned())?;
    match reply.get("error").and_then(Value::as_str) {
        Some("closed") => Err(closed.to_owned()),
        Some(_) => Err(UNREACHABLE.to_owned()),
        None => reply
            .get_mut("ok")
            .map(Value::take)
            .ok_or_else(|| UNREACHABLE.to_owned()),
    }
}

pub(super) struct Window(pub(super) Arc<Remote>);

impl Browser for Window {
    fn fetch(&self, url: String, cookie: Option<String>) -> Pending<Page> {
        let (Some(origin), Some(site)) = (origin(&url), site(&url)) else {
            return Box::pin(async { Err(UNREACHABLE.to_owned()) });
        };
        let cookies: Vec<_> = cookie
            .as_deref()
            .map(|header| cookie_pairs(header).collect())
            .unwrap_or_default();
        let answer = self.0.ask(json!({"fetch": {
            "url": url,
            "origin": origin,
            "domain": cookie_domain(origin),
            "cookies": cookies,
            "check": {"title": site.check_title(), "message": site.check_message()},
        }}));
        let closed = site.check_closed();
        Box::pin(async move {
            let page = outcome(answer.await, &closed)?;
            Ok(Page {
                status: page
                    .get("status")
                    .and_then(Value::as_u64)
                    .and_then(|status| u16::try_from(status).ok())
                    .ok_or_else(|| UNREACHABLE.to_owned())?,
                body: page
                    .get("body")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            })
        })
    }

    fn fetch_file(&self, url: String) -> Pending<Option<FilePage>> {
        let Some((site, origin)) = media_origin(&url) else {
            return Box::pin(async { Ok(None) });
        };
        let answer = self.0.ask(json!({"file": {
            "url": url,
            "origin": origin,
            "domain": cookie_domain(&origin),
            "check": {"title": site.check_title(), "message": site.check_message()},
        }}));
        let closed = site.check_closed();
        Box::pin(async move {
            let file = outcome(answer.await, &closed)?;
            let status = file
                .get("status")
                .and_then(Value::as_u64)
                .and_then(|status| u16::try_from(status).ok())
                .ok_or_else(|| UNREACHABLE.to_owned())?;
            let body = file
                .get("body")
                .and_then(Value::as_str)
                .ok_or_else(|| UNREACHABLE.to_owned())
                .and_then(|body| {
                    base64::Engine::decode(&base64::engine::general_purpose::STANDARD, body)
                        .map_err(|_| UNREACHABLE.to_owned())
                })?;
            Ok(Some(FilePage { status, body }))
        })
    }

    fn sign_in(&self, base: String) -> Pending<Option<(String, Option<String>)>> {
        let base = base.trim_end_matches('/').to_owned();
        let Some(site) = site(&base) else {
            return Box::pin(async { Err(UNREACHABLE.to_owned()) });
        };
        let answer = self.0.ask(json!({"signIn": {
            "base": base,
            "login": site.login,
            "title": site.sign_in_title(),
            "message": site.sign_in_message(),
            "session": site.session,
            "account": site.account,
        }}));
        Box::pin(async move {
            let signed_in = outcome(answer.await, UNREACHABLE)?;
            if signed_in.is_null() {
                return Ok(None);
            }
            let session = signed_in
                .get("session")
                .and_then(Value::as_str)
                .filter(|session| !session.is_empty())
                .ok_or_else(|| UNREACHABLE.to_owned())?;
            let username = signed_in
                .get("username")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_owned);
            Ok(Some((session.to_owned(), username)))
        })
    }
}
