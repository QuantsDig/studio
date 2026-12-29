//! The `files` step of a provider's `install` (docs/spec/provider.md §10.1): copies what the
//! user placed next to `provider.json` into `<data root>/providers/<name>/app/`.
//!
//! Only regular files and directories are copied (a symbolic link is refused), nothing is deleted,
//! and the copy can be repeated with the same result. Every write is under `app/`.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// The most one `files` step copies: a provider's own program is small, so a larger tree is
/// refused instead of filling the disk.
const MAX_FILES: usize = 2_000;
const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Default)]
struct Tally {
    files: usize,
    bytes: u64,
}

/// Copies `from` (a file or a directory) to `to`. For a file, `to` is the destination file, or an
/// existing/`.` directory to put it into under its own name. Returns the number of files copied.
pub fn copy_files(from: &Path, to: &Path) -> Result<usize, String> {
    // `.` in the destination ("." puts it into the app directory itself) is dropped.
    let text = to.to_string_lossy();
    let into_dir = text == "." || text.ends_with("/.") || text.ends_with("\\.");
    let to: PathBuf = to
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();
    let to = to.as_path();
    if to.starts_with(from) {
        return Err(format!(
            "{}: the destination is inside the source",
            to.display()
        ));
    }
    let meta = fs::symlink_metadata(from).map_err(|e| format!("{}: {e}", from.display()))?;
    let mut tally = Tally::default();
    if meta.is_dir() {
        copy_dir(from, to, &mut tally)?;
    } else if meta.is_file() {
        let target = if into_dir || to.is_dir() || to.file_name().is_none() {
            to.join(from.file_name().ok_or("the source has no file name")?)
        } else {
            to.to_path_buf()
        };
        copy_one(from, &target, &meta, &mut tally)?;
    } else {
        return Err(format!(
            "{}: a symbolic link or a special file is not copied",
            from.display()
        ));
    }
    Ok(tally.files)
}

fn copy_dir(from: &Path, to: &Path, tally: &mut Tally) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let mut entries: Vec<_> = fs::read_dir(from)
        .map_err(|e| format!("{}: {e}", from.display()))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{}: {e}", from.display()))?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let target = to.join(entry.file_name());
        let meta = fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.is_dir() {
            copy_dir(&path, &target, tally)?;
        } else if meta.is_file() {
            copy_one(&path, &target, &meta, tally)?;
        } else {
            return Err(format!(
                "{}: a symbolic link or a special file is not copied",
                path.display()
            ));
        }
    }
    Ok(())
}

fn copy_one(from: &Path, to: &Path, meta: &fs::Metadata, tally: &mut Tally) -> Result<(), String> {
    tally.files += 1;
    tally.bytes += meta.len();
    if tally.files > MAX_FILES || tally.bytes > MAX_BYTES {
        return Err(format!(
            "more than {MAX_FILES} files or {} MiB: a provider's program is not that large",
            MAX_BYTES / 1024 / 1024
        ));
    }
    let fail = |e: io::Error| format!("{}: {e}", to.display());
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(fail)?;
    }
    // Written under another name and renamed over, so a running copy of the file (a program in use)
    // is replaced instead of refusing the write.
    let mut staged = to.as_os_str().to_owned();
    staged.push(".qrp-new");
    let staged = std::path::PathBuf::from(staged);
    fs::copy(from, &staged).map_err(fail)?;
    fs::rename(&staged, to).map_err(fail)
}

/// Where a Python of minor version `need` or later may be, in the order tried: the one named
/// by `QRP_PYTHON`, then `python3` and `python3.<need>`… (the lowest adequate version first,
/// as the pinned wheels are of the versions at the declaration's time) in the directories of
/// `PATH` and in the places a Service started at login does not have on its `PATH`: the
/// user's `~/.local/bin`, Homebrew's, `/usr/local/bin`, and the interpreters uv keeps
/// (`~/.local/share/uv/python/*/bin`). Only files that exist are returned.
pub fn pythons(need: u32) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    if let Some(home) = &home {
        dirs.push(home.join(".local/bin"));
    }
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    if let Some(home) = &home {
        let kept = home.join(".local/share/uv/python");
        let mut inside: Vec<PathBuf> = fs::read_dir(&kept)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path().join("bin"))
            .collect();
        inside.sort();
        dirs.extend(inside);
    }
    pythons_in(
        std::env::var_os("QRP_PYTHON").map(PathBuf::from),
        &dirs,
        need,
    )
}

fn pythons_in(named: Option<PathBuf>, dirs: &[PathBuf], need: u32) -> Vec<PathBuf> {
    let mut names = vec!["python3".to_owned()];
    names.extend((need..need + 8).map(|minor| format!("python3.{minor}")));
    let mut out: Vec<PathBuf> = named.into_iter().collect();
    for name in &names {
        for dir in dirs {
            let path = dir.join(name);
            if dir.is_absolute() && path.is_file() && !out.contains(&path) {
                out.push(path);
            }
        }
    }
    out
}

/// The `venv` step of a provider's `install` (docs/spec/provider.md §10.1): an environment of the
/// provider's own in `<place>/venv`, with exactly the declared requirements in it.
///
/// `python` is the interpreter to use (the tests'); without one, the first of [`pythons`] that
/// is the declared version or a later one.
///
/// The calls are fixed: `<python> -m venv`, then the environment's own
/// `python -m pip install --isolated --no-deps --only-binary=:all: --require-hashes --index-url
/// <index> -r <the list>`. Every requirement is pinned to one version and its hashes and comes
/// from the declared index only (`--isolated` leaves the user's pip settings and `PIP_*`
/// variables out). No build step of a distribution runs in that call (`--only-binary`).
///
/// A requirement with `source` has no wheel: after the wheels are in, a second call builds it
/// from its one pinned sdist inside the environment (`--no-build-isolation --no-binary <names>`),
/// so the build uses only the build tools of the same list (nothing unpinned is fetched for it).
/// Repeating the step gives the same environment. Returns what was done, in words.
pub fn make_venv(
    spec: &qrp_provider::manifest::VenvSpec,
    place: &Path,
    python: Option<&std::ffi::OsStr>,
) -> Result<String, String> {
    use std::process::Command;
    let run = |command: &mut Command, what: &str| -> Result<String, String> {
        // Python and pip are console programs too: no window for them on Windows.
        let out = qrp_provider::session::no_window(command)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("{what}: {e}"))?;
        if !out.status.success() {
            let text = String::from_utf8_lossy(&out.stderr);
            let tail: Vec<&str> = text.lines().rev().take(8).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            return Err(format!(
                "{what} が失敗しました({}): {}",
                out.status,
                tail.join(" / ")
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    // The interpreter: the first of the candidates that is the declared version or a later one.
    let minor =
        |version: &str| -> Option<u32> { version.strip_prefix("3.").and_then(|m| m.parse().ok()) };
    let need = minor(&spec.python);
    let candidates: Vec<PathBuf> = match python {
        Some(one) => vec![PathBuf::from(one)],
        None => pythons(need.unwrap_or(0)),
    };
    let mut seen: Vec<String> = Vec::new();
    let mut chosen = None;
    for candidate in &candidates {
        let shown = candidate.display();
        match run(
            Command::new(candidate)
                .args(["-c", "import sys; print('%d.%d' % sys.version_info[:2])"]),
            &format!("{shown} の版の確認"),
        ) {
            Ok(found) => {
                let found = found.trim().to_owned();
                if matches!((minor(&found), need), (Some(have), Some(need)) if have >= need) {
                    chosen = Some((candidate.clone(), found));
                    break;
                }
                seen.push(format!("{shown} は Python {found}"));
            }
            Err(e) => seen.push(e),
        }
    }
    let Some((python, found)) = chosen else {
        let seen = if seen.is_empty() {
            "python3 が見つかりません".to_owned()
        } else {
            seen.join("、")
        };
        return Err(format!(
            "Python {} 以上が要ります({seen})。入れたあとも見つからないときは、環境変数 QRP_PYTHON にその python のフルパスを書いて Service を起動し直してください",
            spec.python
        ));
    };
    let shown = python.display().to_string();
    // The lists pip reads: each line one requirement with its hashes.
    let lines = |source: bool| -> String {
        let mut text = String::new();
        for requirement in spec.requirements.iter().filter(|r| r.source == source) {
            text.push_str(&format!("{}=={}", requirement.name, requirement.version));
            for hash in &requirement.sha256 {
                text.push_str(&format!(" --hash=sha256:{hash}"));
            }
            text.push('\n');
        }
        text
    };
    fs::create_dir_all(place).map_err(|e| format!("{}: {e}", place.display()))?;
    let venv = place.join("venv");
    let inner = venv.join("bin").join("python");
    // Only an environment this step made is written into: a link (to an environment of the
    // user's own, such as a conda one) or a directory that is not a venv is never installed
    // into, whatever its Python.
    match fs::symlink_metadata(&venv) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(format!(
                "{} はシンボリックリンクです。QuantsDig はリンク先の環境には入れません。このリンクを片付けてから、準備をやり直してください(QuantsDig が専用の環境を作ります)",
                venv.display()
            ));
        }
        Ok(meta) if !meta.is_dir() || !venv.join("pyvenv.cfg").is_file() => {
            return Err(format!(
                "{} は QuantsDig が作った環境ではありません。片付けてから、準備をやり直してください",
                venv.display()
            ));
        }
        _ => {}
    }
    if inner.exists() {
        // An environment that is already there (an earlier try) is used as it is, when its
        // interpreter is the declared version or a later one.
        let has = run(
            Command::new(&inner).args(["-c", "import sys; print('%d.%d' % sys.version_info[:2])"]),
            &format!("{} の版の確認", inner.display()),
        )?;
        let has = has.trim();
        if !matches!((minor(has), need), (Some(have), Some(need)) if have >= need) {
            return Err(format!(
                "既にある環境 {} は Python {has} です(Python {} 以上が要ります)。この環境を片付けてから、準備をやり直してください",
                venv.display(),
                spec.python
            ));
        }
    } else {
        run(
            Command::new(&python).arg("-m").arg("venv").arg(&venv),
            &format!("{shown} -m venv"),
        )?;
    }
    let pip = |list: &Path, text: String, build: &[&str]| -> Result<(), String> {
        fs::write(list, text).map_err(|e| format!("{}: {e}", list.display()))?;
        run(
            Command::new(&inner)
                .args([
                    "-m",
                    "pip",
                    "install",
                    "--isolated",
                    "--disable-pip-version-check",
                ])
                .args([
                    "--no-input",
                    "--no-deps",
                    "--only-binary=:all:",
                    "--require-hashes",
                ])
                .args(build)
                .arg("--index-url")
                .arg(&spec.index)
                .arg("-r")
                .arg(list),
            "pip install",
        )
        .map(|_| ())
    };
    pip(&place.join("venv-requirements.txt"), lines(false), &[])?;
    let sources: Vec<&str> = spec
        .requirements
        .iter()
        .filter(|r| r.source)
        .map(|r| r.name.as_str())
        .collect();
    if !sources.is_empty() {
        pip(
            &place.join("venv-source-requirements.txt"),
            lines(true),
            &["--no-build-isolation", "--no-binary", &sources.join(",")],
        )?;
    }
    Ok(format!(
        "Python {found} の環境 {} に {} 個を入れました",
        venv.display(),
        spec.requirements.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The interpreters are looked for beyond `python3` on `PATH`: the one named first, then
    /// `python3` and the versioned names from the needed version up, each in the order of
    /// the directories; what is not a file, or below the needed version by name, is left out.
    #[test]
    fn a_python_is_looked_for_by_its_versioned_names_in_every_directory() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        for (place, name) in [
            (&a, "python3"),
            (&b, "python3"),
            (&b, "python3.11"),
            (&b, "python3.12"),
            (&a, "python3.13"),
        ] {
            fs::create_dir_all(place).unwrap();
            fs::write(place.join(name), "").unwrap();
        }
        fs::create_dir_all(a.join("python3.12")).unwrap();
        let named = dir.path().join("mine");
        assert_eq!(
            pythons_in(
                Some(named.clone()),
                &[a.clone(), b.clone(), "rel".into()],
                12
            ),
            [
                named,
                a.join("python3"),
                b.join("python3"),
                b.join("python3.12"),
                a.join("python3.13")
            ]
        );
        assert!(pythons_in(None, &[], 12).is_empty());
    }

    #[test]
    fn a_tree_is_copied_again_with_the_same_result() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a.py"), "a").unwrap();
        fs::write(src.join("sub/b.py"), "b").unwrap();
        let app = dir.path().join("app");
        assert_eq!(copy_files(&src, &app.join("x")).unwrap(), 2);
        fs::write(src.join("a.py"), "a2").unwrap();
        assert_eq!(copy_files(&src, &app.join("x")).unwrap(), 2);
        assert_eq!(fs::read_to_string(app.join("x/a.py")).unwrap(), "a2");
        assert_eq!(fs::read_to_string(app.join("x/sub/b.py")).unwrap(), "b");
        assert!(!app.join("x/a.py.qrp-new").exists());
    }

    #[test]
    fn a_file_goes_to_a_path_or_into_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("p.py");
        fs::write(&file, "p").unwrap();
        let app = dir.path().join("app");
        copy_files(&file, &app.join("main.py")).unwrap();
        assert!(app.join("main.py").exists());
        fs::create_dir_all(app.join("lib")).unwrap();
        copy_files(&file, &app.join("lib")).unwrap();
        assert!(app.join("lib/p.py").exists());
        copy_files(&file, &app.join(".")).unwrap();
        assert!(app.join("p.py").exists());
        let fresh = dir.path().join("fresh");
        copy_files(&file, &fresh.join(".")).unwrap();
        assert!(
            fresh.join("p.py").is_file(),
            "'.' means the directory, even when it is new"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_is_refused_and_the_source_must_exist() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(dir.path().join("secret"), "s").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret"), src.join("link")).unwrap();
        let error = copy_files(&src, &dir.path().join("app")).unwrap_err();
        assert!(error.contains("symbolic link"), "{error}");
        assert!(!dir.path().join("app/link").exists());
        assert!(copy_files(&dir.path().join("none"), &dir.path().join("app")).is_err());
    }

    #[test]
    fn a_destination_inside_the_source_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), "a").unwrap();
        let error = copy_files(dir.path(), &dir.path().join("app")).unwrap_err();
        assert!(error.contains("inside the source"), "{error}");
        assert!(!dir.path().join("app").exists());
    }

    #[test]
    fn a_large_tree_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        fs::create_dir_all(&src).unwrap();
        for i in 0..=MAX_FILES {
            fs::write(src.join(format!("{i}")), "").unwrap();
        }
        assert!(
            copy_files(&src, &dir.path().join("app"))
                .unwrap_err()
                .contains("not that large")
        );
    }
}
