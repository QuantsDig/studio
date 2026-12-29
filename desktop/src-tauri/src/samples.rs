//! The samples a distribution may carry (runtime.md §1.5): `dist/samples/features/*.json` and
//! `dist/samples/strategies/*.json` are saved into the Service once, through the same
//! `POST /api/features` and `POST /api/strategies` the screen uses. This repository's app
//! bundles none; a distribution adds the directory to the dist before the installer is built.
//! A file is an ordinary request body; the app adds `human_confirmed`.

use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// In the app's home: the files already saved (`features/<name>`), one per line. Saving appends
/// only, so a file is never saved twice.
const LOADED: &str = "samples-loaded.txt";
/// The code of the Service's refusal of a Feature whose name another Feature uses.
const NAME_TAKEN: &str = "FEATURE_NAME_TAKEN";

/// Saves the samples of `dist` that `home` has not loaded yet into the Service at `port`.
/// A Feature whose name is already used is skipped for good; any other failure stops the rest
/// (they are tried again at the next start). Returns what happened, one line per file saved,
/// skipped or failed; nothing at all when `dist` has no `samples`.
pub fn load(dist: &Path, home: &Path, port: u16) -> Vec<String> {
    let mut notes = Vec::new();
    let loaded_path = home.join(LOADED);
    let mut loaded: Vec<String> = fs::read_to_string(&loaded_path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    for (kind, path) in [
        ("features", "/api/features"),
        ("strategies", "/api/strategies"),
    ] {
        for file in json_files(&dist.join("samples").join(kind)) {
            let name = format!("{kind}/{}", file.file_name().unwrap().to_string_lossy());
            if loaded.contains(&name) {
                continue;
            }
            let result = fs::read_to_string(&file)
                .map_err(|e| format!("{e}"))
                .and_then(|text| confirmed(&text))
                .and_then(|body| post(port, path, &body));
            match result {
                Ok(()) => {
                    loaded.push(name.clone());
                    // The record is written after each file: a stop in the middle keeps it.
                    let _ = fs::write(&loaded_path, loaded.join("\n") + "\n");
                    notes.push(format!("sample saved: {name}"));
                }
                // The person already has a Feature of this name (one of their own, or the
                // sample saved before the record was kept): theirs stays, the sample is
                // recorded as done so that it is not tried at every start, and the rest go on.
                Err(error) if error.contains(NAME_TAKEN) => {
                    loaded.push(name.clone());
                    let _ = fs::write(&loaded_path, loaded.join("\n") + "\n");
                    notes.push(format!("sample skipped: {name}: the name is already used"));
                }
                Err(error) => {
                    notes.push(format!("sample failed: {name}: {error}"));
                    return notes;
                }
            }
        }
    }
    notes
}

/// The `*.json` files of `dir` by name; none when there is no such directory.
fn json_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    files
}

/// The request body of `text` (a JSON object) with `human_confirmed: true` as its last member,
/// which wins over one the file has.
fn confirmed(text: &str) -> Result<String, String> {
    let body = text.trim();
    let inner = body
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .ok_or("the file is not a JSON object")?;
    let sep = if inner.trim().is_empty() { "" } else { "," };
    Ok(format!("{{{inner}{sep}\"human_confirmed\":true}}"))
}

/// `POST path` with a JSON `body`; an error unless the Service answers 200.
fn post(port: u16, path: &str, body: &str) -> Result<(), String> {
    let mut stream =
        TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(5))
            .map_err(|e| format!("connect: {e}"))?;
    let timeout = Some(Duration::from_secs(60));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("write: {e}"))?;
    let mut answer = String::new();
    stream
        .read_to_string(&mut answer)
        .map_err(|e| format!("read: {e}"))?;
    if answer.starts_with("HTTP/1.1 200") {
        return Ok(());
    }
    let reason = answer.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    Err(format!(
        "{} {}",
        answer.lines().next().unwrap_or("no answer"),
        reason.chars().take(300).collect::<String>()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// The requests a stand-in Service saw: the path and the body.
    type Seen = Arc<Mutex<Vec<(String, String)>>>;

    /// A Service stand-in: records every request (the path and the body) and answers `status`
    /// to those whose body holds `reject`.
    fn serve(reject: &'static str) -> (u16, Seen) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = stream.read(&mut chunk).unwrap();
                    request.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&request).into_owned();
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let length: usize = head
                            .lines()
                            .find_map(|l| l.strip_prefix("Content-Length: "))
                            .map_or(0, |v| v.trim().parse().unwrap());
                        if body.len() >= length {
                            let path = head.split(' ').nth(1).unwrap().to_owned();
                            let status = if body.contains(reject) {
                                "HTTP/1.1 400 Bad Request"
                            } else {
                                "HTTP/1.1 200 OK"
                            };
                            record.lock().unwrap().push((path, body.to_owned()));
                            // A body that holds `taken` is refused as a name already used.
                            let answer = if body.contains("taken") {
                                "{\"error\":{\"code\":\"FEATURE_NAME_TAKEN\"}}"
                            } else {
                                "{}"
                            };
                            let _ = write!(
                                stream,
                                "{status}\r\nContent-Length: {}\r\n\r\n{answer}",
                                answer.len()
                            );
                            break;
                        }
                    }
                }
            }
        });
        (port, seen)
    }

    /// A new empty directory under the system temp dir, removed when dropped.
    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Dir {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("quantsdig-samples-{}-{n}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Dir(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn dist_with(files: &[(&str, &str)]) -> Dir {
        let dir = Dir::new();
        for (name, text) in files {
            let path = dir.path().join("samples").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        dir
    }

    #[test]
    fn the_body_gets_human_confirmed_last() {
        assert_eq!(
            confirmed(" {\"name\":\"a\",\"human_confirmed\":false}\n").unwrap(),
            "{\"name\":\"a\",\"human_confirmed\":false,\"human_confirmed\":true}"
        );
        assert_eq!(confirmed("{}").unwrap(), "{\"human_confirmed\":true}");
        assert!(confirmed("[1]").is_err());
    }

    #[test]
    fn samples_are_saved_once_features_first() {
        let (port, seen) = serve("never");
        let dist = dist_with(&[
            ("strategies/01-s1.json", "{\"name\":\"s1\"}"),
            ("features/f2.json", "{\"name\":\"f2\"}"),
            ("features/f1.json", "{\"name\":\"f1\"}"),
            ("features/readme.txt", "not a sample"),
        ]);
        let home = Dir::new();
        let notes = load(dist.path(), home.path(), port);
        assert_eq!(notes.len(), 3, "{notes:?}");
        let paths: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|(p, _)| p.clone())
            .collect();
        assert_eq!(paths, ["/api/features", "/api/features", "/api/strategies"]);
        assert!(seen.lock().unwrap()[0].1.contains("\"f1\""));
        assert!(
            seen.lock().unwrap()[0]
                .1
                .ends_with("\"human_confirmed\":true}")
        );
        // A second start saves nothing more.
        assert!(load(dist.path(), home.path(), port).is_empty());
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    #[test]
    fn a_refused_sample_stops_the_rest_and_is_tried_again_next_time() {
        let (port, seen) = serve("bad");
        let dist = dist_with(&[
            ("features/a.json", "{\"name\":\"a\"}"),
            ("features/b.json", "{\"name\":\"bad\"}"),
            ("features/c.json", "{\"name\":\"c\"}"),
        ]);
        let home = Dir::new();
        let notes = load(dist.path(), home.path(), port);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[1].starts_with("sample failed: features/b.json: HTTP/1.1 400"));
        assert_eq!(seen.lock().unwrap().len(), 2);
        // `a` is recorded; the next start tries `b` again, not `a`.
        let _ = load(dist.path(), home.path(), port);
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    #[test]
    fn a_sample_whose_name_is_already_used_is_skipped_for_good() {
        let (port, seen) = serve("taken");
        let dist = dist_with(&[
            ("features/a.json", "{\"name\":\"a\"}"),
            ("features/b.json", "{\"name\":\"taken\"}"),
            ("features/c.json", "{\"name\":\"c\"}"),
        ]);
        let home = Dir::new();
        let notes = load(dist.path(), home.path(), port);
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(notes[1].starts_with("sample skipped: features/b.json"));
        assert_eq!(notes[2], "sample saved: features/c.json");
        // The next start asks for none of them again.
        assert!(load(dist.path(), home.path(), port).is_empty());
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    #[test]
    fn no_samples_directory_is_nothing_to_do() {
        let dist = Dir::new();
        let home = Dir::new();
        assert!(load(dist.path(), home.path(), 9).is_empty());
        assert!(!home.path().join(LOADED).exists());
    }
}
