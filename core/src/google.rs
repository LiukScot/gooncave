//! Signing in to Google for the Google Drive sync folder: OAuth 2.0 with PKCE, in the person's
//! own browser on the desktop and in the system's sign-in sheet on the iPhone, because Google
//! refuses embedded pages. GoonCave asks only for `drive.file`: the files it made itself.
use crate::{browser::Pending, Error, Result};
use serde_json::Value;
use std::{
    sync::{Arc, OnceLock},
    time::{Duration, SystemTime},
};

const SCOPE: &str = "https://www.googleapis.com/auth/drive.file";
const CLIENT_SUFFIX: &str = ".apps.googleusercontent.com";
const IPHONE_CLIENT: &str = "391278645467-f5i29am3ah2b225ehcavv38co24jdt0s";
const DESKTOP_CLIENT: &str = "391278645467-2lu2cct80qmcfmbph0pqb4jntdma2ar0";
/// How long the person has to finish signing in.
const SIGN_IN_LIMIT: Duration = Duration::from_secs(5 * 60);
/// An access token is replaced this long before it ends, so a request never starts with one that
/// ends on the way.
const REFRESH_EARLY: Duration = Duration::from_secs(5 * 60);
const TIMEOUT: Duration = Duration::from_secs(30);

/// Shows Google's sign-in page, which only the iPhone shell can do.
pub trait SignInSheet: Send + Sync {
    /// Opens `url` and waits for Google to send the person to an address starting with
    /// `scheme:`. Returns that address, or `None` when the person closed the sheet.
    fn open(&self, url: String, scheme: String) -> Pending<Option<String>>;
}

static SHEET: OnceLock<Box<dyn SignInSheet>> = OnceLock::new();

/// Registers the sheet once at startup; later calls are ignored.
pub fn register(sheet: Box<dyn SignInSheet>) {
    let _ = SHEET.set(sheet);
}

/// Where Google answers. Tests put a local server here.
#[derive(Clone)]
pub(crate) struct Endpoints {
    pub(crate) token: String,
    pub(crate) api: String,
    pub(crate) upload: String,
}

#[cfg(not(test))]
pub(crate) fn endpoints() -> Endpoints {
    Endpoints {
        token: "https://oauth2.googleapis.com/token".into(),
        api: "https://www.googleapis.com/drive/v3".into(),
        upload: "https://www.googleapis.com/upload/drive/v3".into(),
    }
}

#[cfg(test)]
thread_local! {
    // Each test runs on its own thread, so a local Google never reaches another test.
    static FAKE: std::cell::RefCell<Option<Endpoints>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn endpoints() -> Endpoints {
    FAKE.with(|fake| fake.borrow().clone())
        .expect("the test calls use_fake first")
}

#[cfg(test)]
pub(crate) fn use_fake(base: &str) {
    let fake = Endpoints {
        token: format!("{base}/token"),
        api: base.to_owned(),
        upload: format!("{base}/upload"),
    };
    FAKE.with(|current| *current.borrow_mut() = Some(fake));
}

/// How GoonCave names itself to Google. The desktop client needs a secret, which Google does not
/// treat as confidential in an installed app; builds get it from `GOONCAVE_GOOGLE_CLIENT_SECRET`,
/// so it stays out of the repository.
struct Client {
    id: &'static str,
    secret: Option<&'static str>,
}

/// `None` in a build without the desktop client's secret.
fn client() -> Option<Client> {
    if cfg!(target_os = "ios") {
        return Some(Client {
            id: IPHONE_CLIENT,
            secret: None,
        });
    }
    let secret = if cfg!(test) {
        Some("fake-secret")
    } else {
        option_env!("GOONCAVE_GOOGLE_CLIENT_SECRET").filter(|secret| !secret.is_empty())
    };
    secret.map(|secret| Client {
        id: DESKTOP_CLIENT,
        secret: Some(secret),
    })
}

const UNAVAILABLE: &str = "This build of GoonCave cannot use Google Drive. Install GoonCave from its releases page, or connect a WebDAV folder.";

/// Whether this build can sign in to Google.
pub(crate) fn available() -> bool {
    client().is_some() && (!cfg!(target_os = "ios") || SHEET.get().is_some())
}

/// The access Google gave, and when to replace it.
pub(crate) struct Access {
    pub(crate) token: String,
    until: SystemTime,
}

impl Access {
    fn new(token: &str, lasts: Duration) -> Self {
        Self {
            token: token.to_owned(),
            until: SystemTime::now() + lasts.saturating_sub(REFRESH_EARLY),
        }
    }

    pub(crate) fn fresh(&self) -> bool {
        SystemTime::now() < self.until
    }
}

/// What a finished sign-in gives.
pub(crate) struct Granted {
    pub(crate) access: Access,
    pub(crate) refresh_token: String,
}

fn encoded(fields: &[(&str, &str)]) -> String {
    reqwest::Url::parse_with_params("https://form.invalid/", fields)
        .expect("a valid address")
        .query()
        .unwrap_or_default()
        .to_owned()
}

/// Turns a failed request to Google into a message for the person.
pub(crate) fn unreachable(error: reqwest::Error) -> Error {
    // The address of an upload carries its session, so only the kind of failure is logged.
    eprintln!("Google request failed: {:?}", error.without_url());
    Error::Remote("GoonCave cannot reach Google Drive. Check the network, then try again.".into())
}

async fn token(fields: &[(&str, &str)]) -> Result<(Access, Value)> {
    let client = client().ok_or(Error::Unavailable(UNAVAILABLE))?;
    let id = format!("{}{CLIENT_SUFFIX}", client.id);
    let mut fields = fields.to_vec();
    fields.push(("client_id", &id));
    if let Some(secret) = client.secret {
        fields.push(("client_secret", secret));
    }
    let response = reqwest::Client::builder()
        .timeout(TIMEOUT)
        .build()
        .map_err(|error| Error::Storage(error.to_string()))?
        .post(endpoints().token)
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .body(encoded(&fields))
        .send()
        .await
        .map_err(unreachable)?;
    let status = response.status();
    let answer: Value = response.json().await.unwrap_or_default();
    if !status.is_success() {
        let code = answer["error"].as_str().unwrap_or("no reason");
        eprintln!("[developer] Google refused a token: {status}, {code}");
        return Err(Error::Remote(match code {
            "invalid_grant" => {
                "Google Drive no longer lets GoonCave in. Connect Google Drive again.".into()
            }
            _ => "Google did not accept the sign-in. Try again later.".into(),
        }));
    }
    let token = answer["access_token"].as_str().ok_or_else(|| {
        Error::Remote("Google did not finish the sign-in. Connect Google Drive again.".into())
    })?;
    let lasts = Duration::from_secs(answer["expires_in"].as_u64().unwrap_or(0));
    Ok((Access::new(token, lasts), answer))
}

/// A new access token for a saved sign-in.
pub(crate) async fn refresh(refresh_token: &str) -> Result<Access> {
    let fields = [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
    ];
    Ok(token(&fields).await?.0)
}

/// 64 random characters that need no escaping in an address.
fn random() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// One sign-in: the address to open, and what checks Google's answer to it.
struct Request {
    url: String,
    redirect: String,
    state: String,
    verifier: String,
}

impl Request {
    fn new(client: &Client, redirect: String) -> Self {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
        use sha2::{Digest, Sha256};
        let (state, verifier) = (random(), random());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let fields = [
            ("client_id", &*format!("{}{CLIENT_SUFFIX}", client.id)),
            ("redirect_uri", &redirect),
            ("response_type", "code"),
            ("scope", SCOPE),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ];
        let url = format!(
            "https://accounts.google.com/o/oauth2/v2/auth?{}",
            encoded(&fields)
        );
        Self {
            url,
            redirect,
            state,
            verifier,
        }
    }

    /// The code in Google's answer, the address it sent the person to. `None` when the address
    /// does not answer this request.
    fn code(&self, answer: &str) -> Option<Result<String>> {
        let answer = reqwest::Url::parse(answer).ok()?;
        let field = |name: &str| {
            answer
                .query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        if field("state").as_deref() != Some(&self.state) {
            return None;
        }
        Some(field("code").ok_or_else(|| {
            let reason = field("error").unwrap_or_default();
            eprintln!("[developer] Google ended the sign-in: {reason}");
            Error::Remote(
                "Google Drive was not connected, because GoonCave did not get access. Try again and allow it."
                    .into(),
            )
        }))
    }

    async fn exchange(&self, code: &str) -> Result<Granted> {
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("code_verifier", &self.verifier),
            ("redirect_uri", &self.redirect),
        ];
        let (access, answer) = token(&fields).await?;
        let allowed = answer["scope"]
            .as_str()
            .is_some_and(|scopes| scopes.split(' ').any(|scope| scope == SCOPE));
        let refresh_token = answer["refresh_token"].as_str().filter(|_| allowed);
        Ok(Granted {
            access,
            refresh_token: refresh_token
                .ok_or_else(|| {
                    Error::Remote(
                        "GoonCave needs access to its own files in Google Drive. Try again and allow it."
                            .into(),
                    )
                })?
                .to_owned(),
        })
    }
}

/// A sign-in that waits for the person.
pub(crate) struct SignIn {
    /// The page to open in the person's browser; `None` when the system's sheet shows it.
    pub(crate) open: Option<String>,
    pub(crate) granted: Answer<Option<Granted>>,
}

type Answer<T> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<T>> + Send>>;

/// Starts a sign-in. `granted` ends with `None` when the person closed the sheet, and stops
/// listening when dropped.
pub(crate) async fn sign_in() -> Result<SignIn> {
    let client = client().ok_or(Error::Unavailable(UNAVAILABLE))?;
    if cfg!(target_os = "ios") {
        let sheet = SHEET.get().ok_or(Error::Unavailable(UNAVAILABLE))?;
        let scheme = format!("com.googleusercontent.apps.{}", client.id);
        let request = Request::new(&client, format!("{scheme}:/oauth2redirect"));
        let answer = sheet.open(request.url.clone(), scheme);
        return Ok(SignIn {
            open: None,
            granted: Box::pin(async move {
                let Some(answer) = answer.await.map_err(Error::Remote)? else {
                    return Ok(None);
                };
                let code = request.code(&answer).ok_or_else(|| {
                    Error::Remote("Google's answer did not match. Try again.".into())
                })??;
                request.exchange(&code).await.map(Some)
            }),
        });
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let redirect = format!("http://{}", listener.local_addr()?);
    let request = Arc::new(Request::new(&client, redirect));
    Ok(SignIn {
        open: Some(request.url.clone()),
        granted: Box::pin(async move {
            let code = tokio::time::timeout(SIGN_IN_LIMIT, answer(listener, request.clone()))
                .await
                .map_err(|_| {
                    Error::Remote(
                        "The Google sign-in was not finished within 5 minutes. Try again.".into(),
                    )
                })??;
            request.exchange(&code).await.map(Some)
        }),
    })
}

/// Waits on `listener` for the browser to bring Google's answer to `request`, and tells the
/// person in that tab to go back to GoonCave.
async fn answer(listener: tokio::net::TcpListener, request: Arc<Request>) -> Result<String> {
    use axum::{
        http::{StatusCode, Uri},
        response::{Html, IntoResponse},
    };
    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
    let app = axum::Router::new().fallback(move |uri: Uri| {
        let (request, sender) = (request.clone(), sender.clone());
        async move {
            let Some(code) = request.code(&format!("{}{uri}", request.redirect)) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            let text = match &code {
                Ok(_) => "Google answered. Go back to GoonCave to see your sync folder.",
                Err(_) => "GoonCave did not get access. Go back to GoonCave to try again.",
            };
            // A second visit, such as a reload, finds the first answer already taken.
            let _ = sender.try_send(code);
            Html(format!(
                r#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><meta name="color-scheme" content="dark light"><title>GoonCave</title><body style="font:18px/1.5 system-ui,sans-serif;max-width:32rem;margin:20vh auto;padding:0 1.5rem"><p>{text}</p><p>You can close this tab.</p>"#
            ))
            .into_response()
        }
    });
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let serve = axum::serve(listener, app).with_graceful_shutdown(async {
        let _ = stopped.await;
    });
    let serve = async move { serve.await };
    tokio::pin!(serve);
    let code = tokio::select! {
        code = receiver.recv() => code,
        ended = &mut serve => {
            ended?;
            None
        }
    };
    // Lets the tab receive its page; a browser that keeps the connection open must not hold this.
    let _ = stop.send(());
    let _ = tokio::time::timeout(Duration::from_secs(1), serve).await;
    code.unwrap_or_else(|| {
        Err(Error::Remote(
            "The Google sign-in stopped. Try again.".into(),
        ))
    })
}

#[cfg(test)]
pub(crate) fn test_access(token: &str, seconds: u64) -> Access {
    Access::new(token, Duration::from_secs(seconds))
}
