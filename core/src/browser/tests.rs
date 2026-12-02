use super::{within, UNREACHABLE};
use std::{cell::Cell, time::Duration};

#[tokio::test(start_paused = true)]
async fn a_request_that_never_answers_gives_up_and_frees_the_queue() {
    let gave_up = Cell::new(false);
    let never = std::future::pending::<Result<(), String>>();
    let result = within(
        Duration::from_secs(25),
        "https://www.furaffinity.net/view/1/",
        never,
        || gave_up.set(true),
    )
    .await;
    assert_eq!(result, Err(UNREACHABLE.to_owned()));
    assert!(gave_up.get());
}

#[tokio::test(start_paused = true)]
async fn an_answer_in_time_passes_through_untouched() {
    let gave_up = Cell::new(false);
    let answer = async {
        tokio::time::sleep(Duration::from_secs(24)).await;
        Err::<(), _>("refused".to_owned())
    };
    let result = within(
        Duration::from_secs(25),
        "https://www.furaffinity.net/view/1/",
        answer,
        || gave_up.set(true),
    )
    .await;
    assert_eq!(result, Err("refused".to_owned()));
    assert!(!gave_up.get());
}

#[test]
fn the_log_names_the_host_of_a_request() {
    assert_eq!(
        super::host("https://www.furaffinity.net:443/view/1/?upload-successful"),
        "www.furaffinity.net"
    );
    assert_eq!(super::host("about:blank"), "about:blank");
    assert_eq!(super::host("not a url"), "not a url");
}

#[test]
fn only_checked_site_media_hosts_are_fetched_as_files() {
    let media = |raw: &str| super::media_site(&reqwest::Url::parse(raw).unwrap()).is_some();
    assert!(media("https://d.furaffinity.net/art/x/1.png"));
    assert!(media("https://t.furaffinity.net/1@400-1.jpg"));
    assert!(!media("https://www.furaffinity.net/view/1/"));
    assert!(!media("http://d.furaffinity.net/art/x/1.png"));
    assert!(!media("https://d.furaffinity.net.evil.test/1.png"));
    assert!(!media("https://static1.e621.net/data/a.png"));
}

#[test]
fn only_checked_site_pages_go_through_the_browser() {
    let serves = |raw: &str| super::serves(&reqwest::Url::parse(raw).unwrap());
    assert!(serves("https://www.furaffinity.net/view/1/"));
    assert!(serves("https://furaffinity.net/"));
    assert!(!serves("https://d.furaffinity.net/art/x.png"));
    assert!(!serves("http://www.furaffinity.net/"));
    assert!(!serves("https://www.furaffinity.net.evil.test/"));
    assert!(serves(
        "https://rule34.xxx/index.php?page=favorites&s=view&id=1"
    ));
    assert!(!serves("https://api.rule34.xxx/index.php?page=dapi"));
    assert!(!serves("https://wimg.rule34.xxx/images/1.jpg"));
    assert!(!serves("https://rule34.xxx@evil.test/"));
}

#[test]
fn origin_keeps_scheme_and_host_only() {
    assert_eq!(
        super::origin("https://www.furaffinity.net/view/1/"),
        Some("https://www.furaffinity.net")
    );
    assert_eq!(
        super::origin("https://www.furaffinity.net"),
        Some("https://www.furaffinity.net")
    );
    assert_eq!(super::origin("http://www.furaffinity.net/"), None);
}

#[test]
fn cookie_domain_covers_the_site_without_www() {
    assert_eq!(
        super::cookie_domain("https://www.furaffinity.net/"),
        ".furaffinity.net"
    );
    assert_eq!(
        super::cookie_domain("https://furaffinity.net"),
        ".furaffinity.net"
    );
}

#[test]
fn cookie_pairs_skip_empty_entries() {
    let pairs: Vec<_> = super::cookie_pairs("a=one; b=two;; =x; c=").collect();
    assert_eq!(pairs, [("a", "one"), ("b", "two")]);
}
