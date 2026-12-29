//! A handed-out build keeps `import alt` shut where the expression is read
//! (`qrp_dsl::shut_import_kinds`, docs/spec/runtime.md 1.11): the compile refuses the line
//! with `DSL_FEATURE_SHUT`, and a program without one is as before. Its own test file: the
//! setting is the process's.

use qrp_dsl::{Mode, Program, shut_import_kinds};

const WITH: &str = "import primary jquants.equity.daily as c\nimport alt mock.d.v1 key X max_age none as f\nif(c.close > 0, f.x, 0)";
const WITHOUT: &str = "import primary jquants.equity.daily as c\nc.close";

#[test]
fn the_compile_refuses_the_line_of_a_kind_that_is_shut() {
    let compile = |source: &str| Program::compile(source, Mode::Strategy, &[]);
    assert!(compile(WITH).is_ok());
    shut_import_kinds(&["alt"]);
    let refused = compile(WITH).unwrap_err();
    assert_eq!(refused[0].code, "DSL_FEATURE_SHUT", "{refused:?}");
    assert!(compile(WITHOUT).is_ok());
    // Another kind shut shuts nothing here; none shut opens it again.
    shut_import_kinds(&["other"]);
    assert!(compile(WITH).is_ok());
    shut_import_kinds(&["alt"]);
    shut_import_kinds(&[]);
    assert!(compile(WITH).is_ok());
}
