//! The place of the made-up currency pair (docs/spec/runtime.md §1.6.2): `XTS_JPY`, shown as
//! `DIG/JPY`, whose invented rates stand beside the real pairs' instead of taking the screens
//! over (the user, 2026-12-19).
//!
//! Everything of the pair is kept under `<data root>/synth-fx`: the bundled synthetic
//! provider's declaration, its approval, how far its history came, the Data Plane that history
//! goes to, the live bars made of its rates, and the rates written down for the bars of seconds. The Service's own hub never learns of the
//! declaration and its own Data Plane never gets a row of the pair, so turning the pair off
//! removes all of it with the place. The rates themselves come to the Service's one receiver
//! (fx_live.rs), which takes the made-up pair from this place's hub alone.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde_json::{Value, json};

use crate::fx_live::FxLive;
use crate::provider_hub::Hub;

/// The made-up pair.
pub const PAIR: &str = qrp_data::FX_SYNTHETIC_PAIR;
/// The name the screens show the pair by.
pub const SHOWN_AS: &str = "DIG/JPY";
/// The provider's name, in the hub's list and in the paths of its API.
pub const NAME: &str = qrp_synth_fx::COMMAND_NAME;
const DIR: &str = qrp_data::FX_SYNTHETIC_PLACE;
const ACTIVE: &str = "ACTIVE";
/// From how many days back the pair's history is taken in when the place opens.
const HISTORY_DAYS: i64 = 30;
/// How long the history waits for the provider's process to answer `hello`.
const READY_TRIES: u32 = 60;

/// The place of `data_root`, on or not.
pub fn dir(data_root: &Path) -> PathBuf {
    data_root.join(DIR)
}

/// Whether the made-up pair is on.
pub fn active(data_root: &Path) -> bool {
    dir(data_root).join(ACTIVE).is_file()
}

/// Whether `place` is itself the place of a made-up pair that is on: what the hub of its
/// provider has as its data root.
pub fn is_place(place: &Path) -> bool {
    place.file_name().is_some_and(|name| name == DIR) && place.join(ACTIVE).is_file()
}

/// Under which root what is kept of `pair` lies: the place for the made-up pair, `data_root`
/// itself for every other.
pub fn root_of(data_root: &Path, pair: &str) -> PathBuf {
    if pair == PAIR && !is_dir_of_some(data_root) {
        dir(data_root)
    } else {
        data_root.to_owned()
    }
}

/// Whether `root` is named as the place of some data root is (no file is read).
fn is_dir_of_some(root: &Path) -> bool {
    root.file_name().is_some_and(|name| name == DIR)
}

/// Whether `a` and `b` are roots of one Service: the same, or one the made-up pair's place
/// under the other. What is kept in memory for one is not let go of for the other's sake.
pub fn of_one_service(a: &Path, b: &Path) -> bool {
    let place_of =
        |place: &Path, root: &Path| is_dir_of_some(place) && place.parent() == Some(root);
    a == b || place_of(a, b) || place_of(b, a)
}

/// Where the Strategies that a binding under `data_root` names are saved: a binding of the
/// made-up pair (under its place) names those of the data root the place lies in, so that
/// no copy of them is made there.
pub fn definitions_root(data_root: &Path) -> &Path {
    match data_root.parent() {
        Some(parent) if is_dir_of_some(data_root) => parent,
        _ => data_root,
    }
}

/// Turns the pair on: the place and, last, its mark.
pub fn turn_on(data_root: &Path) -> std::io::Result<()> {
    let place = dir(data_root);
    std::fs::create_dir_all(&place)?;
    std::fs::write(
        place.join(ACTIVE),
        "A made-up currency pair. No real market data.\n",
    )
}

/// Turns the pair off. What reads the place finishes on it; its files stay until the next
/// start of the Service ([`remove_unused`]).
pub fn turn_off(data_root: &Path) -> std::io::Result<()> {
    std::fs::remove_file(dir(data_root).join(ACTIVE))
}

/// At the start of the Service: the files of a place that was turned off.
pub fn remove_unused(data_root: &Path) {
    let place = dir(data_root);
    if place.is_dir()
        && !active(data_root)
        && let Err(error) = std::fs::remove_dir_all(&place)
    {
        eprintln!(
            "{}",
            json!({"event": "fx_synthetic", "error": error.to_string()})
        );
    }
}

/// At the start of the Service, before the place's hub opens (and after `update` or
/// `upgrade-data-plane`): a place whose own Data Plane is of an earlier format is brought to
/// the current one, or, when that cannot be done without asking a source, made again. The
/// place is its own Data Plane under `<data root>/synth-fx`, which `upgrade-data-plane` of the
/// data root never touched, so a build that changed the format left the pair's history
/// refused for good (`DATA_PLANE_FORMAT_OUTDATED`, 2026-12-23). Its rows are invented, and its
/// history is made from the time alone: nothing in it is anyone's data, and what is made
/// again is the same bars. Returns what was done: `None` when there was nothing to do.
pub fn bring_up_to_format(data_root: &Path) -> Option<&'static str> {
    if !active(data_root) {
        return None;
    }
    let place = dir(data_root);
    let plane = qrp_data::DataPlane::new(&place);
    if !matches!(plane.open_view(), Err(qrp_data::Error::Outdated)) {
        return None;
    }
    // A format whose upgrade asks no source (an `fx_bar_m1` only, which every place is).
    let unasked = |_: qrp_data::Date| -> Result<Option<Vec<u8>>, qrp_data::Error> { Ok(None) };
    let upgraded = match plane.upgrade_asks_sources() {
        Ok(false) => plane.upgrade(unasked, unasked, unasked).is_ok(),
        _ => false,
    };
    let done = if upgraded {
        "upgraded"
    } else {
        // What the Data Plane and what is derived of it hold, and how far the history came,
        // go; the pair's history is taken in again from the time alone.
        for part in ["data-plane", "derived", "providers"] {
            let _ = std::fs::remove_dir_all(place.join(part));
        }
        "made_again"
    };
    eprintln!("{}", json!({"event": "fx_synthetic", "data_plane": done}));
    Some(done)
}

/// The bundled declaration, started for the made-up pair alone.
fn declaration() -> Option<String> {
    let mut declared: Value = serde_json::from_str(qrp_synth_fx::DECLARATION).ok()?;
    for command in declared["command"].as_object_mut()?.values_mut() {
        // With the made-up venue: the pair's orders are filled there (venue.rs of the
        // provider), under the provider's own name and at its usual pace.
        command
            .as_array_mut()?
            .extend([json!("--venue"), json!("--pairs"), json!(PAIR)]);
    }
    declared["needs"] = json!([
        "架空の通貨ペア XTS_JPY（表示 DIG/JPY）を入にしている間だけ動く。切ると止まり、貯まった足も消える",
        "流れる値はすべて作りもので、実在の相場ではない"
    ]);
    serde_json::to_string_pretty(&declared).ok()
}

pub struct Synth {
    /// The place: the data root of [`Synth::hub`].
    pub place: PathBuf,
    pub hub: Hub,
    /// Whether the first taking in of the history has come to its end: until it has, a
    /// trial over the place reads bars that are not all there (the public demo says "not
    /// yet", public_demo.rs).
    taken_in: std::sync::atomic::AtomicBool,
    /// Whether the first taking in has ended in any way (done, failed or stopped).
    first_ended: std::sync::atomic::AtomicBool,
    /// A test that writes the bars by hand stops the taking in for good: set under the lock
    /// the history's calls are made under, so a call in flight has ended (and published) by
    /// the time it is set, and no call is made after it.
    #[cfg(test)]
    halted: std::sync::Mutex<bool>,
}

/// Marks the end of the first taking in when it goes out of scope, on every way out.
struct FirstEnded<'a>(&'a Weak<Synth>);

impl Drop for FirstEnded<'_> {
    fn drop(&mut self) {
        if let Some(synth) = self.0.upgrade() {
            synth
                .first_ended
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }
}

impl Synth {
    /// Takes the first taking in as ended (a test that writes the bars by hand), and stops the
    /// taking in itself: it waits for the call in flight, if there is one, and none follows.
    /// The thread that takes the history in goes on its own clock (a provider process that
    /// starts slowly, as on Windows, makes its bars land at any time of a long test, over the
    /// bars the test wrote: 旧Issue 2082).
    #[cfg(test)]
    pub fn end_taking_in(&self) {
        *self.halted.lock().unwrap() = true;
        self.first_ended
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// Whether the first taking in of the history is still going: a trial over the pair reads
    /// bars that are not all there. False once it has ended, a failed one too (the pair is
    /// then read as far as it came, not kept waiting; 旧Issue 1858).
    pub fn is_taking_in(&self) -> bool {
        !self.first_ended.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Whether the history the pair is opened with is in (a failed taking in is not).
    pub fn is_ready(&self) -> bool {
        self.taken_in.load(std::sync::atomic::Ordering::Acquire)
    }
}

/// Opens the place's hub when the pair of `data_root` is on: writes the bundled declaration
/// into the place, takes it as approved (the user 2026-12-16: the bundled synthetic provider
/// needs no approval by hand; a real provider's stays a person's), hands its rates to `live`
/// and takes in the last days of the pair's history on a thread of its own. None when the pair
/// is off or the place cannot be written.
pub fn open(data_root: &Path, client_version: &str, live: &Arc<FxLive>) -> Option<Arc<Synth>> {
    if !active(data_root) {
        return None;
    }
    let place = dir(data_root);
    let builtin = place.join("builtin");
    let declared = builtin.join(NAME);
    let written = declaration()
        .ok_or_else(|| std::io::Error::other("the bundled declaration is not read"))
        .and_then(|text| {
            std::fs::create_dir_all(&declared)?;
            std::fs::write(declared.join("provider.json"), text)
        });
    if let Err(error) = written {
        eprintln!(
            "{}",
            json!({"event": "fx_synthetic", "error": error.to_string()})
        );
        return None;
    }
    // Before the hub connects: a place of an earlier data format is brought up, else the
    // history it takes in is refused every time.
    bring_up_to_format(data_root);
    // Before the hub connects: the connection's stage is the account's (provider_hub.rs).
    let account = match account(&place) {
        Ok(account) => account,
        Err(error) => {
            eprintln!(
                "{}",
                json!({"event": "fx_synthetic", "error": format!("the account: {error}")})
            );
            return None;
        }
    };
    // The venue about to start keeps its orders and positions in its own memory: what the
    // account's ledger still holds open is not there (旧番号 1499).
    forget_what_the_venue_held(&place, &account.account_id);
    let hub =
        Hub::open(&place, &builtin, client_version).with_receivers(Some(Arc::clone(live)), None);
    if !hub.adopt_synthetic(NAME) {
        eprintln!(
            "{}",
            json!({"event": "fx_synthetic", "error": "the bundled declaration was not taken"})
        );
        return None;
    }
    // Its rates are written down under the place for as long as it is on (fx_ticks.rs).
    live.write_down_made_up(&place);
    let synth = Arc::new(Synth {
        place,
        hub,
        taken_in: std::sync::atomic::AtomicBool::new(false),
        first_ended: std::sync::atomic::AtomicBool::new(false),
        #[cfg(test)]
        halted: std::sync::Mutex::new(false),
    });
    let weak = Arc::downgrade(&synth);
    std::thread::spawn(move || follow(&weak));
    Some(synth)
}

/// Writes down, in the ledger of the place's account, that what the venue held before it was
/// started again is gone (the venue keeps its orders and positions in the memory of its
/// process). The place's ledger alone: no account of the data root is given.
fn forget_what_the_venue_held(place: &Path, account_id: &str) {
    let lost = crate::fx_orders::auto::forget_what_the_made_up_venue_lost(
        place,
        account_id,
        crate::clock::now_millis() as i64,
    );
    if lost > 0 {
        eprintln!(
            "{}",
            json!({"event": "fx_synthetic", "forgotten_entries": lost})
        );
    }
}

/// The made-up venue's one account, as the provider names it (qrp-synth-fx, venue.rs).
const VENUE_ACCOUNT: &str = "synth-perf";
/// The name the account is shown by.
const ACCOUNT_NAME: &str = "DIG/JPY の練習口座（合成）";

/// The place's one account of the made-up venue, made when there is none: bound to the
/// bundled provider, a paper account, as far as an order a person presses for (stage 2).
/// It lies under the place alone (its id begins with another letter than a real account's),
/// so the accounts of the data root, their budgets and their ledgers know nothing of it.
pub fn account(place: &Path) -> Result<qrp_strategy::live::BoundAccount, String> {
    use qrp_strategy::live::{Account, AccountStore, BoundDraft};
    let store = AccountStore::new(place);
    let bound = |account| match account {
        Account::Bound(bound) => Ok(bound),
        Account::Direct(_) => Err("an account of the form before".to_owned()),
    };
    if let Some(kept) = store.list().map_err(|e| e.to_string())?.into_iter().next() {
        return bound(kept);
    }
    let now = crate::clock::now_utc();
    let draft = BoundDraft {
        name: ACCOUNT_NAME.to_owned(),
        provider: NAME.to_owned(),
        account: VENUE_ACCOUNT.to_owned(),
        currency: "JPY".to_owned(),
        label: Some(VENUE_ACCOUNT.to_owned()),
        env: Some("PAPER".to_owned()),
        stage: 2,
        budget: None,
        hedging: false,
        ai_trading: false,
        consent_at: now.clone(),
    };
    bound(store.save(None, &draft, &now).map_err(|e| e.to_string())?)
}

/// The pair of the name `name` among those kept under `data_root`: the made-up pair alone
/// under its place, the real pairs under any other data root.
pub fn pair_under(data_root: &Path, name: &str) -> Option<&'static str> {
    if is_dir_of_some(data_root) {
        (name == PAIR).then_some(PAIR)
    } else {
        qrp_data::FX_REAL_PAIRS.iter().copied().find(|p| *p == name)
    }
}

/// The pair of the name `name` among those the account `id` trades: the made-up pair alone
/// for the made-up venue's account, the real pairs for any other.
pub fn pair_of_account(id: &str, name: &str) -> Option<&'static str> {
    if is_account(id) {
        (name == PAIR).then_some(PAIR)
    } else {
        qrp_data::FX_REAL_PAIRS.iter().copied().find(|p| *p == name)
    }
}

/// Whether `id` is an account's of the made-up venue (kept under the place).
pub fn is_account(id: &str) -> bool {
    id.starts_with(qrp_strategy::live::MADE_UP_ACCOUNT_LETTER)
}

/// How often the history is taken in again, from where the last came to now. The live bars
/// are made from the rates that arrive; a minute whose rates did not arrive (the process
/// was stopped: a cloud front gives a container no processor between requests, a laptop
/// sleeps) is a hole in them, and the history, which the provider makes from the time alone,
/// has no hole. The real pairs' official bars come the same way, every 5 minutes.
const CATCH_UP_EVERY: Duration = Duration::from_secs(300);

/// The made-up pair's history: the first taking in (the last [`HISTORY_DAYS`] days, after which
/// the pair is ready), then the rest up to now every [`CATCH_UP_EVERY`], for as long as the
/// pair is on.
fn follow(synth: &Weak<Synth>) {
    let first = FirstEnded(synth);
    let from = (crate::clock::now_millis() as i64 / 60_000 - HISTORY_DAYS * 1440) * 60;
    let Some(complete) = history(synth, Some(from)) else {
        return;
    };
    if complete && let Some(synth) = synth.upgrade() {
        synth
            .taken_in
            .store(true, std::sync::atomic::Ordering::Release);
    }
    drop(first);
    let mut last = crate::clock::now_millis();
    loop {
        // Short sleeps and the wall clock, not one long sleep: a process that was stopped
        // and went on has slept for less than the time that passed.
        std::thread::sleep(Duration::from_secs(1));
        let Some(alive) = synth.upgrade().map(|synth| is_place(&synth.place)) else {
            return;
        };
        if !alive {
            return;
        }
        let now = crate::clock::now_millis();
        if now.saturating_sub(last) < CATCH_UP_EVERY.as_millis() as u64 {
            continue;
        }
        last = now;
        if history(synth, None).is_none() {
            return;
        }
    }
}

/// Takes in the pair's history from `from` (or from where the last taking in came to), a
/// batch a call, until the provider says it is done, the pair is turned off, or a call
/// fails. The terms of the synthetic dataset (not to take its values for a real market's) are
/// kept by the pair's own name and the screens' marks, so they are confirmed here; from then
/// on the hub listens to the live rates. `None` when the pair is gone; else whether the
/// taking in came to its end.
fn history(synth: &Weak<Synth>, from: Option<i64>) -> Option<bool> {
    // The first call says where to begin; the next ones go on from where the last came.
    let mut body = json!({"market": "FX", "id": "fx.m1", "symbol": PAIR,
        "from": from.map_or(Value::Null, |from| json!(qrp_provider::time::format_rfc3339_utc(from))),
        "fetch": true, "human_confirmed": true, "terms_confirmed": true});
    let (mut waited, mut through) = (0, Value::Null);
    loop {
        let synth = synth.upgrade()?;
        if !is_place(&synth.place) {
            return None;
        }
        // A test that stopped the taking in: no call, and none is in flight (the lock is held
        // for the call).
        #[cfg(test)]
        let halted = synth.halted.lock().unwrap();
        #[cfg(test)]
        if *halted {
            return None;
        }
        let (status, answer) = match synth.hub.history(NAME, &body) {
            Ok(response) | Err(response) => (
                response.status,
                serde_json::from_slice::<Value>(&response.body).unwrap_or_default(),
            ),
        };
        #[cfg(test)]
        drop(halted);
        drop(synth);
        if status == 200 {
            if answer["done"] == Value::Bool(true) || answer["through"] == through {
                return Some(true);
            }
            through = answer["through"].clone();
            body["from"] = Value::Null;
        } else if answer["error"]["code"] != "DATA_PLANE_UNAVAILABLE" && waited < READY_TRIES {
            // Not connected yet: the process is starting. (A Data Plane that refuses the
            // call is not waited for: it does not come back by itself, and each try leaves
            // a line in the log. The next taking in is after [`CATCH_UP_EVERY`].)
            waited += 1;
            std::thread::sleep(Duration::from_millis(500));
        } else {
            eprintln!(
                "{}",
                json!({"event": "fx_synthetic", "status": status,
                    "failed": answer["error"]["code"]})
            );
            return Some(false);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn listed(hub: &Hub) -> Value {
        let (Some(Ok(list)) | Some(Err(list))) =
            crate::provider_hub::route(hub, "GET", &[], &Value::Null)
        else {
            panic!("no list");
        };
        serde_json::from_slice(&list.body).unwrap()
    }

    #[test]
    fn the_place_is_made_by_turning_the_pair_on_and_goes_after_it_is_turned_off() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        assert!(!active(root));
        assert_eq!(root_of(root, PAIR), root.join("synth-fx"));
        assert_eq!(root_of(root, "USD_JPY"), root);
        turn_on(root).unwrap();
        assert!(active(root) && is_place(&dir(root)) && !is_place(root));
        assert!(crate::demo::synthetic_place(&dir(root)));
        assert!(!crate::demo::synthetic_place(root));
        // While it is on the place stays; turned off, it goes at the next start.
        remove_unused(root);
        assert!(dir(root).is_dir());
        turn_off(root).unwrap();
        assert!(!active(root) && !is_place(&dir(root)));
        remove_unused(root);
        assert!(!dir(root).exists());
    }

    /// Two bars of the pair, published to the place's own Data Plane.
    fn add_two_bars(root: &Path) {
        let plane = qrp_data::DataPlane::new(&dir(root));
        let mut ingest = plane.ingest().unwrap();
        let bar = |minute: i64| qrp_data::FxBar {
            open_time: (29_400_000 + minute) * 60_000_000,
            bid: [1.0; 4],
            ask: [1.5; 4],
        };
        ingest.add_fx_bars(PAIR, &[bar(0), bar(1)]).unwrap();
        ingest.publish().unwrap();
    }

    /// The views as an earlier build wrote them: of the Data Plane format `format`.
    fn make_it_of_format(root: &Path, format: u32) {
        let views = dir(root).join("data-plane/views");
        for entry in std::fs::read_dir(&views).unwrap() {
            let path = entry.unwrap().path();
            let mut json: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            json["format"] = json!(format);
            std::fs::write(&path, json.to_string()).unwrap();
        }
    }

    /// A place turned on, with bars, as the build before this one (Data Plane format 12) left it.
    pub(crate) fn outdated_place(root: &Path) {
        turn_on(root).unwrap();
        add_two_bars(root);
        make_it_of_format(root, 12);
    }

    /// A place whose Data Plane is of an earlier format is brought up at the start of the
    /// Service (and by `upgrade-data-plane`) with its bars kept; one that is current, or off,
    /// or new, is left as it is.
    #[test]
    fn a_place_of_an_earlier_data_format_is_upgraded_with_its_bars_kept() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        assert_eq!(bring_up_to_format(root), None, "off");
        turn_on(root).unwrap();
        assert_eq!(
            bring_up_to_format(root),
            None,
            "a new place has no Data Plane"
        );
        let plane = qrp_data::DataPlane::new(&dir(root));
        add_two_bars(root);
        assert_eq!(bring_up_to_format(root), None, "a current one");
        make_it_of_format(root, 12);
        assert!(matches!(plane.open_view(), Err(qrp_data::Error::Outdated)));
        assert_eq!(bring_up_to_format(root), Some("upgraded"));
        let view = plane.open_view().unwrap();
        assert!(view.fx_bar_m1_coverage().is_some(), "the bars are kept");
        assert_eq!(bring_up_to_format(root), None, "once");
    }

    /// A place too old to be brought up without asking a source is made again: its Data
    /// Plane, what is derived of it and how far the history came go; its account stays.
    #[test]
    fn a_place_too_old_to_be_upgraded_is_made_again() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        turn_on(root).unwrap();
        let place = dir(root);
        let plane = qrp_data::DataPlane::new(&place);
        let mut ingest = plane.ingest().unwrap();
        let bar = qrp_data::FxBar {
            open_time: 29_400_000 * 60_000_000,
            bid: [1.0; 4],
            ask: [1.5; 4],
        };
        ingest.add_fx_bars(PAIR, &[bar]).unwrap();
        ingest.publish().unwrap();
        account(&place).unwrap();
        std::fs::create_dir_all(place.join("derived/fx-frames")).unwrap();
        std::fs::create_dir_all(place.join("providers/synth-fx")).unwrap();
        // Format 2 asks the source (`equities/master`) for its upgrade: nothing to ask here.
        for entry in std::fs::read_dir(place.join("data-plane/views")).unwrap() {
            let path = entry.unwrap().path();
            let mut json: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            json["format"] = json!(2);
            std::fs::write(&path, json.to_string()).unwrap();
        }
        assert_eq!(bring_up_to_format(root), Some("made_again"));
        for gone in ["data-plane", "derived", "providers"] {
            assert!(!place.join(gone).exists(), "{gone}");
        }
        assert!(place.join("accounts").is_dir() && place.join(ACTIVE).is_file());
        assert_eq!(bring_up_to_format(root), None, "nothing is left to do");
    }

    /// The place has one account of the made-up venue, with an id no account of the data
    /// root has; the pairs, the Strategies and the weekend follow from where a thing is kept.
    #[test]
    fn the_place_has_an_account_of_its_own_and_the_made_up_pair_alone() {
        use qrp_strategy::live::AccountStore;
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        turn_on(root).unwrap();
        let place = dir(root);
        let made = account(&place).unwrap();
        assert_eq!(
            (made.account_id.as_str(), made.provider.as_str(), made.stage),
            ("x1", NAME, 2)
        );
        assert_eq!(
            (made.env.as_deref(), made.budget.as_deref(), made.ai_trading),
            (Some("PAPER"), None, false)
        );
        // Asked again: the same one, not a second.
        assert_eq!(account(&place).unwrap(), made);
        assert_eq!(AccountStore::new(&place).list().unwrap().len(), 1);
        assert!(AccountStore::new(root).list().unwrap().is_empty());
        assert!(!root.join("accounts").exists());
        assert!(is_account("x1") && !is_account("a1"));
        for (id, name, pair) in [
            ("x1", PAIR, Some(PAIR)),
            ("x1", "USD_JPY", None),
            ("a1", "USD_JPY", Some("USD_JPY")),
            ("a1", PAIR, None),
        ] {
            assert_eq!(pair_of_account(id, name), pair, "{id} {name}");
        }
        assert_eq!(pair_under(&place, PAIR), Some(PAIR));
        assert_eq!(pair_under(&place, "USD_JPY"), None);
        assert_eq!(pair_under(root, PAIR), None);
        assert_eq!(pair_under(root, "USD_JPY"), Some("USD_JPY"));
        assert_eq!(root_of(&place, PAIR), place);
        assert_eq!(definitions_root(&place), root);
        assert_eq!(definitions_root(root), root);
        assert!(of_one_service(root, &place) && of_one_service(&place, root));
        assert!(of_one_service(root, root) && !of_one_service(root, home.path().parent().unwrap()));
        // The made-up pair has no weekend (a Saturday).
        let saturday = crate::fx_view::rfc3339_ms("2026-11-28T03:00:00Z").unwrap();
        assert!(crate::fx_live::pair_closed_for_the_weekend(
            "USD_JPY", saturday
        ));
        assert!(!crate::fx_live::pair_closed_for_the_weekend(PAIR, saturday));
        // Its provider is started with the made-up venue, for the pair alone.
        let declared: Value = serde_json::from_str(&declaration().unwrap()).unwrap();
        for command in declared["command"].as_object().unwrap().values() {
            let args: Vec<&str> = command
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect();
            assert!(args.ends_with(&["--venue", "--pairs", PAIR]), "{args:?}");
        }
    }

    #[test]
    fn the_bundled_provider_is_approved_under_the_place_alone_and_started_for_the_pair() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let live = FxLive::new(root);
        assert!(open(root, "test", &live).is_none(), "off: no hub");
        turn_on(root).unwrap();
        let synth = open(root, "test", &live).unwrap();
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
        let place = super::dir(root);
        let declared: Value = serde_json::from_str(
            &std::fs::read_to_string(place.join("builtin").join(NAME).join("provider.json"))
                .unwrap(),
        )
        .unwrap();
        for command in declared["command"].as_object().unwrap().values() {
            let command = command.as_array().unwrap();
            assert_eq!(
                command[command.len() - 2..],
                [json!("--pairs"), json!(PAIR)]
            );
        }
        // Everything is under the place; the data root itself has no provider and no Data Plane.
        assert!(
            place
                .join("providers")
                .join(NAME)
                .join("state.json")
                .is_file()
        );
        assert!(!root.join("providers").exists());
        assert!(!root.join("data-plane").exists());
        // The Service's own hub does not know the declaration.
        let own = listed(&Hub::open(root, &root.join("plugins"), "test"));
        assert_eq!(own["providers"], json!([]));
    }
}
