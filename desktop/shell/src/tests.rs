use super::*;

#[test]
fn app_routes_serve_the_index_and_assets_keep_their_type() {
    assert_eq!(frontend_asset("/app/gallery").unwrap().1, "text/html");
    assert_eq!(
        frontend_asset("/manifest.webmanifest").unwrap().1,
        "application/manifest+json"
    );
    assert_eq!(frontend_asset("/missing.js"), None);
}

#[test]
fn replies_reach_the_request_with_their_id() {
    let remote = Remote::default();
    let first = remote.ask(json!({"fetch": {}}));
    let mut second = remote.ask(json!({"fetch": {}}));
    remote.answer(json!({"id": 0, "ok": {"status": 200}}));
    let reply = first.blocking_recv();
    assert_eq!(outcome(reply, "closed").unwrap(), json!({"status": 200}));
    assert!(second.try_recv().is_err());
}

#[test]
fn requests_fail_once_the_window_closes() {
    let remote = Remote::default();
    let waiting = remote.ask(json!({"fetch": {}}));
    remote.close();
    assert_eq!(
        outcome(waiting.blocking_recv(), "closed"),
        Err(STOPPED.into())
    );
    let later = remote.ask(json!({"fetch": {}}));
    assert_eq!(
        outcome(later.blocking_recv(), "closed"),
        Err(STOPPED.into())
    );
}

#[test]
fn errors_become_messages_for_the_person() {
    let (sender, receiver) = oneshot::channel();
    sender.send(json!({"id": 1, "error": "closed"})).unwrap();
    assert_eq!(
        outcome(receiver.blocking_recv(), "check closed"),
        Err("check closed".into())
    );
    let (sender, receiver) = oneshot::channel();
    sender.send(json!({"id": 1, "error": "anything"})).unwrap();
    assert_eq!(
        outcome(receiver.blocking_recv(), "check closed"),
        Err(UNREACHABLE.into())
    );
    let (sender, receiver) = oneshot::channel::<Value>();
    drop(sender);
    assert_eq!(
        outcome(receiver.blocking_recv(), "check closed"),
        Err(STOPPED.into())
    );
}

#[test]
fn only_a_pictures_folder_is_accepted_as_argument() {
    let parse = |arguments: &[&str]| pictures_argument(arguments.iter().map(|a| a.to_string()));
    assert_eq!(parse(&[]), Ok(None));
    assert_eq!(
        parse(&["--pictures", "/home/a/Pictures"]),
        Ok(Some(PathBuf::from("/home/a/Pictures")))
    );
    assert_eq!(parse(&["--pictures"]), Err(()));
    assert_eq!(parse(&["--other", "x"]), Err(()));
}

/// Reads `input` as the window's lines and returns what the waiting request got and whether
/// the close was sent.
async fn read(input: &str) -> (Result<Value, String>, bool) {
    let remote = Arc::new(Remote::default());
    let waiting = remote.ask(json!({"fetch": {}}));
    let (close, mut closing) = mpsc::channel(1);
    read_window(input.as_bytes(), remote, close).await;
    (outcome(waiting.await, "closed"), closing.try_recv().is_ok())
}

#[tokio::test]
async fn window_lines_answer_requests_until_the_window_closes() {
    let (reply, closed) = read(
        "not json\n{\"log\": \"window started\"}\n{\"id\": 0, \"ok\": 1}\n{\"close\": true}\n{\"id\": 9}\n",
    )
    .await;
    assert_eq!(reply, Ok(json!(1)));
    assert!(closed);
}

#[tokio::test]
async fn the_end_of_the_window_s_lines_fails_what_still_waits() {
    let (reply, closed) = read("").await;
    assert_eq!(reply, Err(STOPPED.into()));
    assert!(closed);
}

#[test]
fn portal_signals_become_one_percentage_and_an_outcome() {
    use update::{step, Step};
    use zbus::zvariant::{OwnedValue, Str};
    let info = |fields: &[(&str, u32)]| {
        fields
            .iter()
            .map(|(name, value)| ((*name).to_owned(), OwnedValue::from(*value)))
            .collect::<HashMap<_, _>>()
    };
    let second_half = info(&[("n_ops", 2), ("op", 1), ("progress", 50), ("status", 0)]);
    assert_eq!(step(&second_half), Step::Running(75));
    assert_eq!(step(&info(&[])), Step::Running(0));
    assert_eq!(step(&info(&[("status", 1)])), Step::Empty);
    assert_eq!(step(&info(&[("status", 2)])), Step::Done);
    let mut failed = info(&[("status", 3)]);
    failed.insert(
        "error_message".into(),
        OwnedValue::from(Str::from("denied")),
    );
    assert_eq!(step(&failed), Step::Failed("denied".into()));
}

#[test]
fn flatpak_identity_ignores_runtime_updates_and_requires_an_app_commit() {
    let info = "runtime-commit=runtime\napp-commit=installed\n";
    assert_eq!(update::app_commit(info).unwrap(), "installed");
    assert!(update::app_commit("runtime-commit=runtime\napp-commit=").is_err());
}
