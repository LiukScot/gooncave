//! The log folder is set once per process, so the test runs itself again in one process with
//! logs on and one with logs off.
use std::{env, fs, path::Path, process::Command};

use gooncave_core::app_log;

const DIRECTORY: &str = "GOONCAVE_TEST_LOG_DIRECTORY";

#[test]
fn with_logs_off_nothing_is_written_or_printed() {
    if let Some(directory) = env::var_os(DIRECTORY) {
        app_log::start(Path::new(&directory));
        gooncave_core::eprintln!("cannot read a file");
        std::thread::spawn(|| panic!("out of luck"))
            .join()
            .unwrap_err();
        return;
    }
    for on in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        if !on {
            fs::write(directory.path().join("log-off"), b"").unwrap();
        }
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "with_logs_off_nothing_is_written_or_printed",
                "--exact",
                "--nocapture",
            ])
            .env(DIRECTORY, directory.path())
            .output()
            .unwrap();
        assert!(output.status.success());
        let printed = String::from_utf8_lossy(&output.stderr);
        for line in ["cannot read a file", "out of luck"] {
            assert_eq!(printed.contains(line), on, "logs on: {on}, {printed}");
        }
        assert_eq!(directory.path().join("app.log").exists(), on);
    }
}
