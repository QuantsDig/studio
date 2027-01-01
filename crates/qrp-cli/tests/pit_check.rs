//! `examples/provider-series/pit_check.py`, the checker that tells a provider's side of the
//! point-in-time promises (provider.md 4.8) from outside: the sample passes (with one
//! property left untested, the sample having one key), each way of breaking the sample is
//! caught (`--self-test`), and the output never carries a value of a row. Where `python3` cannot be
//! started they fail (docs/spec/verification.md 1.3).

mod python_tools;

fn run(args: &[&str]) -> (i32, String) {
    let script = python_tools::root().join("examples/provider-series/pit_check.py");
    let script = script.to_str().unwrap();
    let mut all = vec![script];
    all.extend_from_slice(args);
    python_tools::python(&all)
}

#[test]
fn the_sample_passes_with_what_it_cannot_show_left_untested() {
    let (code, text) = run(&[]);
    assert_eq!(code, 2, "no failure, one untested: {text}");
    assert!(text.contains("結果: 失敗なし。ただし未検査 1 件"), "{text}");
    assert!(!text.contains("失敗  "), "{text}");
    for passed in ["C1", "C2", "C4", "C5", "C6"] {
        assert!(
            text.contains(&format!("合格   {passed}")),
            "{passed}: {text}"
        );
    }
    assert!(text.contains("未検査 C3"), "{text}");
    // The sample's name has no `-`: nothing is said about the name.
    assert!(!text.contains("に - がある"), "{text}");
}

#[test]
fn a_run_that_leaves_something_untested_is_a_failure_only_when_asked() {
    let (code, _) = run(&["--strict"]);
    assert_eq!(code, 1);
}

#[test]
fn every_way_of_breaking_the_sample_is_caught() {
    let (code, text) = run(&["--self-test"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(text.matches("-> 期待どおり").count(), 9, "{text}");
    assert!(text.contains("全部期待どおり"), "{text}");
}

#[test]
fn the_output_has_no_value_of_a_row_and_the_calls_are_capped() {
    let (code, text) = run(&["--self-test"]);
    assert_eq!(code, 0);
    // The fields of a row are never printed (the values of the sample's story included).
    assert!(!text.contains("catch_t"), "{text}");
    let (stopped, _) = run(&["--max-calls", "3"]);
    assert_eq!(stopped, 3, "stops at the cap");
    let (planned, plan) = run(&["--dry-run"]);
    assert_eq!(planned, 0);
    assert!(plan.contains("data.read を呼ぶのは、少なくとも"), "{plan}");
    assert!(!plan.contains("読んだ:"), "a dry run reads nothing: {plan}");
}

// What the checker says about rows with no publication time, and about a provider that does not
// start. A small provider of its own, so that the rows can be had with, without and with some
// publication times.

const FAKE: &str = r#"import json, sys, os
ROWS = json.loads(sys.argv[1])
MODE = sys.argv[2]
if MODE == "crash":
    sys.stderr.write("Traceback (most recent call last):\n")
    sys.stderr.write("FileNotFoundError: [Errno 2] No such file or directory: 'missing.csv'\n")
    sys.stderr.write("auth failed with token=abc123SECRETWORD\n")
    sys.stderr.write("the value is " + os.environ["PIT_TEST_VALUE"] + " here\n")
    sys.exit(1)
if MODE == "leaks":
    sys.stderr.write("the key 'entity' is missing in row 3\n")
    sys.stderr.write("api key = FAKE-API-KEY-VALUE-1\n")
    sys.stderr.write("Authorization: Bearer FAKEBEARER0123456789\n")
    sys.stderr.write("Cookie: sid=FAKECOOKIE-abcdef\n")
    sys.stderr.write("GET https://fakeuser:fakepass-xyz@example.invalid/data\n")
    sys.exit(1)
if MODE == "pieces":
    sys.stderr.write("the key 'entity' is missing in row 3\n")
    sys.stderr.write("the start of the value: hunter, and then more\n")
    sys.stderr.write("the end of the value is -value\n")
    sys.exit(1)
if MODE == "silent":
    sys.exit(1)
SPEC = {"provider": {"name": "fake-pit", "version": "1"}, "protocol": {"min": "0.1", "max": "0.2"},
        "kind": "external", "execution": "API", "features": {}, "markets": {},
        "data": {"datasets": [{"id": "d.d1", "shape": "series", "schema_version": 1, "title": "t",
                 "entity": {"kind": "custom"}, "period": {"kind": "date", "zone": "UTC", "frequency": "P1D"},
                 "fields": [{"name": "v", "type": "decimal"}],
                 "publication": {"stamped": True, "availability": "instant"}, "storage": {"sealed": False},
                 "access": "GRANTED", "terms": {"storable": "YES"}}]}}
for line in sys.stdin:
    request = json.loads(line)
    method, ident = request["method"], request["id"]
    if method == "hello":
        result = {"protocol": "0.2", "provider": {"name": "fake-pit", "version": "1"}, "epoch": "e1",
                  "instance": {"id": "i-1", "started_at": "2026-01-01T00:00:00Z"}}
    elif method == "spec":
        result = SPEC
    elif method == "data.read":
        result = {"rows": ROWS, "complete": True}
    else:
        result = {}
    print(json.dumps({"id": ident, "result": result}), flush=True)
    if method == "shutdown":
        break
"#;

fn rows(stamped: &[bool]) -> String {
    let rows: Vec<String> = stamped
        .iter()
        .enumerate()
        .map(|(i, stamped)| {
            let day = i + 2;
            let published = if *stamped {
                format!(r#","published_at":"2026-01-{day:02}T09:00:00Z""#)
            } else {
                String::new()
            };
            format!(
                r#"{{"entity":"a","period":"2026-01-{day:02}","fields":{{"v":"{i}"}}{published}}}"#
            )
        })
        .collect();
    format!("[{}]", rows.join(","))
}

/// The exit code, standard output and standard error of the checker against the small provider.
fn check_fake(mode: &str, rows: &str) -> (i32, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("fake.py");
    std::fs::write(&script, FAKE).unwrap();
    // The rows and the mode reach the provider by a file, which keeps the quoting of the command out of it.
    std::fs::write(dir.path().join("rows.json"), rows).unwrap();
    std::fs::write(
        &script,
        FAKE.replace(
            "ROWS = json.loads(sys.argv[1])\nMODE = sys.argv[2]",
            &format!(
                "ROWS = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'rows.json')))\nMODE = {mode:?}"
            ),
        ),
    )
    .unwrap();
    let words = python_tools::command(&[&format!("\"{}\"", script.display())]);
    let checker = python_tools::root().join("examples/provider-series/pit_check.py");
    let mut command = std::process::Command::new(&python_tools::interpreter()[0]);
    command
        .args(&python_tools::interpreter()[1..])
        .args(["-B", checker.to_str().unwrap()])
        .args([
            "--provider",
            &words.join(" "),
            "--env-pass",
            "PIT_TEST_VALUE",
        ])
        .env("PIT_TEST_VALUE", "hunter2-value");
    let out = command.output().unwrap();
    (
        out.status.code().expect("ended by a signal"),
        python_tools::lf(String::from_utf8_lossy(&out.stdout).into_owned()),
        python_tools::lf(String::from_utf8_lossy(&out.stderr).into_owned()),
    )
}

#[test]
fn rows_with_every_publication_time_are_said_to_come_out_of_a_read_at_a_time() {
    let (code, text, _) = check_fake("ok", &rows(&[true, true, true, true]));
    assert_eq!(code, 2, "{text}");
    assert!(
        text.contains("公表時刻つき 4 行・公表時刻なし 0 行"),
        "{text}"
    );
    assert!(text.contains("どの行も公表時刻を持つ"), "{text}");
    assert!(!text.contains("保存されても"), "{text}");
}

#[test]
fn rows_with_no_publication_time_are_said_not_to_come_out_of_a_read_at_a_time_for_past_data() {
    let (code, text, _) = check_fake("ok", &rows(&[false, false, false, false]));
    // The verdict and the exit code are the ones of the checks, not of this.
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("結果: 失敗なし"), "{text}");
    assert!(
        text.contains("公表時刻つき 0 行・公表時刻なし 4 行"),
        "{text}"
    );
    assert!(text.contains("公表時刻つきの行が1行も無い"), "{text}");
    assert!(text.contains("保存されても、時点を指定した読み"), "{text}");
    // Not that the rows taken one after another cannot be used.
    assert!(
        text.contains("続けて取る行は、取り込んだ時刻から読める"),
        "{text}"
    );
}

#[test]
fn some_rows_with_a_publication_time_and_some_without_are_counted_apart() {
    let (code, text, _) = check_fake("ok", &rows(&[true, false, true, false]));
    assert_eq!(code, 2, "{text}");
    assert!(
        text.contains("公表時刻つき 2 行・公表時刻なし 2 行"),
        "{text}"
    );
    assert!(!text.contains("1行も無い"), "{text}");
    assert!(text.contains("保存されても、時点を指定した読み"), "{text}");
}

#[test]
fn a_provider_that_does_not_start_shows_the_end_of_its_standard_error_without_what_may_be_a_key() {
    let (code, _, error) = check_fake("crash", "[]");
    assert_eq!(code, 3, "{error}");
    assert!(error.contains("最後の"), "{error}");
    assert!(error.contains("FileNotFoundError"), "{error}");
    // A line with a word that looks like a secret, or the value of a passed variable, is not shown.
    assert!(!error.contains("SECRETWORD"), "{error}");
    assert!(!error.contains("hunter2-value"), "{error}");
    let (code, _, error) = check_fake("silent", "[]");
    assert_eq!(code, 3, "{error}");
    assert!(error.contains("何も書かずに終わりました"), "{error}");
}

#[test]
fn the_forms_of_a_key_in_the_standard_error_are_not_shown_and_an_ordinary_line_is() {
    // A word with a space in it, a header, a cookie, and a user:password put into an address: made-up values only.
    let (code, _, error) = check_fake("leaks", "[]");
    assert_eq!(code, 3, "{error}");
    assert!(
        error.contains("the key 'entity' is missing in row 3"),
        "{error}"
    );
    for fake in ["FAKE", "fakeuser", "fakepass"] {
        assert!(!error.contains(fake), "{fake} is shown: {error}");
    }
    assert_eq!(error.matches("この行は出さない").count(), 4, "{error}");
    // A part of a passed value: its first or last six characters alone are enough to hide the line.
    let (code, _, error) = check_fake("pieces", "[]");
    assert_eq!(code, 3, "{error}");
    assert!(
        error.contains("the key 'entity' is missing in row 3"),
        "{error}"
    );
    assert!(!error.contains("hunter"), "{error}");
    assert!(!error.contains("-value"), "{error}");
    assert_eq!(error.matches("この行は出さない").count(), 2, "{error}");
}

#[test]
fn a_name_with_a_hyphen_is_said_not_to_be_writable_in_a_strategy_and_the_exit_code_is_the_same() {
    let (code, text, _) = check_fake("ok", &rows(&[true, true, true, true]));
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("で使えるか(上の合否とは別)\n"), "{text}");
    assert!(
        text.contains("プロバイダーの名前 fake-pit に - がある"),
        "{text}"
    );
    assert!(text.contains("結果: 失敗なし"), "{text}");
}
