//! The operations of `qrp` end to end: each test installs dists made from this build's binary
//! into its own temporary `QRP_HOME` and runs the Service on a free port.

#[path = "common/consent.rs"]
mod consent;

use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

struct Env {
    dir: TempDir,
    port: u16,
}

impl Env {
    fn new() -> Env {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        Env {
            dir: consent::agreed_home(),
            port,
        }
    }

    /// A home that is not there yet: no data root, and so no consent (the CLI needs none).
    fn without_home() -> Env {
        let env = Env::new();
        fs::remove_dir_all(env.home()).unwrap();
        env
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// A dist directory holding this build's `qrp` binary and `BUILD_ID` = `build_id`.
    fn dist(&self, build_id: &str) -> PathBuf {
        let dist = self.dir.path().join(format!("dist-{build_id}"));
        fs::create_dir_all(&dist).unwrap();
        fs::copy(
            env!("CARGO_BIN_EXE_quantsdig"),
            dist.join(format!("quantsdig{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
        fs::write(dist.join("BUILD_ID"), format!("{build_id}\n")).unwrap();
        dist
    }

    /// Runs a binary this test has just copied (see `dist`). Another test thread may fork at
    /// the moment the copy was written, and the child holds the write descriptor until its
    /// own exec: starting the copy then fails with "Text file busy" (ETXTBSY, os error 26)
    /// for a few milliseconds, which is no failure of what the test checks (旧Issue 1937).
    /// That one error is tried again for a while; any other error says what it was and which
    /// binary it was for.
    fn run_copy(binary: &Path, args: &[&str]) -> Output {
        const TEXT_FILE_BUSY: i32 = 26;
        for _ in 0..200 {
            match Command::new(binary).args(args).output() {
                Err(error) if error.raw_os_error() == Some(TEXT_FILE_BUSY) => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Ok(output) => return output,
                Err(error) => panic!(
                    "could not start {} {args:?}: {:?} {error}",
                    binary.display(),
                    error.kind()
                ),
            }
        }
        panic!(
            "{} stayed \"Text file busy\" for 4 seconds",
            binary.display()
        )
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_in(args, &self.home(), None)
    }

    /// Runs `quantsdig` with `QRP_HOME` = `home` and the local app data folder (`LOCALAPPDATA`) =
    /// `local`, or none: a test never reads the folder of whoever runs it.
    fn run_in(&self, args: &[&str], home: &Path, local: Option<&Path>) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_quantsdig"));
        command
            .args(args)
            .env("QRP_HOME", home)
            .env("QRP_PORT", self.port.to_string());
        match local {
            Some(local) => command.env("LOCALAPPDATA", local),
            None => command.env_remove("LOCALAPPDATA"),
        };
        command.output().unwrap()
    }

    /// Runs `qrp` and returns its stdout, asserting success.
    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "qrp {args:?}: {}",
            describe(&output)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    /// Runs `qrp` and returns its stdout and stderr, asserting failure.
    fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(
            !output.status.success(),
            "qrp {args:?} succeeded: {}",
            describe(&output)
        );
        describe(&output)
    }

    fn releases(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.home().join("releases"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Env {
    /// Never leaves a Service behind, even when an assertion failed.
    fn drop(&mut self) {
        let _ = self.run(&["stop"]);
    }
}

fn describe(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn install_start_update_rollback_stop() {
    let env = Env::new();
    let a = env.dist("build-a");
    let b = env.dist("build-b");

    let installed = env.ok(&["install", path(&a)]);
    assert!(
        installed.starts_with("installed build build-a in "),
        "{installed}"
    );
    // The output says what to do next: start, then open the URL.
    assert!(
        installed.ends_with(
            "\nnext: run `quantsdig start`, then open the URL it prints and set up the data on the data settings screen (/setup)\n"
        ),
        "{installed}"
    );
    assert!(env.home().join("data").is_dir());
    env.ok(&["start"]);
    let doctor = env.ok(&["doctor"]);
    assert!(doctor.contains("ok   build: build-a"), "{doctor}");
    assert!(doctor.contains("ok   data plane: readable"), "{doctor}");
    // A build that has its providers says nothing about them.
    assert!(!doctor.contains("connectors:"), "{doctor}");
    // No live currency rates, no line about them; with minute lines of the log, one line of
    // counts, a warning where a rate could not be read.
    assert!(!doctor.contains("currency live rates"), "{doctor}");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let log = env.home().join("data/fx/log");
    std::fs::create_dir_all(&log).unwrap();
    let minute = |ago: i64, unreadable: u64| {
        let at = now - ago * 60_000;
        format!(
            "{{\"event\":\"fx_live\",\"minute\":{},\"unreadable\":{unreadable},\"late\":2,\"duplicate\":1}}\n",
            at - at.rem_euclid(60_000)
        )
    };
    let day = |ms: i64| qrp_data::Date(ms.div_euclid(86_400_000) as i32).to_string();
    let mut lines: std::collections::BTreeMap<String, String> = Default::default();
    for (ago, unreadable) in [(5, 0), (10, 3), (120, 9)] {
        lines
            .entry(day(now - ago * 60_000))
            .or_default()
            .push_str(&minute(ago, unreadable));
    }
    for (name, text) in lines {
        std::fs::write(log.join(format!("{name}.ndjson")), text).unwrap();
    }
    let doctor = env.ok(&["doctor"]);
    assert!(
        doctor.contains("warn currency live rates, last 60 minutes (2 minute lines): 3 not readable, 4 late, 2 repeated"),
        "{doctor}"
    );
    let status = env.ok(&["status"]);
    assert!(status.contains("current: build-a"), "{status}");
    assert!(status.contains("previous: none"), "{status}");
    assert!(
        status.contains("service: running (pid ")
            && status.contains(&format!("http://127.0.0.1:{})", env.port)),
        "{status}"
    );

    // The running Service is restarted with the new release.
    env.ok(&["update", path(&b)]);
    let doctor = env.ok(&["doctor"]);
    assert!(doctor.contains("ok   build: build-b"), "{doctor}");
    let status = env.ok(&["status"]);
    assert!(status.contains("current: build-b"), "{status}");
    assert!(status.contains("previous: build-a"), "{status}");

    env.ok(&["rollback"]);
    let doctor = env.ok(&["doctor"]);
    assert!(doctor.contains("ok   build: build-a"), "{doctor}");
    assert_eq!(env.releases(), ["build-a"]);

    env.ok(&["stop"]);
    let status = env.ok(&["status"]);
    assert!(status.contains("service: stopped"), "{status}");
    let doctor = env.fails(&["doctor"]);
    assert!(
        doctor.contains("FAIL running: the Service is not running (run `quantsdig start`)"),
        "{doctor}"
    );
    assert!(
        doctor.contains("FAIL build: not checked (no Service)"),
        "{doctor}"
    );
}

/// A dist made without the shipped providers (`scripts/make-dist.sh --without-connectors`)
/// carries `connectors-not-included.txt`; `doctor` says which are not in, as a line that is not
/// a check, and the Service runs and lists no provider that is not there.
#[test]
fn doctor_says_which_connectors_a_dist_made_without_them_lacks() {
    let env = Env::new();
    let dist = env.dist("build-bare");
    fs::write(
        dist.join("connectors-not-included.txt"),
        "connectors not included: gmo-fx, gmo-coin\n",
    )
    .unwrap();
    env.ok(&["install", path(&dist)]);
    env.ok(&["start"]);
    let doctor = env.ok(&["doctor"]);
    assert!(doctor.contains("ok   build: build-bare"), "{doctor}");
    assert!(
        doctor.contains("info connectors: not included in this build (gmo-fx, gmo-coin)\n"),
        "{doctor}"
    );
    // A file of another shape says nothing (it is not a line this build wrote).
    fs::write(
        env.home()
            .join("releases/build-bare/connectors-not-included.txt"),
        "something else\n",
    )
    .unwrap();
    assert!(!env.ok(&["doctor"]).contains("connectors:"));
    env.ok(&["stop"]);
}

/// A dist made with `--connectors-dir` carries `connectors.json`; `doctor` names the connectors and
/// their versions, as a line that is not a check. A file of another shape says nothing.
#[test]
fn doctor_names_the_connectors_a_dist_was_made_with() {
    let env = Env::new();
    let dist = env.dist("build-ext");
    fs::write(
        dist.join("connectors.json"),
        r#"{"host_build":"abc","connectors":[{"name":"gmo-fx","version":"0.7.1"},{"name":"gmo-coin","version":"0.4.0"}]}"#,
    )
    .unwrap();
    env.ok(&["install", path(&dist)]);
    env.ok(&["start"]);
    let doctor = env.ok(&["doctor"]);
    assert!(doctor.contains("ok   build: build-ext"), "{doctor}");
    assert!(
        doctor.contains(
            "info connectors: gmo-fx 0.7.1, gmo-coin 0.4.0 (built from the sources given with --connectors-dir)\n"
        ),
        "{doctor}"
    );
    let record = env.home().join("releases/build-ext/connectors.json");
    for other in [
        "not json",
        r#"{"connectors":[]}"#,
        r#"{"connectors":[{"name":"gmo-fx"}]}"#,
    ] {
        fs::write(&record, other).unwrap();
        assert!(!env.ok(&["doctor"]).contains("connectors:"), "{other}");
    }
    env.ok(&["stop"]);
}

/// The names before the rename go on working (docs/spec/runtime.md §0): a release made
/// before it (only `qrp`, the binary itself) is updated from and rolled back to; `qrp` of a
/// later dist runs `quantsdig` beside it; `QUANTSDIG_HOME` and `QUANTSDIG_PORT` are read as
/// `QRP_HOME` and `QRP_PORT` are, and the two names may not disagree.
#[test]
fn the_old_command_and_variable_names_still_work() {
    let env = Env::new();
    let suffix = std::env::consts::EXE_SUFFIX;
    // A dist of before the rename: this build's binary under the old name only.
    let old = env.dir.path().join("dist-old");
    fs::create_dir_all(&old).unwrap();
    fs::copy(
        env!("CARGO_BIN_EXE_quantsdig"),
        old.join(format!("qrp{suffix}")),
    )
    .unwrap();
    fs::write(old.join("BUILD_ID"), "build-old\n").unwrap();
    // A dist of after it: the binary, and the alias under the old name.
    let new = env.dist("build-new");
    fs::copy(env!("CARGO_BIN_EXE_qrp"), new.join(format!("qrp{suffix}"))).unwrap();

    env.ok(&["install", path(&old)]);
    env.ok(&["start"]);
    assert!(env.ok(&["status"]).contains("build-old"));
    env.ok(&["update", path(&new)]);
    let status = env.ok(&["status"]);
    assert!(status.contains("current: build-new"), "{status}");
    assert!(status.contains("running"), "{status}");

    // The alias of the installed release, with the variables' new names.
    let alias = env
        .home()
        .join("releases")
        .join("build-new")
        .join(format!("qrp{suffix}"));
    let by_alias = |vars: &[(&str, String)], args: &[&str]| {
        let mut command = Command::new(&alias);
        command
            .args(args)
            .env_remove("QRP_HOME")
            .env_remove("QRP_PORT");
        for (name, value) in vars {
            command.env(name, value);
        }
        command.output().unwrap()
    };
    let home = env.home().display().to_string();
    let port = env.port.to_string();
    let output = by_alias(
        &[
            ("QUANTSDIG_HOME", home.clone()),
            ("QUANTSDIG_PORT", port.clone()),
        ],
        &["status"],
    );
    assert!(output.status.success(), "{}", describe(&output));
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("current: build-new"),
        "{}",
        describe(&output)
    );
    assert_eq!(
        String::from_utf8(by_alias(&[], &["help"]).stdout).unwrap(),
        env.ok(&["help"])
    );
    // Two names, two values: neither home is touched.
    let output = by_alias(
        &[
            ("QUANTSDIG_HOME", home.clone()),
            ("QRP_HOME", format!("{home}-other")),
        ],
        &["status"],
    );
    assert!(!output.status.success());
    assert!(
        describe(&output).contains("QUANTSDIG_HOME and QRP_HOME are both set and differ"),
        "{}",
        describe(&output)
    );
    // The same value under both names is no conflict.
    let output = by_alias(
        &[
            ("QUANTSDIG_HOME", home.clone()),
            ("QRP_HOME", home.clone()),
            ("QRP_PORT", port),
        ],
        &["status"],
    );
    assert!(output.status.success(), "{}", describe(&output));

    // Back to the release of before the rename: started from its `qrp`.
    env.ok(&["rollback"]);
    let status = env.ok(&["status"]);
    assert!(status.contains("current: build-old"), "{status}");
    assert!(status.contains("running"), "{status}");
}

#[test]
fn mcp_is_in_the_usage_and_its_help_is_the_help() {
    let env = Env::new();
    // An unknown operation answers with the usage, and the usage names `mcp` and its two options.
    let usage = env.fails(&["no-such-operation"]);
    assert!(
        usage.contains("mcp [--read-only | --with-install]"),
        "{usage}"
    );
    // `quantsdig mcp --help` answers with the help (it does not wait for MCP on stdin), which says how to
    // register `quantsdig mcp --read-only`.
    for arg in ["--help", "-h", "help"] {
        let help = env.ok(&["mcp", arg]);
        assert!(help.starts_with("usage: quantsdig <operation>\n"), "{help}");
        assert!(
            help.contains("`quantsdig mcp --read-only` serves only"),
            "{help}"
        );
    }
}

#[test]
fn help_says_what_each_operation_does() {
    let env = Env::new();
    for arg in ["help", "--help", "-h"] {
        // No home is needed to read the help.
        let help = env.ok(&[arg]);
        assert!(help.starts_with("usage: quantsdig <operation>\n"), "{help}");
        // The way in comes before the reference: install, start, status, in that order.
        let way_in = help.find("getting started").expect(&help);
        let reference = help.find("\noperations (also served").expect(&help);
        assert!(way_in < reference, "{help}");
        let steps: Vec<usize> = [
            "quantsdig install ",
            "quantsdig start ",
            "quantsdig status ",
        ]
        .iter()
        .map(|step| help[way_in..].find(step).expect(step) + way_in)
        .collect();
        assert!(
            steps.windows(2).all(|w| w[0] < w[1]) && steps[2] < reference,
            "{help}"
        );
        for op in [
            "install <dist-dir>",
            "update <dist-dir>",
            "rollback",
            "start",
            "stop",
            "status",
            "doctor",
        ] {
            assert!(help.contains(&format!("\n  {op}\n      ")), "{op}: {help}");
        }
        assert!(help.contains("QRP_HOME"), "{help}");
        assert!(help.contains("\n  relayout-data-plane\n      "), "{help}");
        assert!(help.contains("\n  build-derived-store\n      "), "{help}");
        assert!(
            help.contains("\n  seal-data-plane <on | off | status>\n      "),
            "{help}"
        );
        assert!(
            help.contains("\n  move-series [--dry-run | --back]\n      "),
            "{help}"
        );
        assert!(
            help.contains("\n  qql-tried <check | rebuild>\n      "),
            "{help}"
        );
        assert!(
            help.contains("\n  autostart <on | off | status>\n      "),
            "{help}"
        );
        // The provider commands that take a series in are in the help, not only in the usage of a wrong call.
        assert!(
            help.contains("| history <name> ")
                && help.contains("| data <name> [<dataset> [--period-from <period>]"),
            "{help}"
        );
        assert!(
            help.contains("\n  provider status [<name>] | doctor <name>"),
            "{help}"
        );
    }
    let usage = env.fails(&["versoin"]);
    assert!(
        usage.contains("`quantsdig help` says what each does"),
        "{usage}"
    );
}

/// `version` says the build of the dist the binary runs from, and says so when it runs from
/// no dist (a development build has no `BUILD_ID` beside it).
#[test]
fn version_says_the_build_of_the_dist_it_runs_from() {
    let env = Env::new();
    let dist = env.dist("build-v1");
    let binary = dist.join(format!("quantsdig{}", std::env::consts::EXE_SUFFIX));
    for arg in ["version", "--version", "-V"] {
        let output = Env::run_copy(&binary, &[arg]);
        assert!(output.status.success(), "{arg}: {}", describe(&output));
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(text, "Quants Dig Studio (quantsdig) build build-v1\n");
    }
    let outside = env.ok(&["version"]);
    assert!(outside.contains("not a dist build"), "{outside}");
}

/// `autostart` reads and writes the user's LaunchAgents; this test points HOME at an empty
/// directory and runs only the arguments that load nothing into launchd.
#[test]
fn autostart_says_off_without_an_agent_and_refuses_an_unknown_mode() {
    let env = Env::new();
    let user_home = env.dir.path().join("user-home");
    fs::create_dir_all(&user_home).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .args(args)
            .env("QRP_HOME", env.home())
            .env("HOME", &user_home)
            .output()
            .unwrap()
    };
    let output = run(&["autostart", "status"]);
    if cfg!(target_os = "macos") {
        assert!(output.status.success(), "{}", describe(&output));
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(
            text.starts_with("autostart: off (com.quantsdig.service."),
            "{text}"
        );
        let output = run(&["autostart", "wat"]);
        assert!(!output.status.success());
        assert!(
            describe(&output).contains("usage: quantsdig autostart <on | off | status>"),
            "{}",
            describe(&output)
        );
        assert!(!user_home.join("Library").exists());
    } else {
        assert!(!output.status.success());
        assert!(
            describe(&output).contains("macOS only"),
            "{}",
            describe(&output)
        );
    }
}

/// What `update` compares is the `BUILD_ID` and nothing in the dist (runtime.md 1.1): the same id
/// with other connectors is "already current" and the home keeps the first ones; another id
/// brings the other connectors, and `rollback` brings the first ones back. A dist is made from a
/// host tree and connectors that are built beside it, so the same host commit can be made twice
/// with other connectors (a connector fixed and not told by a new commit of the host tree); the
/// process that hands a dist out stops that (scripts/dist-check.mjs `--ledger`).
#[test]
fn the_same_build_id_with_other_connectors_is_not_an_update_and_another_id_is() {
    let env = Env::new();
    let connector = |dist: &Path, text: &str| {
        fs::write(
            dist.join(format!(
                "qrp-provider-gmo-fx{}",
                std::env::consts::EXE_SUFFIX
            )),
            text,
        )
        .unwrap();
        fs::create_dir_all(dist.join("plugins/gmo-fx")).unwrap();
        fs::write(dist.join("plugins/gmo-fx/provider.json"), text).unwrap();
    };
    let installed = |id: &str| {
        fs::read_to_string(env.home().join("releases").join(id).join(format!(
            "qrp-provider-gmo-fx{}",
            std::env::consts::EXE_SUFFIX
        )))
        .unwrap()
    };
    let a = env.dist("a");
    connector(&a, "connector A");
    env.ok(&["install", path(&a)]);
    assert_eq!(installed("a"), "connector A");

    // The same id, the connector built again from other sources (B).
    connector(&a, "connector B");
    let same = env.fails(&["update", path(&a)]);
    assert!(same.contains("already current"), "{same}");
    assert_eq!(
        installed("a"),
        "connector A",
        "the home keeps the connector it has"
    );
    assert_eq!(env.releases(), ["a"]);

    // Another id (the host's tree has a new commit) brings it; rollback gives the first back.
    let b = env.dist("b");
    connector(&b, "connector B");
    env.ok(&["update", path(&b)]);
    assert_eq!(installed("b"), "connector B");
    let status = env.ok(&["status"]);
    assert!(status.contains("current: b\nprevious: a\n"), "{status}");
    env.ok(&["rollback"]);
    let status = env.ok(&["status"]);
    assert!(status.contains("current: a\n"), "{status}");
    assert_eq!(
        installed("a"),
        "connector A",
        "back on the first build with its own connector"
    );
}

#[test]
fn update_keeps_one_previous_and_rollback_goes_back_once() {
    let env = Env::new();
    env.ok(&["install", path(&env.dist("a"))]);
    env.ok(&["update", path(&env.dist("b"))]);
    env.ok(&["update", path(&env.dist("c"))]);
    assert_eq!(env.releases(), ["b", "c"]);
    let status = env.ok(&["status"]);
    assert!(status.contains("current: c\nprevious: b\n"), "{status}");

    env.ok(&["rollback"]);
    let status = env.ok(&["status"]);
    assert!(status.contains("current: b\nprevious: none\n"), "{status}");
    let second = env.fails(&["rollback"]);
    assert!(second.contains("no previous build"), "{second}");
    let status = env.ok(&["status"]);
    assert!(status.contains("current: b\n"), "{status}");
}

/// A home that was never installed says so for every operation that needs one, with the same
/// guidance as `status` and `doctor`, and not as a lock file that cannot be opened.
#[test]
fn operations_on_a_home_never_installed_say_to_install() {
    for env in [Env::without_home(), Env::new()] {
        let dist = env.dist("a");
        for args in [
            vec!["start"],
            vec!["stop"],
            vec!["status"],
            vec!["update", path(&dist)],
            vec!["rollback"],
        ] {
            let said = env.fails(&args);
            assert!(
                said.contains("not installed in") && said.contains("quantsdig install <dist-dir>"),
                "{args:?}: {said}"
            );
            assert!(!said.contains("ops.lock"), "{args:?}: {said}");
        }
        // Refusing does not lay out a half-installed home: the install after it is the first.
        assert!(!env.home().join("run").exists());
        env.ok(&["install", path(&dist)]);
    }
}

/// A shell that is not the desktop app's (`QUANTSDIG_HOME` unset, so the home is `.qrp-rs`) looks in a
/// folder that is no home, while the app's own home is elsewhere: every operation says which home it
/// looked in and where the app's is, and does not offer `quantsdig install`, which would make a second
/// home. Nothing is made in the folder looked in.
#[test]
fn a_home_that_is_not_the_apps_says_where_the_apps_home_is_and_not_to_install() {
    let env = Env::without_home();
    let local = env.dir.path().join("local");
    let app_home = local.join("io.github.quantsdig.studio").join("home");
    fs::create_dir_all(&app_home).unwrap();
    let dist = env.dist("a");
    let other = env.home();
    for args in [
        vec!["start"],
        vec!["stop"],
        vec!["status"],
        vec!["doctor"],
        vec!["update", path(&dist)],
        vec!["rollback"],
        vec!["provider", "status"],
    ] {
        let output = env.run_in(&args, &other, Some(&local));
        assert!(!output.status.success(), "{args:?}: {}", describe(&output));
        let said = describe(&output);
        assert!(
            said.contains(&other.display().to_string())
                && said.contains(&app_home.display().to_string())
                && said.contains("QUANTSDIG_HOME")
                && said.contains("終了"),
            "{args:?}: {said}"
        );
        assert!(
            !said.contains("(run `quantsdig install"),
            "{args:?}: {said}"
        );
    }
    // The app's own home, named by `QUANTSDIG_HOME`, is no other home: nothing is said of one.
    let output = env.run_in(&["status"], &app_home, Some(&local));
    let said = describe(&output);
    assert!(
        said.contains("not installed in") && !said.contains("終了"),
        "{said}"
    );
    assert!(!other.exists(), "looking made nothing");
}

/// `stop` that finds no Service says which home it looked in, so that "not running" is not read as
/// "stopped" when it looked in the wrong one; it adds where the app's home is only when there is one
/// elsewhere. It still succeeds.
#[test]
fn stop_that_finds_no_service_says_which_home_it_looked_in() {
    let env = Env::new();
    fs::create_dir_all(env.home().join("run")).unwrap();
    let said = String::from_utf8(env.run(&["stop"]).stdout).unwrap();
    assert_eq!(
        said,
        format!(
            "the Service is not running (looked in {})\n",
            env.home().display()
        )
    );
    let local = env.dir.path().join("local");
    let app_home = local.join("io.github.quantsdig.studio").join("home");
    fs::create_dir_all(&app_home).unwrap();
    let output = env.run_in(&["stop"], &env.home(), Some(&local));
    assert!(output.status.success(), "{}", describe(&output));
    let said = describe(&output);
    assert!(
        said.contains(&format!("looked in {}", env.home().display()))
            && said.contains(&app_home.display().to_string())
            && said.contains("終了"),
        "{said}"
    );
}

#[test]
fn start_twice_fails() {
    let env = Env::new();
    env.ok(&["install", path(&env.dist("a"))]);
    env.ok(&["start"]);
    let second = env.fails(&["start"]);
    assert!(second.contains("already running"), "{second}");
    env.ok(&["doctor"]);
    env.ok(&["stop"]);
}

/// A second home started on the port another Service of the same build already serves: the
/// new Service cannot bind, and `start` says that it exited, pointing at the log that names the
/// port, not at a missing pid file.
#[test]
fn start_on_a_port_in_use_says_the_service_exited() {
    let first = Env::new();
    first.ok(&["install", path(&first.dist("a"))]);
    first.ok(&["start"]);
    let second = Env {
        dir: consent::agreed_home(),
        port: first.port,
    };
    second.ok(&["install", path(&second.dist("a"))]);
    for _ in 0..10 {
        let refused = second.fails(&["start"]);
        assert!(
            refused.contains("exited during startup") && !refused.contains("service.pid"),
            "{refused}"
        );
        let log = fs::read_to_string(second.home().join("logs/service.log")).unwrap();
        // Windows says it in the language of the machine, with the number after it
        // (WSAEADDRINUSE, 10048): the number is what is looked for there.
        assert!(
            log.contains("Address already in use") || log.contains("(os error 10048)"),
            "{log}"
        );
    }
    first.ok(&["doctor"]);
}

#[test]
fn stop_when_not_running_succeeds() {
    let env = Env::new();
    env.ok(&["install", path(&env.dist("a"))]);
    let stop = env.ok(&["stop"]);
    assert!(stop.contains("not running"), "{stop}");
}

#[test]
fn status_shows_when_the_daily_fetch_runs_next() {
    let env = Env::new();
    env.ok(&["install", path(&env.dist("a"))]);
    let daily = |json: serde_json::Value| {
        fs::write(env.home().join("data/daily.json"), json.to_string()).unwrap();
    };
    daily(serde_json::json!({"enabled": false}));
    let status = env.ok(&["status"]);
    assert!(
        status.contains("\ndaily fetch: off (turn it on on the data settings screen, /setup)\n"),
        "{status}"
    );

    // When it runs (today or tomorrow at 19:00 JST, or now) depends on the clock; the dates
    // are checked by the unit test of `daily::next_run`.
    daily(serde_json::json!({"enabled": true, "start": "2024-01-04"}));
    let line = |status: &str| {
        status
            .lines()
            .find(|line| line.starts_with("daily fetch: "))
            .unwrap()
            .to_owned()
    };
    let status = env.ok(&["status"]);
    let stopped = line(&status);
    assert!(
        stopped.starts_with("daily fetch: on, next run ")
            && stopped.contains(" 19:00 JST")
            && stopped.ends_with("; it runs only while the Service runs (`quantsdig start`)"),
        "{status}"
    );
    env.ok(&["start"]);
    let status = env.ok(&["status"]);
    let running = line(&status);
    assert!(
        running.starts_with("daily fetch: on, next run ")
            && (running.ends_with(" 19:00 JST") || running.ends_with(" 19:00 JST)")),
        "{status}"
    );
}

#[test]
fn status_shows_the_daily_compute_and_the_automatic_retry_of_a_failed_task() {
    let env = Env::new();
    env.ok(&["install", path(&env.dist("a"))]);
    let daily = |json: serde_json::Value| {
        fs::write(env.home().join("data/daily.json"), json.to_string()).unwrap();
    };
    // Off: no compute line.
    daily(serde_json::json!({"enabled": false}));
    assert!(!env.ok(&["status"]).contains("daily compute"));
    let compute = |status: &str| {
        status
            .lines()
            .find(|line| line.starts_with("daily compute: "))
            .unwrap()
            .to_owned()
    };
    daily(serde_json::json!({"enabled": true, "start": "2024-01-04"}));
    assert_eq!(
        compute(&env.ok(&["status"])),
        "daily compute: from 01:00 JST after the fetched day; last none yet"
    );
    daily(
        serde_json::json!({"enabled": true, "start": "2024-01-04", "compute_hour_jst": 5,
        "compute": {"day": "2026-11-06", "at": "2026-11-06T20:00:00Z", "outcome": "DONE", "attempts": 1}}),
    );
    assert_eq!(
        compute(&env.ok(&["status"])),
        "daily compute: from 05:00 JST after the fetched day; last 2026-11-06 DONE (attempt 1) at 2026-11-06T20:00:00Z"
    );
    // A failed one: the next try (retry_at 2026-11-07T01:30:00Z is 10:30 JST), then given up.
    daily(serde_json::json!({"enabled": true, "start": "2024-01-04",
        "compute": {"day": "2026-11-06", "at": "2026-11-06T20:00:00Z", "outcome": "DERIVED_FAILED",
                    "attempts": 1, "retry_at": 1_794_015_000}}));
    assert_eq!(
        compute(&env.ok(&["status"])),
        "daily compute: from 01:00 JST after the fetched day; last 2026-11-06 DERIVED_FAILED (attempt 1) at 2026-11-06T20:00:00Z, next try 2026-11-07 10:30 JST"
    );
    daily(serde_json::json!({"enabled": true, "start": "2024-01-04",
        "compute": {"day": "2026-11-06", "at": "2026-11-06T22:00:00Z", "outcome": "DERIVED_FAILED",
                    "attempts": 3}}));
    assert!(
        compute(&env.ok(&["status"]))
            .ends_with("(attempt 3) at 2026-11-06T22:00:00Z, given up for this day")
    );
    // A failed daily task waiting for its automatic retry names the time, not the resume.
    let queue = serde_json::json!({"tasks": [
        {"id": 1, "source": "jquants", "from": "2026-11-06", "to": "2026-11-06", "state": "FAILED",
         "origin": "DAILY", "reason": "JQUANTS_HTTP_503", "finished_at": "2026-11-06T10:00:00Z",
         "retry_at": "2026-11-06T10:05:00Z"},
    ]});
    fs::write(env.home().join("data/queue.json"), queue.to_string()).unwrap();
    let status = env.ok(&["status"]);
    assert!(
        status.contains("failed #1 jquants 2026-11-06..2026-11-06: JQUANTS_HTTP_503 at 2026-11-06T10:00:00Z, nothing published yet; retries by itself at 2026-11-06T10:05:00Z (retry 1)\n"),
        "{status}"
    );
}

/// `quantsdig status | head` reads a few lines and closes the pipe: the CLI ends quietly.
#[test]
fn a_closed_stdout_ends_quietly() {
    let env = Env::new();
    env.ok(&["install", path(&env.dist("a"))]);
    for args in [&["status"][..], &["help"][..]] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let output = Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .args(args)
            .env("QRP_HOME", env.home())
            .stdout(writer)
            .stderr(std::process::Stdio::piped())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "qrp {args:?}: {}",
            describe(&output)
        );
        assert!(
            output.stderr.is_empty(),
            "qrp {args:?}: {}",
            describe(&output)
        );
    }
}

#[test]
fn install_refuses_an_installed_home_and_an_invalid_dist() {
    let env = Env::new();
    let not_installed = env.fails(&["status"]);
    assert!(not_installed.contains("not installed"), "{not_installed}");
    let bad = env.dist("x");
    fs::write(bad.join("BUILD_ID"), "../escape\n").unwrap();
    env.fails(&["install", path(&bad)]);
    // A binary that does not run is refused here, not at the first `start`; nothing is installed.
    let broken = env.dist("broken");
    fs::write(
        broken.join(format!("quantsdig{}", std::env::consts::EXE_SUFFIX)),
        "not a program",
    )
    .unwrap();
    let refused = env.fails(&["install", path(&broken)]);
    assert!(refused.contains("binary of"), "{refused}");
    assert!(!env.home().join("releases/broken").exists());
    env.ok(&["install", path(&env.dist("a"))]);
    let again = env.fails(&["install", path(&env.dist("b"))]);
    assert!(again.contains("already installed"), "{again}");
    let same = env.fails(&["update", path(&env.dist("a"))]);
    assert!(same.contains("already current"), "{same}");
}

/// A `quantsdig mcp` process driven over its stdin / stdout, one JSON-RPC message per line.
struct Mcp {
    child: std::process::Child,
    stdout: std::io::BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl Mcp {
    fn spawn(env: &Env) -> Mcp {
        Mcp::spawn_with(env, &[])
    }

    fn spawn_with(env: &Env, flags: &[&str]) -> Mcp {
        let mut child = Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .arg("mcp")
            .args(flags)
            .env("QRP_HOME", env.home())
            .env("QRP_PORT", env.port.to_string())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = std::io::BufReader::new(child.stdout.take().unwrap());
        Mcp {
            child,
            stdout,
            next_id: 0,
        }
    }

    fn send(&mut self, message: &serde_json::Value) {
        use std::io::Write;
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        use std::io::BufRead;
        self.next_id += 1;
        let id = self.next_id;
        self.send(
            &serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        );
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let response: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], id, "{response}");
        response
    }

    /// Calls a tool and returns its text and `isError`.
    fn call(&mut self, name: &str, arguments: serde_json::Value) -> (String, bool) {
        let response = self.request(
            "tools/call",
            serde_json::json!({"name": name, "arguments": arguments}),
        );
        let result = &response["result"];
        (
            result["content"][0]["text"].as_str().unwrap().to_owned(),
            result["isError"].as_bool().unwrap(),
        )
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

#[test]
fn mcp_read_only_serves_only_the_tools_that_read() {
    let env = Env::new();
    let mut mcp = Mcp::spawn_with(&env, &["--read-only"]);
    let list = mcp.request("tools/list", serde_json::json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    let mut names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "doctor",
            "feature_list",
            "handbook_read",
            "handbook_search",
            "qql_chart",
            "qql_examples",
            "qql_results",
            "qql_run",
            "qql_window",
            "status",
            "strategy_check",
            "strategy_details",
            "strategy_diff",
            "strategy_list",
            "strategy_preview"
        ]
    );
    assert!(
        tools
            .iter()
            .all(|t| t["annotations"]["readOnlyHint"] == true)
    );
    // A tool that changes something is not run, even when called by name.
    for name in [
        "stop",
        "update",
        "strategy_save",
        "strategy_delete",
        "feature_save",
        "part_save",
    ] {
        let response = mcp.request(
            "tools/call",
            serde_json::json!({"name": name, "arguments": {}}),
        );
        let message = response["error"]["message"].as_str().unwrap();
        assert!(message.contains("--read-only"), "{response}");
    }
    // A read-only tool runs as without the flag (here: nothing is installed yet).
    let (text, is_error) = mcp.call("status", serde_json::json!({}));
    assert!(is_error && text.contains("not installed"), "{text}");
    // The QQL examples need no Service, and `kind` keeps only that kind's.
    let (text, is_error) = mcp.call("qql_examples", serde_json::json!({"kind": "portfolio"}));
    assert!(!is_error, "{text}");
    let examples: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(
        examples["how_to_answer"]
            .as_str()
            .unwrap()
            .contains("page_url")
    );
    // The guide for choosing a kind stays with every kind.
    assert!(
        examples["which_query"]
            .as_str()
            .unwrap()
            .contains("`instruments`")
    );
    assert!(
        examples["exit_values"]
            .as_str()
            .unwrap()
            .contains("position.snap")
    );
    let kinds: Vec<&str> = examples["examples"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert!(
        !kinds.is_empty() && kinds.iter().all(|k| *k == "portfolio"),
        "{kinds:?}"
    );
    // A skill's text for a client that does not load skills: the SKILL.md itself.
    let (text, is_error) = mcp.call("qql_examples", serde_json::json!({"skill": "qql-fx"}));
    assert!(!is_error, "{text}");
    let skill: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(
        skill["skill"]
            .as_str()
            .unwrap()
            .starts_with("---\nname: qql-fx\n"),
        "{text}"
    );
    for refused in [
        serde_json::json!({"skill": "nothing"}),
        serde_json::json!({"skill": "qql-fx", "kind": "fx_trial"}),
    ] {
        let (text, is_error) = mcp.call("qql_examples", refused);
        assert!(is_error && text.contains("qql-start"), "{text}");
    }
    let (text, is_error) = mcp.call("qql_examples", serde_json::json!({"kind": "sql"}));
    assert!(
        is_error && text.contains("search, feature, condition, instruments, portfolio, fx_search, fx_trial, fx_trial_pairs, fx_trial_vary"),
        "{text}"
    );
}

#[test]
fn mcp_serves_the_same_seven_operations() {
    let env = Env::new();
    // Without the flag, `install` and `update` (they run the binary of the directory they are
    // given) are neither listed nor run.
    let mut plain = Mcp::spawn(&env);
    let list = plain.request("tools/list", serde_json::json!({}));
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(
        !names.contains(&"install") && !names.contains(&"update"),
        "{names:?}"
    );
    assert!(
        names.contains(&"rollback") && names.contains(&"status"),
        "{names:?}"
    );
    for name in ["install", "update"] {
        let response = plain.request(
            "tools/call",
            serde_json::json!({"name": name, "arguments": {"dist_dir": path(&env.dist("a"))}}),
        );
        let message = response["error"]["message"].as_str().unwrap();
        assert!(message.contains("--with-install"), "{response}");
    }
    assert!(env.fails(&["status"]).contains("not installed"));
    drop(plain);
    let mut mcp = Mcp::spawn_with(&env, &["--with-install"]);

    let init = mcp.request(
        "initialize",
        serde_json::json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"},
        }),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18", "{init}");
    assert!(
        init["result"]["capabilities"]["tools"].is_object(),
        "{init}"
    );
    // The skills (runtime.md §1.3): declared as an extension, listed, and read as resources.
    let capabilities = &init["result"]["capabilities"];
    assert!(capabilities["resources"].is_object(), "{init}");
    assert_eq!(
        capabilities["extensions"]["io.modelcontextprotocol/skills"],
        serde_json::json!({}),
        "{init}"
    );
    mcp.send(&serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let skills = mcp.request("skills/list", serde_json::json!({}));
    let first = &skills["result"]["skills"][0];
    assert_eq!(first["uri"], "skill://qql-start/SKILL.md", "{skills}");
    let read = mcp.request("resources/read", serde_json::json!({"uri": first["uri"]}));
    let text = read["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("---\nname: qql-start\n"), "{read}");
    assert_eq!(first["resources"][0]["size"], text.len());
    let got = mcp.request("skills/get", serde_json::json!({"uri": first["uri"]}));
    assert_eq!(got["result"]["skill"], *first, "{got}");
    let listed = mcp.request("resources/list", serde_json::json!({}));
    assert_eq!(
        listed["result"]["resources"].as_array().unwrap().len(),
        skills["result"]["skills"].as_array().unwrap().len()
    );
    let unknown = mcp.request(
        "resources/read",
        serde_json::json!({"uri": "skill://nothing/SKILL.md"}),
    );
    assert_eq!(unknown["error"]["code"], -32602, "{unknown}");

    let list = mcp.request("tools/list", serde_json::json!({}));
    let mut names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    names.sort();
    // The 7 operations, and the Strategy exploration tools (tests/mcp_strategy.rs).
    assert_eq!(
        names,
        [
            "doctor",
            "feature_list",
            "feature_save",
            "handbook_read",
            "handbook_search",
            "install",
            "part_save",
            "qql_cancel",
            "qql_chart",
            "qql_examples",
            "qql_results",
            "qql_run",
            "qql_sweep",
            "qql_window",
            "rollback",
            "start",
            "status",
            "stop",
            "strategy_check",
            "strategy_delete",
            "strategy_details",
            "strategy_diff",
            "strategy_list",
            "strategy_preview",
            "strategy_save",
            "update"
        ]
    );

    // Each tool says whether it only reads, so a client can run status / doctor unprompted.
    let tools = list["result"]["tools"].as_array().unwrap();
    let hint = |name: &str, key: &str| {
        tools.iter().find(|t| t["name"] == name).unwrap()["annotations"][key]
            .as_bool()
            .unwrap()
    };
    assert!(hint("status", "readOnlyHint") && hint("doctor", "readOnlyHint"));
    assert!(!hint("start", "readOnlyHint") && !hint("start", "destructiveHint"));
    assert!(hint("update", "destructiveHint") && hint("stop", "destructiveHint"));
    let install = tools.iter().find(|t| t["name"] == "install").unwrap();
    assert!(
        install["description"]
            .as_str()
            .unwrap()
            .contains("use update"),
        "{install}"
    );

    // Wrong arguments are a tool error the caller can correct, naming what was wrong.
    let (text, is_error) = mcp.call("install", serde_json::json!({"dist": "/tmp/x"}));
    assert!(is_error);
    assert_eq!(
        text,
        "quantsdig: install takes only `dist_dir` (the dist directory); unexpected: dist\n"
    );
    let (text, is_error) = mcp.call("install", serde_json::json!({}));
    assert!(is_error);
    assert!(
        text.starts_with("quantsdig: install needs `dist_dir`"),
        "{text}"
    );
    let (text, is_error) = mcp.call("status", serde_json::json!({"verbose": true}));
    assert!(is_error);
    assert_eq!(
        text,
        "quantsdig: status takes no arguments; unexpected: verbose\n"
    );

    // A failing operation is an error result carrying the CLI's message.
    let (text, is_error) = mcp.call("status", serde_json::json!({}));
    assert!(is_error);
    assert_eq!(text, env.fails(&["status"]));

    let (text, is_error) = mcp.call(
        "install",
        serde_json::json!({"dist_dir": path(&env.dist("a"))}),
    );
    assert!(!is_error, "{text}");
    assert!(text.contains("installed build a"), "{text}");
    let (text, is_error) = mcp.call("start", serde_json::json!({}));
    assert!(!is_error, "{text}");

    let (text, is_error) = mcp.call("status", serde_json::json!({}));
    assert!(!is_error, "{text}");
    assert_eq!(
        without_free_disk(&text),
        without_free_disk(&env.ok(&["status"]))
    );
    let (text, is_error) = mcp.call("doctor", serde_json::json!({}));
    assert!(!is_error, "{text}");
    assert_eq!(
        without_free_disk(&text),
        without_free_disk(&env.ok(&["doctor"]))
    );

    let (text, is_error) = mcp.call("stop", serde_json::json!({}));
    assert!(!is_error, "{text}");
    let (text, is_error) = mcp.call("doctor", serde_json::json!({}));
    assert!(is_error);
    assert_eq!(
        without_free_disk(&text),
        without_free_disk(&env.fails(&["doctor"]))
    );

    let unknown = mcp.request(
        "tools/call",
        serde_json::json!({"name": "version", "arguments": {}}),
    );
    assert_eq!(unknown["error"]["code"], -32602, "{unknown}");
    assert!(
        unknown["error"]["message"]
            .as_str()
            .unwrap()
            .contains("install, update, rollback, start, stop, status, doctor"),
        "{unknown}"
    );
}

/// Writes the data root's Queue with one task in `state`, as a Worker would have left it.
fn write_queue(env: &Env, state: &str) {
    let queue = serde_json::json!({"tasks": [
        {"id": 1, "source": "jquants", "from": "2024-01-04", "to": "2024-01-05", "state": state},
    ]});
    // A running Service's Worker reads the Queue and writes it back at every poll, under
    // `queue.lock`: a write without the lock that falls between the two is lost (the task was
    // gone from `status`, seen 2026-12-13 on a busy machine).
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(env.home().join("data/queue.lock"))
        .unwrap();
    lock.lock().unwrap();
    fs::write(env.home().join("data/queue.json"), queue.to_string()).unwrap();
}

fn queued_task(env: &Env) -> serde_json::Value {
    let text = fs::read_to_string(env.home().join("data/queue.json")).unwrap();
    let queue: serde_json::Value = serde_json::from_str(&text).unwrap();
    queue["tasks"][0].clone()
}

#[test]
fn stop_interrupts_a_running_task_and_start_marks_a_lost_one() {
    let env = Env::new();
    env.ok(&["install", path(&env.dist("a"))]);
    let status = env.ok(&["status"]);
    assert!(
        status.contains("queue: queued 0, running 0, failed 0\nderived store: "),
        "{status}"
    );

    // The Service stopped by `stop` while its task was RUNNING: FAILED (INTERRUPTED).
    env.ok(&["start"]);
    write_queue(&env, "RUNNING");
    let status = env.ok(&["status"]);
    assert!(
        status.contains("queue: queued 0, running 1, failed 0"),
        "{status}"
    );
    let stop = env.ok(&["stop"]);
    assert!(
        stop.contains(
            "1 running task(s) are FAILED (INTERRUPTED); resume on the data settings screen (/setup) after `quantsdig start`"
        ),
        "{stop}"
    );
    let task = queued_task(&env);
    assert_eq!(
        (&task["state"], &task["reason"]),
        (&"FAILED".into(), &"INTERRUPTED".into())
    );
    let status = env.ok(&["status"]);
    assert!(
        status.contains("queue: queued 0, running 0, failed 1\nfailed #1 jquants 2024-01-04..2024-01-05: INTERRUPTED at "),
        "{status}"
    );
    assert!(
        status.contains(", nothing published yet; resume on the data settings screen (/setup) after `quantsdig start`\nderived store: "),
        "{status}"
    );

    // A RUNNING task whose Service died without `stop`: FAILED (WORKER_LOST) at the next start,
    // and it is not run again.
    write_queue(&env, "RUNNING");
    env.ok(&["start"]);
    let task = queued_task(&env);
    assert_eq!(
        (&task["state"], &task["reason"]),
        (&"FAILED".into(), &"WORKER_LOST".into())
    );
    let stop = env.ok(&["stop"]);
    assert!(!stop.contains("INTERRUPTED"), "{stop}");
}

#[test]
fn status_names_the_failed_tasks_left_to_resume() {
    let env = Env::new();
    env.ok(&["install", path(&env.dist("a"))]);
    // #1 failed and was resumed by #2, which completed; #3 failed part way and is not resumed.
    let queue = serde_json::json!({"tasks": [
        {"id": 1, "source": "jquants", "from": "2024-01-04", "to": "2024-03-29", "state": "FAILED",
         "reason": "INTERRUPTED", "resumed_by": 2, "finished_at": "2026-07-01T10:00:00Z"},
        {"id": 2, "source": "jquants", "from": "2024-01-04", "to": "2024-03-29", "state": "COMPLETED",
         "origin": "RESUME", "completed_through": "2024-03-29"},
        {"id": 3, "source": "boj", "from": "2024-01-04", "to": "2024-03-29", "state": "FAILED",
         "reason": "BOJ_HTTP_500", "completed_through": "2024-02-01", "finished_at": "2026-10-20T10:00:00Z"},
        // A task of the retired FRED source is read but not named: it is not resumed.
        {"id": 4, "source": "fred", "from": "2024-01-04", "to": "2024-03-29", "state": "FAILED",
         "reason": "FRED_HTTP_500", "finished_at": "2026-10-20T10:00:00Z"},
    ]});
    fs::write(env.home().join("data/queue.json"), queue.to_string()).unwrap();
    env.ok(&["start"]);
    let status = env.ok(&["status"]);
    assert!(
        status.contains(&format!(
            "queue: queued 0, running 0, failed 3\nfailed #3 boj 2024-01-04..2024-03-29: BOJ_HTTP_500 at 2026-10-20T10:00:00Z, published through 2024-02-01; resume on http://127.0.0.1:{}/setup\nderived store: ",
            env.port
        )),
        "{status}"
    );
    env.ok(&["stop"]);

    // Once every failed task is resumed, status says there is nothing to do.
    let mut queue = queue;
    queue["tasks"][2]["resumed_by"] = 4.into();
    fs::write(env.home().join("data/queue.json"), queue.to_string()).unwrap();
    let status = env.ok(&["status"]);
    assert!(
        status.contains("failed 3\nfailed tasks: all resumed; nothing to do\nderived store: "),
        "{status}"
    );
}

#[test]
fn status_shows_the_last_completed_fetch_of_each_source() {
    let env = Env::new();
    env.ok(&["install", path(&env.dist("a"))]);
    let status = env.ok(&["status"]);
    assert!(
        status.contains(
            "\nlast fetch jquants: none completed\nlast fetch boj: none completed\ndaily fetch: off"
        ),
        "{status}"
    );

    // The last COMPLETED task by finish time, whatever its id; FAILED and running tasks do
    // not count. 日本銀行 has none completed.
    let queue = serde_json::json!({"tasks": [
        {"id": 1, "source": "jquants", "from": "2024-01-04", "to": "2025-06-30", "state": "COMPLETED",
         "origin": "CONFIRM", "finished_at": "2026-07-01T10:00:00Z"},
        {"id": 2, "source": "boj", "from": "2024-01-04", "to": "2025-06-30", "state": "FAILED",
         "reason": "BOJ_HTTP_500", "finished_at": "2026-07-01T10:05:00Z"},
        {"id": 3, "source": "jquants", "from": "2026-10-20", "to": "2026-10-20", "state": "COMPLETED",
         "origin": "DAILY", "finished_at": "2026-10-20T09:30:12Z"},
        {"id": 4, "source": "jquants", "from": "2026-10-01", "to": "2026-10-19", "state": "COMPLETED",
         "origin": "RESUME", "finished_at": "2026-10-20T09:10:00Z"},
        {"id": 5, "source": "jquants", "from": "2026-10-21", "to": "2026-10-21", "state": "FAILED",
         "origin": "DAILY", "reason": "JQUANTS_HTTP_503", "finished_at": "2026-10-21T09:30:00Z"},
    ]});
    fs::write(env.home().join("data/queue.json"), queue.to_string()).unwrap();
    let status = env.ok(&["status"]);
    assert!(
        status.contains(
            "service: stopped\n\
             last fetch jquants: #3 2026-10-20..2026-10-20 (daily), finished 2026-10-20T09:30:12Z\n\
             last fetch boj: none completed\n\
             daily fetch: off (turn it on on the data settings screen, /setup)\n\
             queue: queued 0, running 0, failed 2\n"
        ),
        "{status}"
    );

    let mut queue = queue;
    queue["tasks"][1]["state"] = "COMPLETED".into();
    queue["tasks"][1]["origin"] = "CONFIRM".into();
    fs::write(env.home().join("data/queue.json"), queue.to_string()).unwrap();
    let status = env.ok(&["status"]);
    assert!(
        status.contains(
            "last fetch boj: #2 2024-01-04..2025-06-30 (confirmed on the screen), finished 2026-07-01T10:05:00Z\n"
        ),
        "{status}"
    );
}

#[test]
fn relayout_data_plane_publishes_only_when_the_layout_changes() {
    let env = Env::without_home();
    let missing = env.fails(&["relayout-data-plane"]);
    assert!(missing.contains("no data root"), "{missing}");
    env.ok(&["install", path(&env.dist("a"))]);
    let empty = env.ok(&["relayout-data-plane"]);
    assert!(empty.contains("nothing to lay out"), "{empty}");
    let plane = qrp_data::DataPlane::new(&env.home().join("data"));
    let mut ingest = plane.ingest().unwrap();
    let bars: Vec<serde_json::Value> = ["2024-01-31", "2024-02-01"]
        .iter()
        .map(|date| {
            serde_json::json!({"Date": date, "Code": "72030", "O": 1.0, "H": 1.0, "L": 1.0,
                "C": 1.0, "Vo": 1.0, "AdjFactor": 1.0})
        })
        .collect();
    ingest
        .add_daily_bars(serde_json::json!({ "data": bars }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    // This build already writes one segment per month.
    let output = env.ok(&["relayout-data-plane"]);
    assert!(
        output.contains("view 1 is already laid out by month"),
        "{output}"
    );
    assert_eq!(plane.open_view().unwrap().number(), 1);
}

#[test]
fn import_lot_sizes_adds_the_units_of_a_file_and_lists_them() {
    let env = Env::new();
    env.ok(&["install", path(&env.dist("a"))]);
    let usage = env.fails(&["import-lot-sizes"]);
    assert!(usage.contains("<file.csv> | --list"), "{usage}");
    assert_eq!(
        env.ok(&["import-lot-sizes", "--list"]),
        "code,from,shares\n"
    );

    let file = env.home().join("lots.csv");
    std::fs::write(
        &file,
        "code,from,shares\n1570,2021-01-04,1\n1306,2021-01-04,10\n",
    )
    .unwrap();
    let added = env.ok(&["import-lot-sizes", path(&file)]);
    assert!(
        added.contains("lot sizes: 2 rows added, 0 already told (jpx.lot_size.v1)"),
        "{added}"
    );
    let again = env.ok(&["import-lot-sizes", path(&file)]);
    assert!(again.contains("0 rows added, 2 already told"), "{again}");

    // A code taken back to the usual unit, and a line that cannot be read adds nothing.
    std::fs::write(&file, "code,from,shares\n1306,2021-01-04,\n").unwrap();
    env.ok(&["import-lot-sizes", path(&file)]);
    std::fs::write(
        &file,
        "code,from,shares\n1357,2021-01-04,1\n15,2021-01-04,1\n",
    )
    .unwrap();
    let refused = env.fails(&["import-lot-sizes", path(&file)]);
    assert!(refused.contains("3行目"), "{refused}");
    assert_eq!(
        env.ok(&["import-lot-sizes", "--list"]),
        "code,from,shares\n1306,2021-01-04,\n1570,2021-01-04,1\n"
    );
    let view = qrp_data::DataPlane::new(&env.home().join("data"))
        .open_view()
        .unwrap();
    assert_eq!(
        qrp_data::lot_sizes_on(&view, qrp_data::Date::parse("2024-06-03").unwrap()),
        [("1570".to_owned(), 1)]
    );
}

#[test]
fn move_series_copies_the_series_files_into_relations_and_back_reads_the_files() {
    let env = Env::new();
    env.ok(&["install", path(&env.dist("a"))]);
    let data_root = env.home().join("data");
    let usage = env.fails(&["move-series", "--now"]);
    assert!(usage.contains("[--dry-run | --back]"), "{usage}");
    std::fs::create_dir_all(data_root.join("series")).unwrap();
    std::fs::write(
        data_root.join("series/policy_rate.csv"),
        "date,currency,percent,known\n2024-01-10,USD,5.5,2024-01-11\n2024-03-19,JPY,0.1,2024-03-20\n",
    )
    .unwrap();

    let dry = env.ok(&["move-series", "--dry-run"]);
    assert!(
        dry.contains("policy_rate.csv -> bis.policy_rate.v1: 2 rows in the file, 0 held, 2 to add; the file is read"),
        "{dry}"
    );
    let plane = qrp_data::DataPlane::new(&data_root);
    assert!(
        plane
            .open_view()
            .unwrap()
            .declared("bis.policy_rate.v1")
            .is_none()
    );

    let moved = env.ok(&["move-series"]);
    assert!(
        moved.contains("policy_rate.csv -> bis.policy_rate.v1: 2 rows in the file, 0 held, 2 added; the relation is read"),
        "{moved}"
    );
    assert!(!moved.contains("5.5"), "{moved}");
    let view = plane.open_view().unwrap();
    assert_eq!(view.declared("bis.policy_rate.v1").unwrap().rows(), 2);
    assert_eq!(
        qrp_data::series_read_from_relations(&view, &data_root),
        vec![qrp_data::BuiltinSeries::PolicyRate]
    );
    let rates = view.policy_rates().unwrap();
    assert_eq!(
        rates.at("USD", qrp_data::Date::parse("2024-01-11").unwrap()),
        Some(5.5)
    );
    assert_eq!(
        rates.at("USD", qrp_data::Date::parse("2024-01-10").unwrap()),
        None
    );

    // An import after the move adds its rows to the relation too, and the relation goes on
    // being read.
    let more = env.home().join("more.csv");
    std::fs::write(&more, "date,currency,percent\n2024-06-12,USD,5.25\n").unwrap();
    let imported = env.ok(&["import-policy-rates", path(&more), "--history"]);
    assert!(
        imported.contains("relations: 1 rows added; 1 of 1 series are read from their relations"),
        "{imported}"
    );
    let view = plane.open_view().unwrap();
    assert_eq!(view.declared("bis.policy_rate.v1").unwrap().rows(), 3);
    assert!(
        qrp_data::series_read_from_relations(&view, &data_root)
            .contains(&qrp_data::BuiltinSeries::PolicyRate)
    );
    assert_eq!(
        view.policy_rates()
            .unwrap()
            .at("USD", qrp_data::Date::parse("2024-06-13").unwrap()),
        Some(5.25)
    );

    let back = env.ok(&["move-series", "--back"]);
    assert!(back.contains("the series files are read again"), "{back}");
    let view = plane.open_view().unwrap();
    assert!(qrp_data::series_read_from_relations(&view, &data_root).is_empty());
    assert_eq!(view.declared("bis.policy_rate.v1").unwrap().rows(), 3);

    // After `--back` an import leaves the relations alone: the files stay what is read,
    // until a person moves the series again.
    std::fs::write(&more, "date,currency,percent\n2024-09-18,USD,4.75\n").unwrap();
    let imported = env.ok(&["import-policy-rates", path(&more), "--history"]);
    assert!(!imported.contains("relations:"), "{imported}");
    let view = plane.open_view().unwrap();
    assert!(qrp_data::series_read_from_relations(&view, &data_root).is_empty());
    assert_eq!(view.declared("bis.policy_rate.v1").unwrap().rows(), 3);
    assert_eq!(
        std::fs::read_to_string(data_root.join("series/declared.json"))
            .unwrap()
            .trim(),
        "{}"
    );
    assert_eq!(
        view.policy_rates()
            .unwrap()
            .at("USD", qrp_data::Date::parse("2024-09-19").unwrap()),
        Some(4.75)
    );
    let moved = env.ok(&["move-series"]);
    assert!(
        moved.contains("3 held, 1 added; the relation is read"),
        "{moved}"
    );
}

/// `QRP_DATA_KEYS=file` keeps the keys as files under the home on every system, so that the
/// test leaves nothing in a keychain.
#[test]
fn seal_data_plane_encrypts_the_jquants_relations_and_makes_them_plain_again() {
    let env = Env::without_home();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .args(args)
            .env("QRP_HOME", env.home())
            .env("QRP_DATA_KEYS", "file")
            .output()
            .unwrap()
    };
    let ok = |args: &[&str]| {
        let output = run(args);
        assert!(output.status.success(), "{args:?}: {}", describe(&output));
        String::from_utf8(output.stdout).unwrap()
    };
    let missing = describe(&run(&["seal-data-plane", "status"]));
    assert!(missing.contains("no data root"), "{missing}");
    env.ok(&["install", path(&env.dist("a"))]);
    let usage = describe(&run(&["seal-data-plane"]));
    assert!(usage.contains("<on | off | status>"), "{usage}");
    assert!(ok(&["seal-data-plane", "status"]).starts_with("off"));

    let plane = qrp_data::DataPlane::new(&env.home().join("data"));
    let mut ingest = plane.ingest().unwrap();
    let bars: Vec<serde_json::Value> = ["2024-01-31", "2024-02-01"]
        .iter()
        .map(|date| {
            serde_json::json!({"Date": date, "Code": "72030", "O": 1.0, "H": 1.0, "L": 1.0,
                "C": 1.0, "Vo": 1.0, "AdjFactor": 1.0})
        })
        .collect();
    ingest
        .add_daily_bars(serde_json::json!({ "data": bars }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    let market = || -> Vec<Vec<u8>> {
        let view: serde_json::Value = serde_json::from_slice(
            &fs::read(env.home().join("data/data-plane/views").join(format!(
                "{}.json",
                fs::read_to_string(env.home().join("data/data-plane/CURRENT"))
                    .unwrap()
                    .trim()
            )))
            .unwrap(),
        )
        .unwrap();
        view["relations"]["daily_market"]
            .as_array()
            .unwrap()
            .iter()
            .map(|meta| {
                fs::read(
                    env.home()
                        .join("data/data-plane/files")
                        .join(meta["file"].as_str().unwrap()),
                )
                .unwrap()
            })
            .collect()
    };
    assert!(market().iter().all(|bytes| bytes.starts_with(b"ARROW1")));

    let on = ok(&["seal-data-plane", "on"]);
    assert!(
        on.contains("published view 2 with the J-Quants relations encrypted"),
        "{on}"
    );
    assert_eq!(market().len(), 2);
    assert!(market().iter().all(|bytes| bytes.starts_with(b"QRPSEAL1")));
    assert!(ok(&["seal-data-plane", "status"]).starts_with("on"));
    assert_eq!(fs::read_dir(env.home().join("keys")).unwrap().count(), 1);
    // The key is not in the data root: this process, which has no key store, cannot read it.
    assert!(matches!(
        plane.open_view(),
        Err(qrp_data::Error::KeyMissing)
    ));
    let again = ok(&["seal-data-plane", "on"]);
    assert!(again.contains("nothing published"), "{again}");

    let off = ok(&["seal-data-plane", "off"]);
    assert!(
        off.contains("published view 3 with the J-Quants relations plain"),
        "{off}"
    );
    assert!(market().iter().all(|bytes| bytes.starts_with(b"ARROW1")));
    assert_eq!(plane.open_view().unwrap().number(), 3);
    assert!(ok(&["seal-data-plane", "status"]).starts_with("off"));
}

/// The Service keeps the paid relations sealed: a plain Data Plane is sealed when it starts
/// (docs/spec/data.md §4.14), and one made plain again by hand is sealed at the next start.
#[test]
fn a_plain_data_plane_is_sealed_when_the_service_starts() {
    let env = Env::new();
    env.ok(&["install", path(&env.dist("a"))]);
    let plane = qrp_data::DataPlane::new(&env.home().join("data"));
    let mut ingest = plane.ingest().unwrap();
    let bar = serde_json::json!({"Date": "2024-01-31", "Code": "72030", "O": 1.0, "H": 1.0,
        "L": 1.0, "C": 1.0, "Vo": 1.0, "AdjFactor": 1.0});
    ingest
        .add_daily_bars(serde_json::json!({ "data": [bar] }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    assert!(env.ok(&["seal-data-plane", "status"]).starts_with("off"));

    let sealed_soon = || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !env.ok(&["seal-data-plane", "status"]).starts_with("on") {
            assert!(std::time::Instant::now() < deadline, "not sealed");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    env.ok(&["start"]);
    sealed_soon();
    let files = || -> Vec<Vec<u8>> {
        let current = fs::read_to_string(env.home().join("data/data-plane/CURRENT")).unwrap();
        let view: serde_json::Value = serde_json::from_slice(
            &fs::read(
                env.home()
                    .join("data/data-plane/views")
                    .join(format!("{}.json", current.trim())),
            )
            .unwrap(),
        )
        .unwrap();
        view["relations"]["daily_market"]
            .as_array()
            .unwrap()
            .iter()
            .map(|meta| {
                fs::read(
                    env.home()
                        .join("data/data-plane/files")
                        .join(meta["file"].as_str().unwrap()),
                )
                .unwrap()
            })
            .collect()
    };
    // The view is published a moment after the key is named.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !files().iter().all(|bytes| bytes.starts_with(b"QRPSEAL1")) {
        assert!(std::time::Instant::now() < deadline, "not written sealed");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // The Worker writes its line once the sealing has returned, after the view is published.
    let line = "sealed the paid relations of the Data Plane (view 2";
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let log = fs::read_to_string(env.home().join("logs/service.log")).unwrap();
        if log.contains(line) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{log}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    env.ok(&["stop"]);
    let off = env.ok(&["seal-data-plane", "off"]);
    assert!(off.contains("published view 3"), "{off}");
    env.ok(&["start"]);
    sealed_soon();
    env.ok(&["stop"]);
}

#[test]
fn build_derived_store_reports_what_it_stored() {
    let env = Env::without_home();
    let missing = env.fails(&["build-derived-store"]);
    assert!(missing.contains("no data root"), "{missing}");
    env.ok(&["install", path(&env.dist("a"))]);
    // Nothing saved: nothing stored, and the report says so.
    let output = env.ok(&["build-derived-store"]);
    let report: serde_json::Value = serde_json::from_str(output.trim()).unwrap();
    assert_eq!(report["event"], "derived", "{output}");
    assert_eq!(report["items"], serde_json::json!([]), "{output}");
    assert_eq!(report["bytes"], 0, "{output}");
    assert_eq!(report["nodes"], 0, "{output}");
    // Below the least free disk (here a billion gigabytes) the report warns and the batch
    // still succeeds; an unreadable threshold is an error.
    let with_min = |gb: &str| {
        Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .args(["build-derived-store"])
            .env("QRP_HOME", env.home())
            .env("QRP_DERIVED_MIN_FREE_GB", gb)
            .output()
            .unwrap()
    };
    let low = with_min("1000000000");
    assert!(low.status.success(), "{}", describe(&low));
    let report: serde_json::Value = serde_json::from_slice(&low.stdout).unwrap();
    assert_eq!(report["min_free_bytes"], 1_000_000_000_000_000_000u64);
    assert!(
        report["warning"]
            .as_str()
            .is_some_and(|w| w.contains("no new states were written")),
        "{report}"
    );
    let free = report["free_bytes"].as_u64().unwrap();
    assert!(free > 0, "{report}");
    let wrong = with_min("ten");
    assert!(!wrong.status.success());
    assert!(
        describe(&wrong).contains("QRP_DERIVED_MIN_FREE_GB must be a whole number"),
        "{}",
        describe(&wrong)
    );
    // `status` and `doctor` show the store's size and the disk's room.
    let status = env.ok(&["status"]);
    assert!(
        status.contains("\nderived store: 0 bytes in 0 nodes; "),
        "{status}"
    );
    assert!(
        status.ends_with("\nderived states: no daily data\n"),
        "{status}"
    );
    let doctor = env.fails(&["doctor"]);
    assert!(
        doctor.contains("info derived store: 0 bytes in 0 nodes; "),
        "{doctor}"
    );
    assert!(
        doctor.contains("\ninfo derived states: no daily data\n"),
        "{doctor}"
    );
}

/// `status` or `doctor` without the free disk of the derived store's line, which other
/// processes change between two calls.
fn without_free_disk(text: &str) -> String {
    text.lines()
        .map(|line| match line.find("derived store:") {
            Some(at) => match line[at..].find("; ") {
                Some(end) => &line[..at + end],
                None => line,
            },
            None => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `provider` talks to the running Service: without one it fails, and a mistyped word shows the usage.
#[test]
fn provider_needs_the_running_service_and_shows_its_usage() {
    let env = Env::new();
    // No Service is running in this fresh home: the command fails (it does not invent an answer).
    env.fails(&["provider", "status"]);
    let usage = env.fails(&["provider", "wat"]);
    assert!(
        usage.contains("usage: quantsdig provider status"),
        "{usage}"
    );
    let no_yes = env.fails(&["provider", "install", "ibkr"]);
    assert!(no_yes.contains("--yes"), "{no_yes}");
}

/// The MCP tools do not wait for a consent (the installer takes it, runtime.md 1.10): without
/// a row, a Strategy tool is not refused for the lack of one.
#[test]
fn mcp_tools_do_not_wait_for_a_consent() {
    let env = Env::new();
    fs::remove_file(env.home().join("data/consent.json")).unwrap();
    env.ok(&["install", path(&env.dist("a"))]);
    let mut mcp = Mcp::spawn(&env);
    let (text, is_error) = mcp.call("status", serde_json::json!({}));
    assert!(!is_error, "{text}");
    let (text, is_error) = mcp.call("strategy_list", serde_json::json!({}));
    assert!(!text.contains("CONSENT_NEEDED"), "{is_error} {text}");
}

/// `bench --years N` measures another period than the bench's own: the result says it is a
/// measurement only (it is set beside no other, and the screen's runs never ask for it).
/// No years is not a period.
#[test]
fn a_bench_over_other_years_says_it_is_a_measurement_only() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .args(args)
            .output()
            .unwrap()
    };
    let output = run(&["bench", "--years", "1", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["years"], 1);
    assert_eq!(report["measure_only"], true);
    assert_eq!(report["bars"], 375_840);
    // Not its own years: no answer is checked (旧Issue 1993), and the peak memory is told (旧Issue 1994).
    assert_eq!(report["answer_check"]["status"], "not_checked");
    assert_eq!(report["answer_check"]["stage"], "A");
    assert!(
        report["peak_memory_mb"].as_f64().is_some_and(|mb| mb > 0.0)
            || report["peak_memory_not_measured"].is_string(),
        "{report}"
    );
    assert!(!run(&["bench", "--years", "0", "--json"]).status.success());
    // The engine's sizes in a run that only measures: the same result, said to be one.
    let sized = run(&[
        "bench",
        "--years",
        "1",
        "--chunk-bars",
        "4096",
        "--together-mb",
        "2",
        "--json",
    ]);
    assert!(sized.status.success(), "{sized:?}");
    let sized: serde_json::Value = serde_json::from_slice(&sized.stdout).unwrap();
    assert_eq!(sized["digest"], report["digest"]);
    assert_eq!(sized["chunk_bars"], 4096);
    assert_eq!(sized["together_mb"], 2);
    assert_eq!(sized["measure_only"], true);
}
