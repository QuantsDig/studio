//! The synthetic currency rates of the demo (docs/spec/runtime.md §1.6): while the demo's mark
//! is there, a provider hub of the demo's own place (`<data root>/demo`) runs the bundled
//! synthetic provider (`quantsdig __provider synth-fx`, crates/qrp-synth-fx).
//!
//! Everything that hub keeps is under the demo's place: the declaration it reads, the
//! approval, how far the history came, the live bars and the Data Plane the history goes to.
//! The Service's own hub never learns of the declaration, so no synthetic bar has a way into
//! the real Data Plane, and leaving the demo removes all of it with the place.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde_json::{Value, json};

use crate::fx_live::FxLive;
use crate::provider_hub::Hub;

/// The provider's name, in the hub's list and in the paths of its API.
pub const NAME: &str = qrp_synth_fx::COMMAND_NAME;
/// The pairs whose history is taken in when the hub opens, and from how many days back.
pub(crate) const PAIRS: [&str; 3] = ["USD_JPY", "EUR_JPY", "EUR_USD"];
pub(crate) const HISTORY_DAYS: i64 = 30;
/// How long the history waits for the provider's process to answer `hello`.
const READY_TRIES: u32 = 60;

pub struct DemoSynth {
    /// The demo's place: the data root of [`DemoSynth::hub`] and [`DemoSynth::live`].
    pub place: PathBuf,
    pub hub: Hub,
    pub live: Arc<FxLive>,
    /// The pairs whose first taking in of the history has not come to its end. A pair leaves
    /// the list when its taking in is done, failed or stopped (never stays on it): a trial
    /// over a pair that is on it reads bars that are not all there (旧Issue 1858).
    taking_in: std::sync::Mutex<Vec<&'static str>>,
}

impl DemoSynth {
    /// Whether the history of `pair` (`USD_JPY`) is still being taken in for the first time.
    /// False for a pair the demo does not make, and for a pair whose taking in has ended in
    /// any way.
    pub fn is_taking_in(&self, pair: &str) -> bool {
        self.taking_in
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&pair)
    }

    /// Takes `pair` (every pair when None) off the list.
    pub(crate) fn done(&self, pair: Option<&str>) {
        self.taking_in
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|taking| pair.is_some_and(|pair| pair != *taking));
    }
}

/// Takes `pair` (every pair when None) off the list of those being taken in when it goes out
/// of scope: the end of the loop, a failure, the demo's end and a panic all leave the list.
struct Ended<'a>(&'a Weak<DemoSynth>, Option<&'static str>);

impl Drop for Ended<'_> {
    fn drop(&mut self) {
        if let Some(synth) = self.0.upgrade() {
            synth.done(self.1);
        }
    }
}

/// Opens the demo's hub when the demo of `data_root` is active: writes the bundled
/// declaration into the place, takes it as approved (the user 2026-12-16: the bundled synthetic
/// provider needs no approval by hand; a real provider's stays a person's) and takes in the
/// last days of its history on a thread of its own. None when no demo is active or the place
/// cannot be written.
pub fn open(data_root: &Path, client_version: &str) -> Option<Arc<DemoSynth>> {
    let place = crate::demo::place(data_root)?;
    // A public demo's demo has its stocks only: its currency pair is the made-up DIG/JPY.
    if crate::demo::stocks_only(&place) {
        return None;
    }
    let builtin = place.join("builtin");
    let declared = builtin.join(NAME);
    let written = std::fs::create_dir_all(&declared)
        .and_then(|()| std::fs::write(declared.join("provider.json"), qrp_synth_fx::DECLARATION));
    if let Err(error) = written {
        eprintln!(
            "{}",
            json!({"event": "demo_synth", "error": error.to_string()})
        );
        return None;
    }
    let live = FxLive::new(&place);
    let hub =
        Hub::open(&place, &builtin, client_version).with_receivers(Some(Arc::clone(&live)), None);
    if !hub.adopt_synthetic(NAME) {
        eprintln!(
            "{}",
            json!({"event": "demo_synth", "error": "the bundled declaration was not taken"})
        );
        return None;
    }
    let synth = Arc::new(DemoSynth {
        place,
        hub,
        live,
        taking_in: std::sync::Mutex::new(PAIRS.to_vec()),
    });
    let weak = Arc::downgrade(&synth);
    std::thread::spawn(move || history(&weak));
    Some(synth)
}

/// Takes in each pair's last [`HISTORY_DAYS`] days, a batch a call, until the provider says it
/// is done, the demo ends, or a call fails. The terms of the synthetic dataset (not to take its
/// values for a real market's) are kept by the screens' line and marks, so they are confirmed
/// here; from then on the hub listens to the live rates.
fn history(synth: &Weak<DemoSynth>) {
    let _all = Ended(synth, None);
    let from = (crate::clock::now_millis() as i64 / 60_000 - HISTORY_DAYS * 1440) * 60;
    for pair in PAIRS {
        let _ended = Ended(synth, Some(pair));
        // The first call says where to begin; the next ones go on from where the last came.
        let mut body = json!({"market": "FX", "id": "fx.m1", "symbol": pair,
            "from": qrp_provider::time::format_rfc3339_utc(from),
            "fetch": true, "human_confirmed": true, "terms_confirmed": true});
        let (mut waited, mut through) = (0, Value::Null);
        loop {
            let Some(synth) = synth.upgrade() else { return };
            if !crate::demo::is_place(&synth.place) {
                return;
            }
            let (status, answer) = match synth.hub.history(NAME, &body) {
                Ok(response) | Err(response) => (
                    response.status,
                    serde_json::from_slice::<Value>(&response.body).unwrap_or_default(),
                ),
            };
            drop(synth);
            if status == 200 {
                if answer["done"] == Value::Bool(true) || answer["through"] == through {
                    break;
                }
                through = answer["through"].clone();
                body["from"] = Value::Null;
            } else if waited < READY_TRIES {
                // Not connected yet: the process is starting.
                waited += 1;
                std::thread::sleep(Duration::from_millis(500));
            } else {
                eprintln!(
                    "{}",
                    json!({"event": "demo_synth", "pair": pair, "status": status,
                        "failed": answer["error"]["code"]})
                );
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(hub: &Hub) -> Value {
        let (Some(Ok(list)) | Some(Err(list))) =
            crate::provider_hub::route(hub, "GET", &[], &Value::Null)
        else {
            panic!("no list");
        };
        serde_json::from_slice(&list.body).unwrap()
    }

    fn demo(root: &Path) -> PathBuf {
        let place = root.join("demo");
        std::fs::create_dir_all(&place).unwrap();
        std::fs::write(place.join("ACTIVE"), "x").unwrap();
        place
    }

    /// 旧Issue 1858: a pair is on the list of those being taken in until its taking in ends,
    /// and a taking in that ends any way (returns early, panics) takes it off: no pair waits
    /// for ever.
    #[test]
    fn a_pair_leaves_the_list_of_those_being_taken_in_however_its_taking_in_ends() {
        let dir = tempfile::tempdir().unwrap();
        demo(dir.path());
        let synth = open(dir.path(), "test").unwrap();
        let weak = Arc::downgrade(&synth);
        for pair in PAIRS {
            assert!(synth.is_taking_in(pair), "{pair}");
        }
        assert!(!synth.is_taking_in("GBP_JPY"));
        drop(Ended(&weak, Some("USD_JPY")));
        assert!(!synth.is_taking_in("USD_JPY"));
        assert!(synth.is_taking_in("EUR_JPY") && synth.is_taking_in("EUR_USD"));
        // A thread that panics half way leaves the list as well.
        let (guard, kept) = (Arc::downgrade(&synth), Arc::clone(&synth));
        let panicked = std::thread::spawn(move || {
            let _all = Ended(&guard, None);
            panic!("the taking in broke");
        })
        .join();
        assert!(panicked.is_err());
        for pair in PAIRS {
            assert!(!kept.is_taking_in(pair), "{pair}");
        }
    }

    #[test]
    fn the_synthetic_provider_is_registered_and_approved_under_the_demo_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(open(root, "test").is_none(), "no demo, no hub");
        let place = demo(root);
        let synth = open(root, "test").unwrap();
        let list = listed(&synth.hub);
        let item = &list["providers"][0];
        assert_eq!(
            (
                &item["name"],
                &item["synthetic"],
                &item["approval"],
                &item["connectable"]
            ),
            (&json!(NAME), &json!(true), &json!("APPROVED"), &json!(true)),
            "{item}"
        );
        // Everything it keeps is under the demo's place; the data root itself has nothing.
        assert!(
            place
                .join("builtin")
                .join(NAME)
                .join("provider.json")
                .is_file()
        );
        assert!(
            place
                .join("providers")
                .join(NAME)
                .join("state.json")
                .is_file()
        );
        assert!(!root.join("providers").exists());
        assert!(!root.join("fx").exists());
        assert!(!root.join("data-plane").exists());
        // The Service's own hub does not know the declaration.
        let own = Hub::open(root, &root.join("plugins"), "test");
        let own = listed(&own);
        assert_eq!(own["providers"], json!([]));
    }

    #[test]
    fn a_hub_outside_the_demo_does_not_take_the_declaration_as_approved() {
        let dir = tempfile::tempdir().unwrap();
        let place = demo(dir.path());
        let synth = open(dir.path(), "test").unwrap();
        drop(synth);
        // The same declaration found by a hub of a plain data root: not approved, not connected.
        let plain = tempfile::tempdir().unwrap();
        let hub = Hub::open(plain.path(), &place.join("builtin"), "test");
        assert!(!hub.adopt_synthetic(NAME));
        let list = listed(&hub);
        let item = &list["providers"][0];
        assert_eq!(
            (&item["approval"], &item["connectable"]),
            (&json!("UNAPPROVED"), &json!(false)),
            "{item}"
        );
        // Once the mark is gone the place is no demo: nothing is adopted there either.
        std::fs::remove_file(place.join("ACTIVE")).unwrap();
        assert!(open(dir.path(), "test").is_none());
        let late = Hub::open(&place, &place.join("builtin"), "test");
        assert!(!late.adopt_synthetic(NAME));
    }
}
