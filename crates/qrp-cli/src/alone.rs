//! A test that changes what the whole process has (the open-file limit, the umask, the key store
//! of the secrets) runs in a process of its own: the tests of one binary run as threads of one
//! process under `cargo test`, and another test that opens a file meanwhile fails (旧Issue 1902).
//! Under `cargo nextest` every test has a process of its own and this only starts one more.

use std::process::Command;

/// Set in the process that runs the body.
const ALONE: &str = "QDS_TEST_ALONE";

/// Runs `body` in a new process of this test binary that runs only this test, and fails with
/// what that process printed when it fails. `module` is `module_path!()` of the test and
/// `name` its function's name; when this process is that new one, `body` runs here.
pub(crate) fn run(module: &str, name: &str, body: impl FnOnce()) {
    if std::env::var_os(ALONE).is_some() {
        body();
        return;
    }
    // `module_path!()` begins with the crate's name; the test harness's names do not.
    let path = module
        .split_once("::")
        .map_or(name.to_owned(), |(_, rest)| format!("{rest}::{name}"));
    let output = Command::new(std::env::current_exe().expect("this test binary"))
        .args(["--exact", &path, "--test-threads=1"])
        .env(ALONE, "1")
        .output()
        .expect("start this test binary again");
    let ran = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && ran.contains("1 passed"),
        "{path} alone: {}\n{ran}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}
