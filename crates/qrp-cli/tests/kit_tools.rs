//! The Python tools the provider kit hands out (`scripts/provider-kit.mjs`): the conformance runner
//! against the mock and against the series sample, and the reader of the point-in-time rule
//! (`story_check.py`) with and without a broken rule. (`pit_check.py` is in `pit_check.rs`.) Nothing
//! else runs them: without these a change to the mock, the sample or a tool that breaks one of them
//! would go in with a green `check.sh`. Mock and samples only, no network, no account. Also what the
//! runner must not fail (a provider the command connects to) and must fail (one it cannot).
//! Where `python3` cannot be started they fail (docs/spec/verification.md 1.3).

mod python_tools;

fn path(relative: &str) -> String {
    python_tools::root()
        .join(relative)
        .to_str()
        .unwrap()
        .to_owned()
}

/// `conformance.py <mode> -- <the provider's command>`, the provider being a Python script.
fn conformance(runner: &str, mode: &str, provider: &str) -> (i32, String) {
    let command = python_tools::command(&[provider]);
    let mut args = vec![runner, mode, "--"];
    args.extend(command.iter().map(String::as_str));
    python_tools::python(&args)
}

#[test]
fn the_conformance_runner_passes_the_mock() {
    let (runner, mock) = (
        path("examples/provider-mock/conformance.py"),
        path("examples/provider-mock/mock_provider.py"),
    );
    let (code, text) = conformance(&runner, "--mock", &mock);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("適合: 落ちた検査なし"), "{text}");
}

#[test]
fn the_readonly_conformance_passes_the_series_sample() {
    let (runner, sample) = (
        path("examples/provider-mock/conformance.py"),
        path("examples/provider-series/provider.py"),
    );
    let (code, text) = conformance(&runner, "--readonly", &sample);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("適合: 落ちた検査なし"), "{text}");
}

#[test]
fn the_readonly_conformance_passes_the_daily_bars_sample() {
    let (runner, sample) = (
        path("examples/provider-mock/conformance.py"),
        path("examples/provider-synth-bars/provider.py"),
    );
    let (code, text) = conformance(&runner, "--readonly", &sample);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("適合: 落ちた検査なし"), "{text}");
}

#[test]
fn the_readonly_conformance_passes_the_daily_rate_sample() {
    let (runner, sample) = (
        path("examples/provider-mock/conformance.py"),
        path("examples/provider-synth-usdjpy/provider.py"),
    );
    let (code, text) = conformance(&runner, "--readonly", &sample);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("適合: 落ちた検査なし"), "{text}");
}

#[test]
fn the_story_check_passes_and_each_broken_rule_is_caught() {
    let checker = path("examples/provider-series/story_check.py");
    let (code, text) = python_tools::python(&[&checker]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("結果: 全部合格"), "{text}");
    for broken in ["1", "2", "3"] {
        let (code, text) = python_tools::python(&[&checker, "--mutate", broken]);
        assert_eq!(
            code, 1,
            "--mutate {broken} must differ from the table: {text}"
        );
    }
}

/// The range of versions the runner sends in `hello` is the range the command speaks
/// (`qrp_provider::session::SUPPORTED`): a provider the command connects to must not fail the
/// runner for a version, and the two places are the same numbers (旧Issue 1838).
#[test]
fn the_conformance_runner_sends_the_range_the_command_speaks() {
    let dir = path("examples/provider-mock");
    let code = "import sys; sys.path.insert(0, sys.argv[1]); import conformance; print(conformance.PROTOCOL_MIN, conformance.PROTOCOL_MAX)";
    let (status, text) = python_tools::python(&["-c", code, &dir]);
    assert_eq!(status, 0, "{text}");
    let supported = qrp_provider::session::SUPPORTED;
    assert_eq!(
        text.trim(),
        format!("{} {}", supported.min, supported.max),
        "conformance.py's PROTOCOL_MIN/PROTOCOL_MAX and SUPPORTED in crates/qrp-provider/src/session.rs differ"
    );
}

/// The runner against fixed peers: 0.1 only, 0.2 only, a range that does not overlap, data only
/// (no account, no orders), and orders without a rule set (`conformance_peers_test.py`).
#[test]
fn the_conformance_runner_passes_the_peers_the_command_connects_to_and_fails_the_others() {
    let (code, text) =
        python_tools::python(&[&path("examples/provider-mock/conformance_peers_test.py")]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("OK"), "{text}");
}

/// The declaration of instruments (`instruments`, optional, proposed): a made-up pair that is not in
/// any fixed table passes by its declaration alone, in any order; a declaration that could mix up
/// digits, tick or pip, an undeclared instrument that is answered, and a synthetic instrument on a door
/// for real orders are stopped (`instruments_test.py`).
#[test]
fn the_conformance_runner_checks_the_declared_instruments() {
    let (code, text) = python_tools::python(&[&path("examples/provider-mock/instruments_test.py")]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("OK"), "{text}");
}

/// The synthetic provider that holds a spot and a CFD of the same underlying under two market codes
/// (a trial of a shape, not a rule of the spec): the sending gate, the terms in time, the old
/// provider, and the rows that come back (`examples/provider-synth-cfd/cfd_scenarios_test.py`).
#[test]
fn the_synthetic_cfd_provider_never_turns_a_cfd_it_cannot_take_into_a_spot_order() {
    let (code, text) =
        python_tools::python(&[&path("examples/provider-synth-cfd/cfd_scenarios_test.py")]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("OK"), "{text}");
}

/// The command's own bundled provider `synth-fx` (0.2 only, data only: no account, no orders)
/// passes `--readonly`; what is declared but not read is said (旧Issue 1838).
#[test]
fn the_readonly_conformance_passes_the_bundled_synth_fx() {
    let runner = path("examples/provider-mock/conformance.py");
    let (code, text) = python_tools::python(&[
        &runner,
        "--readonly",
        "--",
        env!("CARGO_BIN_EXE_quantsdig"),
        "__provider",
        "synth-fx",
    ]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("適合: 落ちた検査なし"), "{text}");
    assert!(!text.contains("FAIL"), "{text}");
    assert!(
        text.contains("ただし実データの検査は未実行: 11"),
        "the declared-only line is said: {text}"
    );
}

/// The English output of the three tools (`--lang en`): every Japanese message of a tool has an
/// English one in its catalog, the English keeps the holes in order, and the same input gives the
/// same lines and the same exit code in both languages with no Japanese left in English
/// (`i18n_catalog_test.py`; the Japanese output is what the tests above read).
#[test]
fn the_english_output_of_the_checking_tools_matches_the_japanese_one() {
    let (code, text) =
        python_tools::python(&[&path("examples/provider-mock/i18n_catalog_test.py")]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("OK"), "{text}");
}

/// The kit says no only where the Service says no (旧番号 1502): the kit's copy of the Service's
/// verdicts gives every case of the shared table the Service's own verdict (the Service's side is
/// `provider_data/verdict_table_test.rs`), the two tools carry the same copy, and each deliberate
/// mistake of `mistakes_provider.py` is stopped or let through by `conformance.py` and
/// `pit_check.py` as `tests/golden/provider_mistakes.json` says
/// (`provider_data/mistakes_test.rs` runs the same mistakes through the Service).
#[test]
fn the_kits_checks_say_no_only_where_the_service_says_no() {
    let (code, text) =
        python_tools::python(&[&path("examples/provider-mock/service_verdicts_test.py")]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("OK"), "{text}");
}

/// The text mode of Python on Windows writes `\r\n`; the tests compare lines with `\n` (the pit_check
/// test of a name with a hyphen failed there for it). Written by hand here, so that Linux and Mac run it too.
#[test]
fn the_output_of_a_python_tool_is_read_with_the_line_end_as_lf() {
    let (code, text) =
        python_tools::python(&["-c", "import sys; sys.stdout.buffer.write(b'a\\r\\nb\\n')"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(text, "a\nb\n");
}
