//! The declarations shipped under `examples/` are read by the same loader as a placed file.
//! A change to the loader's rules, or to an example, that makes one of them unreadable fails here.

use std::path::{Path, PathBuf};

use qrp_provider::Manifest;

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

#[test]
fn every_example_declaration_loads() {
    let mut seen = 0;
    for provider in std::fs::read_dir(examples()).unwrap() {
        let dir = provider.unwrap().path();
        for sub in ["", "attach", "spawn"] {
            let file = dir.join(sub).join("provider.json");
            if file.is_file() {
                Manifest::load(&file).unwrap_or_else(|e| panic!("{}: {}", file.display(), e.0));
                seen += 1;
            }
        }
    }
    assert!(seen >= 5, "found only {seen} declarations");
    // The connectors kept apart (QRP_PRIVATE_EXAMPLES) are read by the same loader.
    if let Some(named) = std::env::var_os("QRP_PRIVATE_EXAMPLES") {
        let mut kept_apart = 0;
        for provider in std::fs::read_dir(&named).unwrap() {
            let dir = provider.unwrap().path();
            for sub in ["", "attach", "spawn", "account"] {
                let file = dir.join(sub).join("provider.json");
                if file.is_file() {
                    Manifest::load(&file).unwrap_or_else(|e| panic!("{}: {}", file.display(), e.0));
                    kept_apart += 1;
                }
            }
        }
        assert!(kept_apart > 0, "{named:?} holds no declaration");
    }
}
