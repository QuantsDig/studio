//! The speed bench's event that is run by a program outside this binary (docs/spec/runtime.md §1, "外の子の種目"):
//! a child program `qrp-accel-bench`, found beside this binary (or at the path of `QRP_BENCH_ACCEL`), works out the
//! trades and profits of many crosses of two moving means over invented prices on the CPU and on a graphics
//! processor, and says how the two compare. It is a build part this binary does not carry: where the child is not
//! found the event says that (`child_found: false` and why) and nothing else changes. Nothing is read of a home
//! or the Data Plane, nothing is sent, and its result is never a body that is sent (it is not in
//! [`crate::bench::SENDABLE`]); it stays in this process's memory until the Service ends.
//!
//! What this side keeps to, whatever the child says (the numbers a person reads):
//! - the ratio is of the whole graphics run against the CPU doing the same work in its fair form (`events`: only
//!   the changes of the state are walked), and is shown only when the child's answers agree with the CPU's and
//!   with the exact reference (no difference at all), the adapter is a real one (not a software renderer) and the
//!   stage ran to its end. Otherwise `ratio` is null and `ratio_hidden` says why.
//! - the work is the simple rule of the child (quantity 1, no costs, no stops, fill at the close): the ratio is not
//!   the ratio of the product's trial, whose judgement is heavier. The report says so (`rule`).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde_json::{Value, json};

/// The name the result carries.
pub const NAME: &str = "accel-cross-1";
/// The child program's file name (without the system's suffix).
const CHILD: &str = "qrp-accel-bench";
/// The path of the child, where it is not beside this binary.
const CHILD_ENV: &str = "QRP_BENCH_ACCEL";
/// The numbers of pairs (crosses) a stage may be of, one stage each: no other count is offered, so that results are
/// set beside each other.
pub const STAGES_OFFERED: [u64; 4] = [1_000, 10_000, 100_000, 1_000_000];
/// The stages run when none is named.
pub const STAGES_DEFAULT: [u64; 3] = [1_000, 10_000, 100_000];
/// How long the child may take to say what it finds (a driver that hangs must not hold the screen).
const PROBE_LIMIT: Duration = Duration::from_secs(30);

/// Why a start was refused.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// A run (of this event) is going on.
    Running,
    /// The child is not there, or no graphics processor of its own is: the text says why.
    Unavailable(String),
    /// The child could not be started.
    Failed(String),
}

#[derive(Default)]
struct State {
    /// What the child said of this machine (`probe`), once asked.
    probe: Option<Value>,
    /// The asking is going on.
    probing: bool,
    running: Option<Running>,
    /// When the last run ended (milliseconds since the epoch) and its report, or why it failed.
    last: Option<(u64, Result<Value, String>)>,
}

struct Running {
    since: u64,
    /// The last `progress` line of the child.
    step: Value,
    /// The stages told so far (after what this side keeps to).
    stages: Vec<Value>,
    stop_file: PathBuf,
}

/// The event: one run at a time, in a child process.
pub struct Accel {
    /// Where the child is, or `None`.
    child: Option<PathBuf>,
    state: Arc<Mutex<State>>,
}

impl Default for Accel {
    fn default() -> Self {
        Self::with_child(find_child())
    }
}

/// The child beside this binary, or at `QRP_BENCH_ACCEL`.
fn find_child() -> Option<PathBuf> {
    let found = |path: PathBuf| path.is_file().then_some(path);
    if let Some(path) = std::env::var_os(CHILD_ENV) {
        return found(PathBuf::from(path));
    }
    let beside = std::env::current_exe().ok()?;
    found(
        beside
            .parent()?
            .join(format!("{CHILD}{}", std::env::consts::EXE_SUFFIX)),
    )
}

impl Accel {
    /// The event over the child at `child` (`None` where there is none).
    pub fn with_child(child: Option<PathBuf>) -> Self {
        Self {
            child,
            state: Arc::default(),
        }
    }

    pub fn is_running(&self) -> bool {
        self.lock().running.is_some()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What the screen shows (`accel` of `GET /api/bench`). Where the child is there and has not been asked yet, it is
    /// asked once on a thread of its own (`checked: false` until it answers: ask again).
    pub fn state(&self) -> Value {
        let mut state = self.lock();
        if let Some(child) = &self.child
            && state.probe.is_none()
            && !state.probing
            && state.running.is_none()
        {
            state.probing = true;
            let (child, shared) = (child.clone(), Arc::clone(&self.state));
            std::thread::spawn(move || {
                let answer = probe(&child);
                let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                state.probe = Some(answer);
                state.probing = false;
            });
        }
        let view = view_of(self.child.is_some(), state.probe.as_ref());
        let (error, report) = match &state.last {
            Some((_, Ok(report))) => (Value::Null, report.clone()),
            Some((_, Err(error))) => (json!(error), Value::Null),
            None => (Value::Null, Value::Null),
        };
        json!({
            "child_found": self.child.is_some(),
            "checked": view["checked"],
            "usable": view["usable"],
            "adapter": view["adapter"],
            "cpu_threads": view["cpu_threads"],
            "reason": view["reason"],
            "bench": NAME,
            "stages_offered": STAGES_OFFERED,
            "stages_default": STAGES_DEFAULT,
            "running": state.running.as_ref().map(|run| json!({
                "since": run.since, "step": run.step, "stages": run.stages,
            })),
            "last": report,
            "error": error,
            "ended": state.last.as_ref().map(|(ended, _)| ended),
        })
    }

    /// Starts a run of `stages` (each of [`STAGES_OFFERED`]) on the graphics processor, unless one is going on or
    /// there is none to run on.
    pub fn start(&self, stages: &[u64]) -> Result<(), Refused> {
        let Some(child) = self.child.clone() else {
            return Err(Refused::Unavailable(
                view_of(false, None)["reason"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned(),
            ));
        };
        if self.lock().running.is_some() {
            return Err(Refused::Running);
        }
        // Ask now where it has not been asked (the answer is kept).
        let cached = self.lock().probe.clone();
        let answer = match cached {
            Some(answer) => answer,
            None => {
                let answer = probe(&child);
                self.lock().probe = Some(answer.clone());
                answer
            }
        };
        let view = view_of(true, Some(&answer));
        if view["usable"] != json!(true) {
            return Err(Refused::Unavailable(
                view["reason"].as_str().unwrap_or("").to_owned(),
            ));
        }
        let dir = Scratch::new().map_err(|e| Refused::Failed(format!("{e}")))?;
        let stop_file = dir.0.join("STOP");
        let list = stages
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let spawned = std::process::Command::new(&child)
            .args([
                "run",
                "--stages",
                &list,
                "--require-device",
                "--cpu-form",
                "events",
                "--stop-file",
            ])
            .arg(&stop_file)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| Refused::Failed(e.to_string()))?;
        let power = crate::bench::power();
        {
            let mut state = self.lock();
            if state.running.is_some() {
                // Another start came in between: this child is not followed.
                drop(state);
                let mut spawned = spawned;
                let _ = spawned.kill();
                let _ = spawned.wait();
                return Err(Refused::Running);
            }
            state.running = Some(Running {
                since: crate::clock::now_millis(),
                step: Value::Null,
                stages: Vec::new(),
                stop_file,
            });
        }
        let shared = Arc::clone(&self.state);
        std::thread::spawn(move || {
            let _dir = dir;
            follow(spawned, &shared, power);
        });
        Ok(())
    }

    /// Asks the run going on to stop after the stage it is in (the stop file): it ends with the stages it has and
    /// `stopped: true`. `false` where none is going on.
    pub fn stop(&self) -> bool {
        let state = self.lock();
        match &state.running {
            Some(run) => std::fs::write(&run.stop_file, b"stop").is_ok(),
            None => false,
        }
    }
}

/// A directory of one run, removed when the run ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> std::io::Result<Self> {
        static RUNS: AtomicU64 = AtomicU64::new(0);
        let run = RUNS.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "quantsdig-bench-accel-{}-{run}",
            std::process::id()
        ));
        std::fs::create_dir(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            eprintln!("quantsdig: remove {}: {error}", self.0.display());
        }
    }
}

/// Asks the child what it finds on this machine (`probe`): its `probe` line, or `{"error": why}` where it could not
/// be asked or did not answer within [`PROBE_LIMIT`].
fn probe(child: &Path) -> Value {
    let started = std::process::Command::new(child)
        .arg("probe")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn();
    let mut started = match started {
        Ok(started) => started,
        Err(error) => return json!({"error": error.to_string()}),
    };
    let mut stdout = started.stdout.take();
    let (sender, receiver) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = pipe.read_to_string(&mut text);
        }
        let _ = sender.send(text);
    });
    let text = match receiver.recv_timeout(PROBE_LIMIT) {
        Ok(text) => text,
        Err(_) => {
            let _ = started.kill();
            let _ = started.wait();
            let _ = reader.join();
            return json!({"error": format!("{} 秒で答えませんでした", PROBE_LIMIT.as_secs())});
        }
    };
    let _ = reader.join();
    let _ = started.wait();
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|line| line["kind"] == "probe")
        .unwrap_or_else(|| json!({"error": "probe の答えがありません"}))
}

/// What the screen reads of a `probe` answer: whether it was asked, whether a graphics processor of its own can be
/// used, which, and if not why.
fn view_of(child_found: bool, probe: Option<&Value>) -> Value {
    let no = |reason: &str, checked: bool| {
        json!({"checked": checked, "usable": false, "adapter": null, "cpu_threads": null,
               "reason": reason})
    };
    if !child_found {
        return no(
            "加速の測りの部品(qrp-accel-bench)がこの版に入っていません",
            true,
        );
    }
    let Some(probe) = probe else {
        return json!({"checked": false, "usable": false, "adapter": null, "cpu_threads": null,
                      "reason": null});
    };
    if let Some(error) = probe["error"].as_str() {
        return no(&format!("加速の測りの部品を呼べません: {error}"), true);
    }
    let threads = probe["cpu_threads"].clone();
    let adapter = probe["device"].clone();
    let (usable, reason) = if probe["built_with_device"] == json!(false) {
        (
            false,
            "この部品は機器を使わない形で作られています".to_owned(),
        )
    } else if adapter.is_null() {
        (
            false,
            format!(
                "機器が使えません: {}",
                probe["reason"].as_str().unwrap_or("理由は分かりません")
            ),
        )
    } else if adapter["software"] == json!(true) {
        (
            false,
            "ソフトウェアの描画しか無く、速さに意味がありません".to_owned(),
        )
    } else {
        (true, String::new())
    };
    json!({"checked": true, "usable": usable, "adapter": adapter, "cpu_threads": threads,
           "reason": if usable { Value::Null } else { json!(reason) }})
}

/// A `stage` line of the child, after what this side keeps to: `agrees` (every difference is 0 and the totals are the
/// CPU's; null where there is no graphics row), `estimated` (the CPU's time of the stage is taken from a sample), and
/// `ratio` kept only where it may be shown, else null with `ratio_hidden`.
fn checked_stage(line: &Value) -> Value {
    let mut stage = line.clone();
    if let Some(map) = stage.as_object_mut() {
        map.remove("kind");
    }
    let device = &line["device"];
    // A stage the stop file cut short was not compared (the pairs not run have no state): it is neither in
    // agreement nor a difference.
    let cut = device["stopped"] == json!(true);
    let agrees = if device.is_null() || cut {
        Value::Null
    } else {
        json!(
            device["diff_cpu"] == json!(0)
                && device["diff_exact"] == json!(0)
                && device["totals_same_as_cpu"] != json!(false)
        )
    };
    let hidden = if device.is_null() {
        Some("no_device")
    } else if device["adapter"]["software"] != json!(false) {
        Some("software")
    } else if cut {
        Some("stopped")
    } else if agrees != json!(true) {
        Some("differs")
    } else if line["cpu_form"] != "events" {
        Some("cpu_form")
    } else if !line["ratio"].is_number() {
        Some("no_ratio")
    } else {
        None
    };
    stage["agrees"] = agrees;
    stage["estimated"] = json!(line["int_full"] != json!(true));
    if let Some(why) = hidden {
        stage["ratio"] = Value::Null;
        stage["ratio_hidden"] = json!(why);
    } else {
        stage["ratio_hidden"] = Value::Null;
    }
    stage
}

/// Follows the child to its end and keeps how it ended.
fn follow(mut child: std::process::Child, shared: &Mutex<State>, power: Value) {
    let stderr = child
        .stderr
        .take()
        .map(|pipe| std::thread::spawn(move || crate::bench::end_of(pipe)));
    let (mut stopped, mut elapsed, mut done, mut error) = (false, Value::Null, false, None);
    if let Some(stdout) = child.stdout.take() {
        for line in std::io::BufRead::lines(std::io::BufReader::new(stdout)) {
            let Ok(line) = line else { break };
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match value["kind"].as_str() {
                Some("progress") => {
                    let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(run) = &mut state.running {
                        run.step = value;
                    }
                }
                Some("stage") => {
                    let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(run) = &mut state.running {
                        run.stages.push(checked_stage(&value));
                    }
                }
                Some("done") => {
                    done = true;
                    stopped = value["stopped"] == json!(true);
                    elapsed = value["elapsed_s"].clone();
                }
                Some("error") => {
                    error = Some(format!(
                        "{}: {}",
                        value["code"].as_str().unwrap_or("ERROR"),
                        value["message"].as_str().unwrap_or("")
                    ));
                }
                _ => {}
            }
        }
    }
    let stderr = stderr
        .and_then(|reading| reading.join().ok())
        .unwrap_or_default();
    let status = child.wait();
    let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
    let stages = state
        .running
        .take()
        .map(|run| run.stages)
        .unwrap_or_default();
    let ended = crate::clock::now_millis();
    let outcome = match status {
        Ok(status) if status.success() && done => {
            // false when any stage differs, true when some stage was compared and none differs, null when
            // nothing was compared (a stage cut short is not compared).
            let agrees = if stages.iter().any(|stage| stage["agrees"] == json!(false)) {
                json!(false)
            } else if stages.iter().any(|stage| stage["agrees"] == json!(true)) {
                json!(true)
            } else {
                Value::Null
            };
            let adapter = stages
                .iter()
                .map(|stage| stage["device"]["adapter"].clone())
                .find(|adapter| !adapter.is_null())
                .unwrap_or(Value::Null);
            let mut report = json!({
                "bench": NAME,
                "synthetic": true,
                "stopped": stopped,
                "elapsed_s": elapsed,
                "agrees": agrees,
                "adapter": adapter,
                "cpu_form": "events",
                "ratio_is_of": "the whole graphics run against the integer CPU doing the same work in its fair form, every core",
                "rule": {"quantity": 1, "costs": false, "stops": false, "fill": "close"},
                "not_the_product": true,
                "stages": stages,
                "power": power,
            });
            if let Value::Object(machine) = crate::bench::machine() {
                for (key, value) in machine {
                    report[key.as_str()] = value;
                }
            }
            Ok(report)
        }
        Ok(status) => Err(error.unwrap_or_else(|| format!("{status}: {}", stderr.trim()))),
        Err(e) => Err(e.to_string()),
    };
    state.last = Some((ended, outcome));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage(device: Value, ratio: Value) -> Value {
        json!({"kind": "stage", "n": 10000, "cpu_form": "events", "int_cpu_s": 2.0,
               "int_full": true, "device": device, "ratio": ratio})
    }

    fn good_device() -> Value {
        json!({"diff_cpu": 0, "diff_exact": 0, "totals_same_as_cpu": true, "stopped": false,
               "adapter": {"name": "Some Device", "backend": "Metal", "device_type": "Integrated",
                           "software": false}})
    }

    #[test]
    fn a_ratio_is_kept_only_where_everything_it_rests_on_holds() {
        let ok = checked_stage(&stage(good_device(), json!(2.4)));
        assert_eq!(ok["ratio"], json!(2.4));
        assert_eq!(
            (&ok["agrees"], &ok["ratio_hidden"], &ok["estimated"]),
            (&json!(true), &Value::Null, &json!(false))
        );
        assert!(ok.get("kind").is_none());
        let hidden = |device: Value, line_changes: &dyn Fn(&mut Value)| {
            let mut line = stage(device, json!(2.4));
            line_changes(&mut line);
            let shown = checked_stage(&line);
            assert_eq!(shown["ratio"], Value::Null);
            shown["ratio_hidden"].as_str().unwrap().to_owned()
        };
        let same = |_: &mut Value| {};
        // A difference from the CPU, from the exact reference, or in the totals.
        for key in ["diff_cpu", "diff_exact"] {
            let mut device = good_device();
            device[key] = json!(1);
            assert_eq!(hidden(device, &same), "differs");
        }
        let mut device = good_device();
        device["totals_same_as_cpu"] = json!(false);
        assert_eq!(hidden(device, &same), "differs");
        // A software renderer; a stage the stop file cut short; a CPU form that is not the fair one.
        let mut device = good_device();
        device["adapter"]["software"] = json!(true);
        assert_eq!(hidden(device, &same), "software");
        // A stage the stop file cut short, as the child tells it (nothing compared): neither agreeing nor a
        // difference.
        let cut = json!({"diff_cpu": null, "diff_exact": null, "compared_cpu": null, "compared_exact": null,
                         "trades": null, "totals_same_as_cpu": null, "stopped": true, "pairs_run": 1000,
                         "adapter": good_device()["adapter"].clone()});
        assert_eq!(hidden(cut.clone(), &same), "stopped");
        let shown = checked_stage(&stage(cut, json!(745.1)));
        assert_eq!(
            (&shown["agrees"], &shown["ratio"]),
            (&Value::Null, &Value::Null)
        );
        assert_eq!(
            hidden(good_device(), &|line| line["cpu_form"] = json!("plain")),
            "cpu_form"
        );
        // No graphics row, and an adapter the child did not describe at all.
        assert_eq!(hidden(Value::Null, &same), "no_device");
        let mut device = good_device();
        device["adapter"] = Value::Null;
        assert_eq!(hidden(device, &same), "software");
        // The CPU's time taken from a sample is said so.
        let mut line = stage(good_device(), json!(2.4));
        line["int_full"] = json!(false);
        assert_eq!(checked_stage(&line)["estimated"], json!(true));
    }

    #[test]
    fn what_the_child_finds_is_read_for_the_screen() {
        let none = view_of(false, None);
        assert_eq!(
            (&none["usable"], &none["checked"]),
            (&json!(false), &json!(true))
        );
        assert!(none["reason"].as_str().unwrap().contains("qrp-accel-bench"));
        let waiting = view_of(true, None);
        assert_eq!(
            (&waiting["checked"], &waiting["usable"]),
            (&json!(false), &json!(false))
        );
        let real = view_of(
            true,
            Some(
                &json!({"kind": "probe", "built_with_device": true, "cpu_threads": 8,
                         "device": good_device()["adapter"], "reason": null}),
            ),
        );
        assert_eq!(
            (&real["usable"], &real["reason"], &real["cpu_threads"]),
            (&json!(true), &Value::Null, &json!(8))
        );
        let software = view_of(
            true,
            Some(
                &json!({"built_with_device": true, "cpu_threads": 4, "reason": null,
                         "device": {"name": "llvmpipe", "backend": "Vulkan", "device_type": "Cpu", "software": true}}),
            ),
        );
        assert_eq!(software["usable"], json!(false));
        assert!(
            software["reason"]
                .as_str()
                .unwrap()
                .contains("ソフトウェア")
        );
        let without = view_of(
            true,
            Some(
                &json!({"built_with_device": true, "cpu_threads": 4, "device": null, "reason": "no adapter: x"}),
            ),
        );
        assert!(
            without["reason"]
                .as_str()
                .unwrap()
                .contains("no adapter: x")
        );
        let plain = view_of(
            true,
            Some(
                &json!({"built_with_device": false, "device": null, "reason": "built without the device feature"}),
            ),
        );
        assert_eq!(plain["usable"], json!(false));
        let broken = view_of(true, Some(&json!({"error": "boom"})));
        assert!(broken["reason"].as_str().unwrap().contains("boom"));
    }

    /// A child written as a shell script, as the real one is followed: its lines are taken, a stage that disagrees
    /// loses its ratio, the run ends with a report; a child that fails gives its own error line; the stop file is
    /// made where it is asked for.
    #[cfg(unix)]
    mod with_a_script {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        fn child_script(dir: &Path, body: &str) -> PathBuf {
            let path = dir.join("qrp-accel-bench");
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        const PROBE_OK: &str = r#"{"kind":"probe","protocol":1,"built_with_device":true,"cpu_threads":4,"device":{"name":"G","backend":"Metal","device_type":"Integrated","software":false},"reason":null}"#;

        fn wait_for_the_end(outside: &Accel) -> Value {
            for _ in 0..400 {
                if !outside.is_running() {
                    return outside.state();
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            panic!("the run did not end");
        }

        #[test]
        fn a_run_is_followed_to_its_report() {
            let dir = tempfile::tempdir().unwrap();
            let body = format!(
                r#"if [ "$1" = probe ]; then echo '{PROBE_OK}'; exit 0; fi
echo '{{"kind":"progress","stage":1000,"step":"cpu","at_s":0.1}}'
echo '{{"kind":"stage","n":1000,"cpu_form":"events","int_cpu_s":0.5,"int_full":true,"device":{{"diff_cpu":0,"diff_exact":0,"totals_same_as_cpu":true,"stopped":false,"adapter":{{"name":"G","backend":"Metal","device_type":"Integrated","software":false}}}},"ratio":2.5}}'
echo '{{"kind":"stage","n":10000,"cpu_form":"events","int_cpu_s":5,"int_full":false,"device":{{"diff_cpu":3,"diff_exact":0,"totals_same_as_cpu":true,"stopped":false,"adapter":{{"name":"G","backend":"Metal","device_type":"Integrated","software":false}}}},"ratio":3.0}}'
echo '{{"kind":"done","stopped":false,"elapsed_s":1.5}}'"#
            );
            let outside = Accel::with_child(Some(child_script(dir.path(), &body)));
            assert_eq!(outside.state()["checked"], json!(false));
            outside.start(&[1_000, 10_000]).unwrap();
            assert_eq!(outside.start(&[1_000]), Err(Refused::Running));
            let state = wait_for_the_end(&outside);
            assert_eq!(
                (&state["running"], &state["error"]),
                (&Value::Null, &Value::Null)
            );
            let report = &state["last"];
            assert_eq!(report["bench"], json!(NAME));
            assert_eq!(
                (
                    &report["agrees"],
                    &report["stopped"],
                    &report["not_the_product"]
                ),
                (&json!(false), &json!(false), &json!(true))
            );
            let stages = report["stages"].as_array().unwrap();
            assert_eq!(stages.len(), 2);
            assert_eq!(stages[0]["ratio"], json!(2.5));
            assert_eq!(
                (
                    &stages[1]["ratio"],
                    &stages[1]["ratio_hidden"],
                    &stages[1]["estimated"]
                ),
                (&Value::Null, &json!("differs"), &json!(true))
            );
            assert_eq!(report["adapter"]["name"], json!("G"));
            // Its directory is gone, and a second run may begin.
            outside.start(&[1_000]).unwrap();
            wait_for_the_end(&outside);
        }

        #[test]
        fn the_run_agrees_only_where_some_stage_was_compared() {
            let dir = tempfile::tempdir().unwrap();
            let adapter =
                r#"{"name":"G","backend":"Metal","device_type":"Integrated","software":false}"#;
            let compared = format!(
                r#"{{"kind":"stage","n":1000,"cpu_form":"events","int_cpu_s":0.5,"int_full":true,"device":{{"diff_cpu":0,"diff_exact":0,"totals_same_as_cpu":true,"stopped":false,"adapter":{adapter}}},"ratio":2.0}}"#
            );
            let cut = format!(
                r#"{{"kind":"stage","n":10000,"cpu_form":"events","int_cpu_s":0.5,"int_full":true,"device":{{"diff_cpu":null,"diff_exact":null,"totals_same_as_cpu":null,"stopped":true,"pairs_run":10,"adapter":{adapter}}},"ratio":null}}"#
            );
            let done = r#"{"kind":"done","stopped":true,"elapsed_s":0.2}"#;
            let agrees = |stages: &[&String]| {
                let mut body =
                    format!("if [ \"$1\" = probe ]; then echo '{PROBE_OK}'; exit 0; fi\n");
                for stage in stages {
                    body.push_str(&format!("echo '{stage}'\n"));
                }
                body.push_str(&format!("echo '{done}'"));
                let outside = Accel::with_child(Some(child_script(dir.path(), &body)));
                outside.start(&[1_000, 10_000]).unwrap();
                wait_for_the_end(&outside)["last"]["agrees"].clone()
            };
            // One stage compared and agreeing, another cut short: it agrees. Only a cut one: it says nothing.
            assert_eq!(agrees(&[&compared, &cut]), json!(true));
            assert_eq!(agrees(&[&cut]), Value::Null);
        }

        #[test]
        fn a_child_that_fails_gives_its_own_reason() {
            let dir = tempfile::tempdir().unwrap();
            let body = format!(
                r#"if [ "$1" = probe ]; then echo '{PROBE_OK}'; exit 0; fi
echo '{{"kind":"error","code":"UNSUPPORTED","message":"a series the bench cannot run"}}'
exit 4"#
            );
            let outside = Accel::with_child(Some(child_script(dir.path(), &body)));
            outside.start(&[1_000]).unwrap();
            let state = wait_for_the_end(&outside);
            assert_eq!(state["last"], Value::Null);
            assert_eq!(
                state["error"],
                json!("UNSUPPORTED: a series the bench cannot run")
            );
        }

        #[test]
        fn the_stop_file_is_made_where_a_run_is_going_and_nowhere_else() {
            let dir = tempfile::tempdir().unwrap();
            // The child waits for its stop file, then ends as the real one does.
            let body = format!(
                r#"if [ "$1" = probe ]; then echo '{PROBE_OK}'; exit 0; fi
while [ "$1" != --stop-file ]; do shift; done
stop="$2"
i=0
while [ ! -f "$stop" ] && [ $i -lt 400 ]; do sleep 0.025; i=$((i+1)); done
echo '{{"kind":"stage","n":1000,"cpu_form":"events","int_cpu_s":0.5,"int_full":true,"device":{{"diff_cpu":null,"diff_exact":null,"totals_same_as_cpu":null,"stopped":true,"pairs_run":10,"adapter":{{"name":"G","backend":"Metal","device_type":"Integrated","software":false}}}},"ratio":null}}'
echo '{{"kind":"done","stopped":true,"elapsed_s":0.2}}'"#
            );
            let outside = Accel::with_child(Some(child_script(dir.path(), &body)));
            assert!(!outside.stop());
            outside.start(&[1_000]).unwrap();
            assert!(outside.stop());
            let state = wait_for_the_end(&outside);
            assert_eq!(state["last"]["stopped"], json!(true));
            // The stage that was cut short is not a difference, and nothing else was compared: the run
            // does not say it agrees (null), and says why no ratio.
            let stage = &state["last"]["stages"][0];
            assert_eq!(
                (
                    &state["last"]["agrees"],
                    &stage["agrees"],
                    &stage["ratio_hidden"]
                ),
                (&Value::Null, &Value::Null, &json!("stopped"))
            );
            assert!(!outside.stop());
        }

        #[test]
        fn a_machine_without_a_graphics_processor_starts_nothing() {
            let dir = tempfile::tempdir().unwrap();
            let body = r#"echo '{"kind":"probe","protocol":1,"built_with_device":true,"cpu_threads":2,"device":null,"reason":"no adapter: none"}'"#;
            let outside = Accel::with_child(Some(child_script(dir.path(), body)));
            let Err(Refused::Unavailable(why)) = outside.start(&[1_000]) else {
                panic!("started")
            };
            assert!(why.contains("no adapter: none"), "{why}");
            assert!(!outside.is_running());
            let state = outside.state();
            assert_eq!(
                (&state["usable"], &state["checked"]),
                (&json!(false), &json!(true))
            );
        }
    }

    #[test]
    fn where_the_child_is_not_there_nothing_starts_and_the_screen_is_told_why() {
        let outside = Accel::with_child(None);
        let state = outside.state();
        assert_eq!(
            (&state["child_found"], &state["usable"], &state["running"]),
            (&json!(false), &json!(false), &Value::Null)
        );
        assert!(
            state["reason"]
                .as_str()
                .unwrap()
                .contains("qrp-accel-bench")
        );
        assert!(matches!(
            outside.start(&[1_000]),
            Err(Refused::Unavailable(_))
        ));
        assert_eq!(state["stages_offered"], json!(STAGES_OFFERED));
    }
}
