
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
