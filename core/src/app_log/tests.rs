use super::*;

#[test]
fn clean_removes_what_a_report_must_not_carry() {
    for (message, secret) in [
        (
            "WebDAV answered 500 for https://me:pw@cloud.example/dav/a",
            "cloud.example",
        ),
        (
            "Cannot delete /home/ann/My Pics/a b.jpg: No such file",
            "My Pics",
        ),
        ("Cannot delete C:\\Users\\ann\\a.png: denied", "Users"),
        ("Cannot read Pics/holiday: denied", "holiday"),
        ("Saved holiday.png was refused", "holiday"),
        ("Host cloud.example answered 502", "cloud.example"),
        ("Tag \"blue_sky\" is unknown", "blue_sky"),
        ("api_key=abc123 refused", "abc123"),
        ("Cookie: a=b; sid=topsecret refused", "topsecret"),
        ("Authorization: Bearer topsecret", "topsecret"),
        ("Asked with login=ann refused", "ann"),
        ("Cannot read:/home/ann/secret words/a.jpg", "secret"),
        ("Cannot read '/home/ann/secret words/a.jpg'", "secret"),
        ("Mail ann@mail.example refused", "ann"),
        (
            "Cannot fetch 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
            "9f86d081",
        ),
    ] {
        assert!(
            !clean(message).contains(secret),
            "{message} → {}",
            clean(message)
        );
    }
}

#[test]
fn clean_keeps_what_explains_the_problem() {
    assert_eq!(
        clean("Automatic danbooru search: answered 502 after 1.5 s, 3 tries"),
        "Automatic danbooru search: answered 502 after 1.5 s, 3 tries"
    );
    assert_eq!(clean("one\ntwo"), "one two");
    assert_eq!(clean(&"x ".repeat(1000)).chars().count(), MAX_LINE_CHARS);
}

#[test]
fn the_log_stays_bounded_and_keeps_the_newest_lines() {
    let directory = tempfile::tempdir().unwrap();
    let line = format!("{}\n", "x".repeat(99));
    for _ in 0..3 * MAX_FILE_BYTES / 100 {
        append(directory.path(), &line).unwrap();
    }
    append(directory.path(), "newest\n").unwrap();
    for name in [FILE, OLDER_FILE] {
        assert!(fs::metadata(directory.path().join(name)).unwrap().len() <= MAX_FILE_BYTES);
    }
    let log = latest(directory.path()).unwrap();
    assert_eq!(log.lines().count(), MAX_REPORT_LINES);
    assert_eq!(log.lines().last(), Some("newest"));
}

#[test]
fn a_repeated_line_is_written_once_with_a_count() {
    let directory = tempfile::tempdir().unwrap();
    let mut repeats = Repeats {
        last: String::new(),
        count: 0,
    };
    for text in ["same", "same", "same", "other"] {
        write_unless_repeated(directory.path(), &mut repeats, text).unwrap();
    }
    let log = latest(directory.path()).unwrap();
    let lines: Vec<_> = log.lines().collect();
    assert_eq!(lines.len(), 3, "{log}");
    assert!(lines[0].ends_with(" UTC same"), "{log}");
    assert!(lines[1].ends_with("came 2 more times"), "{log}");
    assert!(lines[2].ends_with(" UTC other"), "{log}");
}

#[test]
fn an_unreadable_log_says_so_in_the_report() {
    let directory = tempfile::tempdir().unwrap();
    fs::create_dir(directory.path().join(FILE)).unwrap();
    assert!(report_log(directory.path()).starts_with("The log could not be read: "));
}

#[test]
fn a_window_diagnostic_is_not_labelled_an_error() {
    assert_eq!(
        window_line("[developer] Panel ends at 300px"),
        "[developer] Panel ends at 300px"
    );
    assert_eq!(window_line("boom"), "Window error: boom");
}

#[test]
fn the_log_stays_off_after_a_restart_until_turned_on() {
    let directory = tempfile::tempdir().unwrap();
    assert!(logging_kept_on(directory.path()));
    set_logging(Some(directory.path()), false).unwrap();
    assert!(!logging_kept_on(directory.path()));
    set_logging(Some(directory.path()), true).unwrap();
    assert!(logging_kept_on(directory.path()));
    set_logging(Some(directory.path()), true).unwrap();
}

#[test]
fn a_missing_log_reads_as_empty() {
    let directory = tempfile::tempdir().unwrap();
    assert_eq!(latest(directory.path()).unwrap(), "");
}
