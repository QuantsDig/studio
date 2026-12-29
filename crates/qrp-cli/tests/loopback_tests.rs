//! A test that starts a Service which `lan-access` or `public-demo` opens to every interface must keep it on
//! loopback (`QRP_TEST_LOOPBACK_ONLY=1`, service.rs): the Service of such a test runs from a copy of the binary in a
//! throw-away folder, and the firewall of Windows asks about a program it has not seen listening on all interfaces,
//! at every run (a screen of its own each time, 旧Issue 2063). This scan reads the files of `tests/` and stops a
//! file that writes one of the two files without passing the variable.

use std::fs;
use std::path::PathBuf;

#[test]
fn a_test_that_opens_the_service_wide_keeps_it_on_loopback() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let own = "loopback_tests.rs";
    let mut opening = 0;
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "rs") || path.file_name().unwrap() == own {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        // The names of the two files, as a test writes them (a path or the home's own method).
        let opens = [
            "\"lan-access\"",
            "\"public-demo\"",
            "lan_access_file",
            "public_demo_file",
        ]
        .iter()
        .any(|name| text.contains(name));
        if opens {
            opening += 1;
            assert!(
                text.contains("QRP_TEST_LOOPBACK_ONLY"),
                "{} writes `lan-access` or `public-demo` and does not pass QRP_TEST_LOOPBACK_ONLY=1 to the Service \
                 it starts (it would listen on every interface, and Windows asks about it each run)",
                path.display()
            );
        }
    }
    assert!(
        opening >= 1,
        "no test file opens the Service wide any more: is this scan still reading the right names?"
    );
}
