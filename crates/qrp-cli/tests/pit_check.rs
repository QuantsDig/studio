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
