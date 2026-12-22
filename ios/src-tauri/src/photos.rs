//! The photo library, the share sheet and the Google sign-in sheet, through `ios/PhotoLibrary`: a Swift library the build
//! puts in the app's `Frameworks` folder, because PhotoKit and UIKit have no Rust bindings in use
//! here. The core calls the picker, the deletion and the share sheet through the traits it
//! registers.
// Tested on any host; only an iPhone build calls it.
#![cfg_attr(not(target_os = "ios"), allow(dead_code))]
use std::path::PathBuf;

use gooncave_core::{
    eprintln,
    photos::{Picked, Picks},
};
use serde_json::Value;

/// What the Swift library answers to `gooncave_pick_photos`.
fn parse_picked(answer: &str) -> Result<Picks, String> {
    let answer: Value = serde_json::from_str(answer).map_err(|error| error.to_string())?;
    if let Some(error) = answer["error"].as_str() {
        return Err(error.to_owned());
    }
    let files: Vec<Picked> = answer["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| {
            Some(Picked {
                path: PathBuf::from(file["path"].as_str()?),
                asset_id: file["assetId"].as_str().map(str::to_owned),
            })
        })
        .collect();
    let failed = answer["failed"].as_u64().unwrap_or(0);
    if failed > 0 {
        eprintln!("[developer] Photos could not copy {failed} of the picked items");
    }
    if files.is_empty() && failed > 0 {
        return Err("The photos you picked could not be read.".into());
    }
    Ok(Picks {
        files,
        unread: failed as usize,
    })
}

/// What the Swift library answers to `gooncave_delete_photos`.
fn parse_deleted(answer: &str) -> Result<usize, String> {
    let answer: Value = serde_json::from_str(answer).map_err(|error| error.to_string())?;
    match answer["error"].as_str() {
        Some(error) => Err(error.to_owned()),
        None => Ok(answer["deleted"].as_u64().unwrap_or(0) as usize),
    }
}

/// What the Swift library answers to `gooncave_sign_in`: the address Google sent the person to,
/// or `None` when they closed the sheet.
fn parse_signed_in(answer: &str) -> Result<Option<String>, String> {
    let answer: Value = serde_json::from_str(answer).map_err(|error| error.to_string())?;
    match answer["error"].as_str() {
        Some(error) => Err(error.to_owned()),
        None => Ok(answer["url"].as_str().map(str::to_owned)),
    }
}

/// What the Swift library answers to `gooncave_share`.
fn parse_shared(answer: &str) -> Result<bool, String> {
    let answer: Value = serde_json::from_str(answer).map_err(|error| error.to_string())?;
    match answer["error"].as_str() {
        Some(error) => Err(error.to_owned()),
        None => Ok(answer["shared"].as_bool().unwrap_or(false)),
    }
}

#[cfg(target_os = "ios")]
mod native {
    use std::{
        ffi::{c_char, c_void, CStr, CString},
        path::PathBuf,
        sync::OnceLock,
    };

    use gooncave_core::eprintln;
    use gooncave_core::google::{self, SignInSheet};
    use gooncave_core::native_share::{self, ShareItem, ShareSheet};
    use gooncave_core::photos::{self, Pending, PhotoLibrary, Picks};
    use libloading::Library;
    use objc2_foundation::NSBundle;
    use tokio::sync::oneshot;

    use super::{parse_deleted, parse_picked, parse_shared, parse_signed_in};

    type Done = unsafe extern "C" fn(*mut c_void, *const c_char);
    type Pick = unsafe extern "C" fn(Done, *mut c_void);
    type Delete = unsafe extern "C" fn(*const c_char, Done, *mut c_void);
    type Share = unsafe extern "C" fn(*const c_char, Done, *mut c_void);
    type Haptic = unsafe extern "C" fn();
    type Lock = unsafe extern "C" fn(*const c_char, Done, *mut c_void);
    type SignIn = unsafe extern "C" fn(*const c_char, Done, *mut c_void);

    const LIBRARY: &str = "Frameworks/libGoonCavePhotos.dylib";
    const STOPPED: &str = "The photo library did not answer.";

    struct Swift {
        // The functions below point into it, so it stays loaded for the app's lifetime.
        _library: Library,
        pick: Pick,
        delete: Delete,
        share: Share,
        // Missing in an older library: the taps are off, the rest works.
        haptic: Option<Haptic>,
        // Missing in an older library: the app lock is unavailable.
        lock: Option<Lock>,
        // Missing in an older library: Google Drive is unavailable.
        sign_in: Option<SignIn>,
    }

    static SWIFT: OnceLock<Swift> = OnceLock::new();

    /// Loads the Swift library and registers the photo library and the share sheet with the core.
    /// Without the library, adding from Photos is off and sharing uses the web page's own sheet.
    pub fn start() {
        let path = PathBuf::from(NSBundle::mainBundle().bundlePath().to_string()).join(LIBRARY);
        // SAFETY: the library is the one this app's build embeds; it only defines these functions.
        let loaded = unsafe {
            Library::new(&path).and_then(|library| {
                let pick = *library.get::<Pick>(b"gooncave_pick_photos\0")?;
                let delete = *library.get::<Delete>(b"gooncave_delete_photos\0")?;
                let share = *library.get::<Share>(b"gooncave_share\0")?;
                let haptic = library
                    .get::<Haptic>(b"gooncave_haptic\0")
                    .ok()
                    .map(|symbol| *symbol);
                let lock = library
                    .get::<Lock>(b"gooncave_lock\0")
                    .ok()
                    .map(|symbol| *symbol);
                let sign_in = library
                    .get::<SignIn>(b"gooncave_sign_in\0")
                    .ok()
                    .map(|symbol| *symbol);
                Ok(Swift {
                    _library: library,
                    pick,
                    delete,
                    share,
                    haptic,
                    lock,
                    sign_in,
                })
            })
        };
        match loaded {
            Ok(swift) => {
                if SWIFT.set(swift).is_ok() {
                    photos::register(Box::new(Native));
                    native_share::register(Box::new(Native));
                    if SWIFT.get().is_some_and(|swift| swift.sign_in.is_some()) {
                        google::register(Box::new(Native));
                    }
                    if SWIFT.get().is_some_and(|swift| swift.haptic.is_none()) {
                        eprintln!("[developer] The Swift library has no gooncave_haptic; haptic feedback is off");
                    }
                    eprintln!("[developer] Adding from Photos and the system share sheet are on");
                }
            }
            Err(error) => eprintln!("Adding from Photos is off: cannot load {path:?}: {error}"),
        }
    }

    /// Called by the Swift library with its JSON answer; frees the sender `ask` gave it.
    unsafe extern "C" fn answered(context: *mut c_void, json: *const c_char) {
        // SAFETY: `context` is the sender `ask` leaked, and Swift answers once.
        let reply = unsafe { Box::from_raw(context.cast::<oneshot::Sender<String>>()) };
        // SAFETY: Swift passes a NUL-terminated string that lives through this call.
        let json = unsafe { CStr::from_ptr(json) }
            .to_string_lossy()
            .into_owned();
        let _ = reply.send(json);
    }

    fn ask(call: impl FnOnce(Done, *mut c_void)) -> Pending<String> {
        let (reply, answer) = oneshot::channel();
        call(answered, Box::into_raw(Box::new(reply)).cast());
        Box::pin(async move { answer.await.map_err(|_| STOPPED.to_owned()) })
    }

    struct Native;

    impl PhotoLibrary for Native {
        fn pick(&self) -> Pending<Picks> {
            let swift = SWIFT.get().expect("registered after loading");
            // SAFETY: `pick` is the Swift function loaded above, called with its documented arguments.
            let answer = ask(|done, context| unsafe { (swift.pick)(done, context) });
            Box::pin(async move { parse_picked(&answer.await?) })
        }

        fn delete(&self, asset_ids: Vec<String>) -> Pending<usize> {
            let swift = SWIFT.get().expect("registered after loading");
            let ids = match serde_json::to_string(&asset_ids)
                .map_err(|error| error.to_string())
                .and_then(|ids| CString::new(ids).map_err(|error| error.to_string()))
            {
                Ok(ids) => ids,
                Err(error) => return Box::pin(async move { Err(error) }),
            };
            // SAFETY: as for `pick`; Swift reads `ids` before returning.
            let answer =
                ask(|done, context| unsafe { (swift.delete)(ids.as_ptr(), done, context) });
            Box::pin(async move { parse_deleted(&answer.await?) })
        }
    }

    /// Gives one medium, short tap. Does not wait for it.
    pub fn haptic() -> Result<(), String> {
        let haptic = SWIFT
            .get()
            .and_then(|swift| swift.haptic)
            .ok_or("Haptic feedback needs the iPhone app.")?;
        // SAFETY: `haptic` is the Swift function loaded above; it takes nothing and answers nothing.
        unsafe { haptic() };
        Ok(())
    }

    /// Sends one request to the app lock (`AppLock.swift`) and returns its JSON answer.
    pub async fn lock(request: &str) -> Result<String, String> {
        let lock = SWIFT
            .get()
            .and_then(|swift| swift.lock)
            .ok_or("The lock needs the iPhone app.")?;
        let request = CString::new(request).map_err(|error| error.to_string())?;
        // SAFETY: `lock` is the Swift function loaded above; Swift reads `request` before returning.
        let answer = ask(|done, context| unsafe { lock(request.as_ptr(), done, context) });
        answer.await
    }

    impl SignInSheet for Native {
        fn open(&self, url: String, scheme: String) -> Pending<Option<String>> {
            let sign_in = SWIFT
                .get()
                .and_then(|swift| swift.sign_in)
                .expect("registered after loading");
            let request = serde_json::json!({ "url": url, "scheme": scheme }).to_string();
            let request = match CString::new(request) {
                Ok(request) => request,
                Err(error) => {
                    let error = error.to_string();
                    return Box::pin(async move { Err(error) });
                }
            };
            // SAFETY: as for `pick`; Swift reads `request` before returning.
            let answer = ask(|done, context| unsafe { sign_in(request.as_ptr(), done, context) });
            Box::pin(async move { parse_signed_in(&answer.await?) })
        }
    }

    impl ShareSheet for Native {
        fn share(&self, item: ShareItem) -> Pending<bool> {
            let swift = SWIFT.get().expect("registered after loading");
            eprintln!("[developer] Opening the system share sheet");
            let request = match item {
                ShareItem::File(path) => serde_json::json!({ "path": path }),
                ShareItem::Link(url) => serde_json::json!({ "url": url }),
            };
            let request = match CString::new(request.to_string()) {
                Ok(request) => request,
                Err(error) => {
                    let error = error.to_string();
                    return Box::pin(async move { Err(error) });
                }
            };
            // SAFETY: as for `pick`; Swift reads `request` before returning.
            let answer =
                ask(|done, context| unsafe { (swift.share)(request.as_ptr(), done, context) });
            Box::pin(async move {
                let answer = answer.await?;
                let layout = serde_json::from_str::<serde_json::Value>(&answer)
                    .ok()
                    .and_then(|answer| answer["layout"].as_str().map(str::to_owned));
                if let Some(layout) = layout {
                    eprintln!("[developer] Share sheet placement: {layout}");
                }
                parse_shared(&answer)
            })
        }
    }
}

#[cfg(target_os = "ios")]
pub use native::{haptic, lock, start};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picked_files_keep_their_original_identifier() {
        let picked = parse_picked(
            r#"{"files":[{"path":"/tmp/a/IMG_1.jpg","assetId":"ABC/L0/001"},{"path":"/tmp/b/clip.mp4"}],"failed":0}"#,
        )
        .unwrap();
        assert_eq!(picked.files.len(), 2);
        assert_eq!(picked.files[0].asset_id.as_deref(), Some("ABC/L0/001"));
        assert_eq!(picked.files[1].asset_id, None);
        assert_eq!(picked.unread, 0);
    }

    #[test]
    fn closing_the_picker_picks_nothing_but_unreadable_photos_are_an_error() {
        assert!(parse_picked(r#"{"files":[],"failed":0}"#)
            .unwrap()
            .files
            .is_empty());
        let partial =
            parse_picked(r#"{"files":[{"path":"/tmp/a/IMG_1.jpg"}],"failed":1}"#).unwrap();
        assert_eq!(partial.unread, 1);
        assert!(parse_picked(r#"{"files":[],"failed":2}"#).is_err());
        assert_eq!(
            parse_picked(r#"{"error":"No window."}"#).err().as_deref(),
            Some("No window.")
        );
    }

    #[test]
    fn sharing_reports_whether_it_was_sent_or_the_reason() {
        assert_eq!(parse_shared(r#"{"shared":true}"#), Ok(true));
        assert_eq!(parse_shared(r#"{"shared":false}"#), Ok(false));
        assert_eq!(
            parse_shared(r#"{"error":"No window."}"#),
            Err("No window.".into())
        );
    }

    #[test]
    fn signing_in_reports_the_address_a_closed_sheet_or_the_reason() {
        assert_eq!(
            parse_signed_in(r#"{"url":"com.example:/oauth2redirect?code=x"}"#),
            Ok(Some("com.example:/oauth2redirect?code=x".into()))
        );
        assert_eq!(parse_signed_in(r#"{"closed":true}"#), Ok(None));
        assert_eq!(
            parse_signed_in(r#"{"error":"No window."}"#),
            Err("No window.".into())
        );
    }

    #[test]
    fn deletion_reports_the_count_or_the_reason() {
        assert_eq!(parse_deleted(r#"{"deleted":3}"#), Ok(3));
        assert_eq!(
            parse_deleted(r#"{"error":"Cancelled"}"#),
            Err("Cancelled".into())
        );
    }
}
