//! What the tests that run Python (the provider kit's tools in `examples/provider-*/*.py`, and the
//! sample providers as child processes) share. Also included by `crates/qrp-provider/tests` and,
//! for the tests inside `qrp-cli/src`, by `main.rs`, through `#[path]`.
//!
//! Which Python: `python3` on Mac and Linux. On Windows `python3` is only the Store's stub (it ends
//! with 9009), so `python`, then `py -3`, then `python3` are tried, and the first that answers
//! `--version` is the one used. Where none starts, the test fails (always), so that a run that did not
//! check anything cannot look like a run that passed (docs/spec/verification.md 1.3).

#![allow(dead_code)]

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

/// The root of the repository.
pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The lowest Python the provider guide promises (docs/provider-guide/AI.md, the template's `needs`,
/// `provider-mock/README.md`: "Python 3.9 以上"). A test run with an older one would show nothing of
/// what a provider author on 3.9 gets.
pub const MIN_MINOR: u32 = 9;

/// The words that start a working Python (`["python3"]`, `["py", "-3"]`) of version 3.[`MIN_MINOR`]
/// or later.
pub fn interpreter() -> &'static [String] {
    static FOUND: OnceLock<Vec<String>> = OnceLock::new();
    FOUND.get_or_init(|| {
        let tried: &[&[&str]] = if cfg!(windows) {
            &[&["python"], &["py", "-3"], &["python3"]]
        } else {
            &[&["python3"]]
        };
        let mut saw = Vec::new();
        for candidate in tried {
            let answer = Command::new(candidate[0])
                .args(&candidate[1..])
                .arg("--version")
                .output();
            let Ok(out) = answer else { continue };
            let said = String::from_utf8_lossy(&out.stdout).to_string()
                + &String::from_utf8_lossy(&out.stderr);
            if !out.status.success() {
                continue;
            }
            // "Python 3.8.3": Python 2 and the Store's stub (which says no such thing) are no candidate.
            let minor = said
                .trim()
                .strip_prefix("Python 3.")
                .and_then(|rest| rest.split('.').next())
                .and_then(|minor| minor.parse::<u32>().ok());
            match minor {
                Some(minor) if minor >= MIN_MINOR => {
                    return candidate.iter().map(|word| (*word).to_owned()).collect();
                }
                _ => saw.push(format!("{candidate:?} says {:?}", said.trim())),
            }
        }
        panic!(
            "no Python 3.{MIN_MINOR} or later could be started (tried {tried:?}; {}): the tests of the Python tools and the sample providers need it",
            if saw.is_empty() { "none answered".to_owned() } else { saw.join(", ") }
        )
    })
}

/// A command line (a manifest's `command`, or what follows `--` of `conformance.py`): the Python,
/// `-B`, then `args`.
pub fn command(args: &[&str]) -> Vec<String> {
    let mut words = interpreter().to_vec();
    words.push("-B".to_owned());
    words.extend(args.iter().map(|word| (*word).to_owned()));
    words
}

/// Like [`command`], with the environment variables `vars` set for the Python that runs `args`
/// (a small Python starts it; `env VAR=value python3 …` is not there on Windows). The standard
/// input and output are the ones of the first. On Unix the small Python becomes the provider
/// (`execve`: one process, as `env` was); on Windows it waits for it (`subprocess.call`).
pub fn command_with_env(vars: &[(&str, &str)], args: &[&str]) -> Vec<String> {
    const START: &str = "import os, subprocess, sys\nenv = dict(os.environ)\nfor pair in sys.argv[1].split('\\n'):\n    key, _, value = pair.partition('=')\n    env[key] = value\nargv = [sys.executable, '-B'] + sys.argv[2:]\nif os.name == 'nt':\n    sys.exit(subprocess.call(argv, env=env))\nos.execve(sys.executable, argv, env)";
    let pairs = vars
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut words = interpreter().to_vec();
    words.extend(["-c".to_owned(), START.to_owned(), pairs]);
    words.extend(args.iter().map(|word| (*word).to_owned()));
    words
}

/// The text with the line ends of Windows (`\r\n`, which the text mode of Python writes to the standard
/// output there) as `\n`: what the tests compare is the line, not the line end of the machine.
pub fn lf(text: String) -> String {
    text.replace("\r\n", "\n")
}

/// Runs `python -B <args>` and returns its exit code and standard output (line ends as `\n`).
pub fn python(args: &[&str]) -> (i32, String) {
    let words = command(args);
    let out = Command::new(&words[0])
        .args(&words[1..])
        .output()
        .unwrap_or_else(|error| panic!("{} could not be started: {error}", words[0]));
    (
        out.status
            .code()
            .expect("the Python tool ended by a signal"),
        lf(String::from_utf8_lossy(&out.stdout).into_owned()),
    )
}
