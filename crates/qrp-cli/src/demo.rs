//! The synthetic demo a distribution may carry (docs/spec/runtime.md §1.6): `demo/` of the dist
//! is placed under the data root at the first install. While its mark is there the screens read
//! its Data Plane; the fetch always writes the real one, so the switch only removes the mark.

use std::fs;
use std::path::{Path, PathBuf};

use qrp_data::DataPlane;
use serde_json::json;

use crate::error::{Error, Result};
use crate::home::copy_dir;
use crate::http::Response;
use crate::setup::{self, Settings};

const DIR: &str = "demo";
const ACTIVE: &str = "ACTIVE";
/// The mark of a demo placed for a public demo (`serve-demo`): its stocks only. The invented
/// currency rates the install's demo shows (demo_synth.rs) are not started, because the public
/// demo's one currency pair is the made-up DIG/JPY (fx_synthetic.rs): the two are not shown
/// together (runtime.md 1.6.3).
const STOCKS_ONLY: &str = "STOCKS_ONLY";
/// The Settings a demo starts with, so that a Preview runs before any data setting.
const SETTINGS: Settings = Settings {
    target_gross_budget_jpy: 1_000_000,
    minimum_purchasable_lots: 1,
    withholding_tax: true,
    budget_follows_cash: true,
};

pub(crate) fn dir(data_root: &Path) -> PathBuf {
    data_root.join(DIR)
}

pub fn active(data_root: &Path) -> bool {
    dir(data_root).join(ACTIVE).is_file()
}

/// The place of the active demo of `data_root`, if one is active.
pub fn place(data_root: &Path) -> Option<PathBuf> {
    active(data_root).then(|| dir(data_root))
}

/// Whether `place` is itself the place of an active demo (`<data root>/demo` with its mark):
/// what the hub of the demo's synthetic provider has as its data root (demo_synth.rs).
pub fn is_place(place: &Path) -> bool {
    place.file_name().is_some_and(|name| name == DIR) && place.join(ACTIVE).is_file()
}

/// Whether what `data_root` keeps is invented: a showcase's data root (the mark `SHOWCASE`),
/// the place of an active demo, or the place of the made-up currency pair (fx_synthetic.rs).
/// The one answer to "may invented values be written here": a synthetic provider is connected
/// to only there (provider_hub.rs), and the live bars made of its rates keep the weekends
/// (fx_live.rs).
pub fn synthetic_place(data_root: &Path) -> bool {
    qrp_data::showcase::is_showcase(data_root)
        || is_place(data_root)
        || crate::fx_synthetic::is_place(data_root)
}

/// Whether the demo at `place` is the public demo's, which has stocks only (no invented
/// currency rates of its own).
pub fn stocks_only(place: &Path) -> bool {
    place.join(STOCKS_ONLY).is_file()
}

/// The data root whose Data Plane the screens read.
pub fn read_root(data_root: &Path) -> PathBuf {
    if active(data_root) {
        dir(data_root)
    } else {
        data_root.to_owned()
    }
}

/// Places the dist's demo at an install. A data root that already has a Data Plane keeps
/// reading it. The mark comes last: an interrupted copy leaves no demo.
pub fn install(dist: &Path, data_root: &Path) -> Result<bool> {
    place_demo(dist, data_root, false)
}

/// [`install`] for a public demo: the demo's stocks, marked [`STOCKS_ONLY`].
pub fn install_stocks_only(dist: &Path, data_root: &Path) -> Result<bool> {
    place_demo(dist, data_root, true)
}

fn place_demo(dist: &Path, data_root: &Path, stocks_only: bool) -> Result<bool> {
    let from = dist.join(DIR);
    if !from.is_dir() || data_root.join("data-plane/CURRENT").exists() {
        return Ok(false);
    }
    let to = dir(data_root);
    copy_dir(&from, &to).map_err(|error| Error::Io(format!("copy {}", from.display()), error))?;
    if setup::settings(data_root)?.is_none() {
        setup::write_settings(data_root, SETTINGS)?;
    }
    if stocks_only {
        let only = to.join(STOCKS_ONLY);
        fs::write(&only, "The stocks only: no invented currency rates.\n")
            .map_err(|error| Error::Io(format!("write {}", only.display()), error))?;
    }
    let mark = to.join(ACTIVE);
    fs::write(&mark, "Synthetic data. No real market data.\n")
        .map_err(|error| Error::Io(format!("write {}", mark.display()), error))?;
    Ok(true)
}

/// What [`refresh`] did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refresh {
    /// No demo is read, or its Data Plane is in the current format.
    Unchanged,
    /// The demo was in an older format and the new dist's demo took its place.
    Recreated,
    /// The demo was in an older format and the dist carries none: the screens read the real
    /// Data Plane again (the demo's files go at the next start of the Service).
    Dropped,
}

/// After an `update`, with the Service stopped: a demo that the previous build placed is in
/// the previous build's Data Plane format, which this build refuses to read
/// (`DATA_PLANE_FORMAT_OUTDATED`). `update` does not place a demo (it must not change the data
/// of someone already using the app), so this is the one exception: the demo is synthetic,
/// holds no one's data and is replaced by the new dist's, else dropped.
pub fn refresh(dist: &Path, data_root: &Path) -> Result<Refresh> {
    if !active(data_root) {
        return Ok(Refresh::Unchanged);
    }
    match DataPlane::new(&dir(data_root)).open_view() {
        Err(qrp_data::Error::Outdated) => {}
        Err(error) => return Err(Error::Op(format!("open the demo's Data Plane: {error}"))),
        Ok(_) => return Ok(Refresh::Unchanged),
    }
    let from = dist.join(DIR);
    if !from.is_dir() {
        finish(data_root)?;
        return Ok(Refresh::Dropped);
    }
    // The mark first: an interrupted replacement leaves no demo, as at an install.
    finish(data_root)?;
    let to = dir(data_root);
    fs::remove_dir_all(&to)
        .map_err(|error| Error::Io(format!("remove {}", to.display()), error))?;
    copy_dir(&from, &to).map_err(|error| Error::Io(format!("copy {}", from.display()), error))?;
    let mark = to.join(ACTIVE);
    fs::write(&mark, "Synthetic data. No real market data.\n")
        .map_err(|error| Error::Io(format!("write {}", mark.display()), error))?;
    Ok(Refresh::Recreated)
}

/// Whether the real Data Plane has real data to switch to: priced days of Japanese equities,
/// or bars of a currency pair (a person who fetches no Japanese equities has only those).
pub fn has_real_data(data_root: &Path) -> Result<bool> {
    let view = DataPlane::new(data_root)
        .open_view()
        .map_err(|error| Error::Op(format!("open the Data Plane: {error}")))?;
    Ok(view.daily_market_coverage().is_some() || view.fx_bar_m1_coverage().is_some())
}

/// At the start of the Service (and `upgrade-data-plane`): a demo in the Data Plane format of an
/// earlier build is brought to the current one, which this build otherwise refuses to read
/// (`DATA_PLANE_FORMAT_OUTDATED`; the screens read the demo for good, and the data settings
/// screen offered no move because it looks at the real Data Plane, 2026-12-23). `update` replaces
/// it from the new dist ([`refresh`]) only when the build that ran `update` knows to, and a
/// release carries no `demo/` to replace it from. The demo is synthetic, so a format that asks no
/// source is upgraded in place (its rows are kept), and any other is given up for the real Data
/// Plane ([`finish`]; its files go at the next start). An upgrade that fails for a reason of the
/// moment (not the format) leaves the demo as it is (`"retry"`: the next start tries again).
/// Returns what was done: `None` when there was nothing to do.
pub fn bring_up_to_format(data_root: &Path) -> Option<&'static str> {
    if !active(data_root) {
        return None;
    }
    let plane = DataPlane::new(&dir(data_root));
    if !matches!(plane.open_view(), Err(qrp_data::Error::Outdated)) {
        return None;
    }
    let unasked =
        |_: qrp_data::Date| -> std::result::Result<Option<Vec<u8>>, qrp_data::Error> { Ok(None) };
    let done = match plane.upgrade_asks_sources() {
        Ok(false) => match plane.upgrade(unasked, unasked, unasked) {
            Ok(_) => "upgraded",
            // A format this build cannot move at all.
            Err(qrp_data::Error::Outdated) => "given_up",
            // A failure of the moment (a disk error, no room): the demo is kept as it is, the
            // screens stay as they were (409), and the next start tries again. Giving it up
            // would send a person who tried on synthetic data only to a Data Plane with nothing
            // in it (旧番号 1662).
            Err(error) => {
                eprintln!(
                    "{}",
                    json!({"event": "demo", "data_plane": "retry_at_next_start", "error": error.to_string()})
                );
                return Some("retry");
            }
        },
        _ => "given_up",
    };
    if done == "given_up" {
        // Nothing but the mark: the files stay for readers and go at the next start.
        let _ = finish(data_root);
    }
    eprintln!("{}", json!({"event": "demo", "data_plane": done}));
    Some(done)
}

/// Switches to the real Data Plane. A reader holding the demo's view finishes on it; its files
/// stay until the next start of the Service ([`remove_unused`]).
pub fn finish(data_root: &Path) -> Result<()> {
    let mark = dir(data_root).join(ACTIVE);
    fs::remove_file(&mark).map_err(|error| Error::Io(format!("remove {}", mark.display()), error))
}

/// After a completed J-Quants task: the fetched days replace the demo.
pub fn finish_after_fetch(data_root: &Path) {
    let outcome = if !active(data_root) {
        return;
    } else {
        has_real_data(data_root).and_then(|real| {
            if real {
                finish(data_root)?;
            }
            Ok(real)
        })
    };
    match outcome {
        Ok(switched) => eprintln!("{}", json!({"event": "demo", "switched": switched})),
        Err(error) => eprintln!("{}", json!({"event": "demo", "error": error.to_string()})),
    }
}

/// After currency bars were published to the real Data Plane: they replace the demo when the
/// person is not on the way to Japanese equities (`jquants_key`: a J-Quants key is kept; the
/// demo then stays until that fetch completes, as before). Without this a person who uses
/// currencies alone would read the demo, which has no currency bars, for good.
pub fn finish_after_fx_bars(data_root: &Path, jquants_key: bool) {
    if !active(data_root) || jquants_key {
        return;
    }
    match finish(data_root) {
        Ok(()) => eprintln!("{}", json!({"event": "demo", "switched": true, "by": "fx"})),
        Err(error) => eprintln!("{}", json!({"event": "demo", "error": error.to_string()})),
    }
}

/// At the start of the Service, when nothing reads the demo: the files of a finished one.
pub fn remove_unused(data_root: &Path) {
    let dir = dir(data_root);
    if dir.is_dir()
        && !active(data_root)
        && let Err(error) = fs::remove_dir_all(&dir)
    {
        eprintln!("{}", json!({"event": "demo", "error": error.to_string()}));
    }
}

/// What a write that must stay on real data answers while the demo is active: its records
/// would otherwise stay after the switch.
pub fn refuse_while_active(data_root: &Path, what: &str) -> std::result::Result<(), Response> {
    if active(data_root) {
        return Err(Response::error(
            409,
            "DEMO_ACTIVE",
            &format!(
                "合成データの間は{what}を使えません（記録が実データに切り替えた後も残るため）。データ設定で実データを取得するか、「今ある分で実データに切り替える」で切り替えると使えます"
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn dist_with_demo(root: &Path) -> PathBuf {
        let dist = root.join("dist");
        fs::create_dir_all(dist.join("demo/data-plane")).unwrap();
        fs::write(dist.join("demo/data-plane/CURRENT"), "0").unwrap();
        dist
    }

    #[test]
    fn an_install_places_the_demo_and_the_settings_and_the_screens_read_it() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir(&data_root).unwrap();
        assert!(install(&dist_with_demo(dir.path()), &data_root).unwrap());
        assert!(active(&data_root));
        assert_eq!(read_root(&data_root), data_root.join("demo"));
        assert_eq!(setup::settings(&data_root).unwrap(), Some(SETTINGS));
    }

    #[test]
    fn a_public_demo_places_the_stocks_only_and_starts_no_invented_rates() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir(&data_root).unwrap();
        assert!(install_stocks_only(&dist_with_demo(dir.path()), &data_root).unwrap());
        assert!(active(&data_root));
        assert!(stocks_only(&data_root.join("demo")));
        // The hub of the invented rates is not opened (demo_synth.rs): its own place has none.
        assert!(crate::demo_synth::open(&data_root, "t").is_none());
        assert!(!data_root.join("demo/builtin").exists());
        // The install's demo is not marked, and keeps its rates.
        let installed = dir.path().join("installed");
        fs::create_dir(&installed).unwrap();
        assert!(install(&dist_with_demo(dir.path()), &installed).unwrap());
        assert!(!stocks_only(&installed.join("demo")));
    }

    #[test]
    fn saved_settings_stay_when_the_demo_is_placed() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir(&data_root).unwrap();
        let mine = Settings {
            target_gross_budget_jpy: 5,
            ..SETTINGS
        };
        setup::write_settings(&data_root, mine).unwrap();
        install(&dist_with_demo(dir.path()), &data_root).unwrap();
        assert_eq!(setup::settings(&data_root).unwrap(), Some(mine));
    }

    #[test]
    fn a_data_root_with_a_data_plane_and_a_dist_without_a_demo_get_none() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir_all(data_root.join("data-plane")).unwrap();
        fs::write(data_root.join("data-plane/CURRENT"), "1").unwrap();
        assert!(!install(&dist_with_demo(dir.path()), &data_root).unwrap());
        assert!(!active(&data_root));
        assert_eq!(read_root(&data_root), data_root);

        let fresh = dir.path().join("fresh");
        fs::create_dir(&fresh).unwrap();
        let bare = dir.path().join("bare");
        fs::create_dir(&bare).unwrap();
        assert!(!install(&bare, &fresh).unwrap());
    }

    #[test]
    fn finishing_returns_the_screens_to_the_real_data_and_the_next_start_removes_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir(&data_root).unwrap();
        install(&dist_with_demo(dir.path()), &data_root).unwrap();
        remove_unused(&data_root);
        assert!(data_root.join("demo/data-plane").is_dir(), "still active");
        finish(&data_root).unwrap();
        assert_eq!(read_root(&data_root), data_root);
        assert!(
            data_root.join("demo/data-plane").is_dir(),
            "kept for readers"
        );
        remove_unused(&data_root);
        assert!(!data_root.join("demo").exists());
    }

    #[test]
    fn currency_bars_alone_are_real_data_and_end_the_demo_of_one_without_a_jquants_key() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir(&data_root).unwrap();
        install(&dist_with_demo(dir.path()), &data_root).unwrap();
        assert!(!has_real_data(&data_root).unwrap());
        let plane = DataPlane::new(&data_root);
        let mut ingest = plane.ingest().unwrap();
        let bar = |minute: i64| qrp_data::FxBar {
            open_time: (29_400_000 + minute) * 60_000_000,
            bid: [1.0; 4],
            ask: [1.5; 4],
        };
        ingest.add_fx_bars("USD_JPY", &[bar(0), bar(1)]).unwrap();
        ingest.publish().unwrap();
        assert!(has_real_data(&data_root).unwrap());
        // With a J-Quants key kept the demo stays (that fetch ends it); without one it ends.
        finish_after_fx_bars(&data_root, true);
        assert!(active(&data_root));
        finish_after_fx_bars(&data_root, false);
        assert!(!active(&data_root));
        finish_after_fx_bars(&data_root, false);
    }

    /// A synthetic demo of the current format, placed (and marked) in `data_root`, then made
    /// to read as the previous format.
    pub(crate) fn outdated_demo(data_root: &Path) {
        qrp_data::synthetic::write(&dir(data_root)).unwrap();
        fs::write(dir(data_root).join(ACTIVE), "Synthetic data.\n").unwrap();
        let views = dir(data_root).join("data-plane/views");
        for entry in fs::read_dir(&views).unwrap() {
            let path = entry.unwrap().path();
            let mut json: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            json.as_object_mut().unwrap().remove("format");
            fs::write(&path, json.to_string()).unwrap();
        }
        assert!(matches!(
            DataPlane::new(&dir(data_root)).open_view(),
            Err(qrp_data::Error::Outdated)
        ));
    }

    #[test]
    fn an_update_replaces_a_demo_of_an_older_format_with_the_dists_or_drops_it() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir(&data_root).unwrap();
        // No demo is read: nothing to do.
        let dist = dir.path().join("dist");
        qrp_data::synthetic::write(&dist.join(DIR)).unwrap();
        assert_eq!(refresh(&dist, &data_root).unwrap(), Refresh::Unchanged);
        // An older demo and a dist with a demo of the current format: replaced, marked.
        outdated_demo(&data_root);
        assert_eq!(refresh(&dist, &data_root).unwrap(), Refresh::Recreated);
        assert!(active(&data_root));
        assert!(DataPlane::new(&super::dir(&data_root)).open_view().is_ok());
        // A current demo is left as it is.
        assert_eq!(refresh(&dist, &data_root).unwrap(), Refresh::Unchanged);
        // A dist without a demo: the older one is dropped and the screens read the real data.
        outdated_demo(&data_root);
        let bare = dir.path().join("bare");
        fs::create_dir(&bare).unwrap();
        assert_eq!(refresh(&bare, &data_root).unwrap(), Refresh::Dropped);
        assert!(!active(&data_root));
        assert_eq!(read_root(&data_root), data_root);
    }

    /// `outdated_demo`, at the Data Plane format `format` (the demo's own files are of today's).
    fn dir_of_files(data_root: &Path) -> PathBuf {
        dir(data_root).join("data-plane/files")
    }

    pub(crate) fn demo_of_format(data_root: &Path, format: u32) {
        outdated_demo(data_root);
        let views = dir(data_root).join("data-plane/views");
        for entry in fs::read_dir(&views).unwrap() {
            let path = entry.unwrap().path();
            let mut json: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            json["format"] = serde_json::json!(format);
            fs::write(&path, json.to_string()).unwrap();
        }
    }

    /// Every file under `root` with its bytes, in path order.
    fn tree(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files = Vec::new();
        let mut stack = vec![root.to_owned()];
        while let Some(at) = stack.pop() {
            for entry in fs::read_dir(&at).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    files.push((path.clone(), fs::read(&path).unwrap()));
                }
            }
        }
        files.sort();
        files
    }

    /// A build that changed the Data Plane format left the demo of the build before it
    /// unreadable (`DATA_PLANE_FORMAT_OUTDATED`) when `update` was run by a build that did not
    /// replace it, and nothing offered to move it (2026-12-23, v2026.12.13.2 is format 9 and
    /// v2026.12.18.4 is 11). The Service brings it up at its start, keeping its rows, and
    /// touches nothing of the real data.
    #[test]
    fn a_demo_of_an_earlier_format_is_upgraded_at_the_start_and_the_real_data_is_not_touched() {
        for format in [9, 11] {
            let dir = tempfile::tempdir().unwrap();
            let data_root = dir.path().join("data");
            fs::create_dir_all(data_root.join("data-plane/files")).unwrap();
            fs::write(data_root.join("data-plane/CURRENT"), "7").unwrap();
            fs::write(data_root.join("data-plane/files/x"), [1u8, 2, 3]).unwrap();
            let real = tree(&data_root.join("data-plane"));
            // Nothing to do while no demo is read, or one is of today's format.
            assert_eq!(bring_up_to_format(&data_root), None);
            demo_of_format(&data_root, format);
            assert_eq!(bring_up_to_format(&data_root), Some("upgraded"), "{format}");
            let view = DataPlane::new(&super::dir(&data_root)).open_view().unwrap();
            assert!(
                view.daily_market_coverage()
                    .is_some_and(|c| c.instruments > 0)
            );
            assert!(active(&data_root), "still the demo the screens read");
            // The start after it has nothing to do.
            assert_eq!(bring_up_to_format(&data_root), None);
            assert_eq!(
                tree(&data_root.join("data-plane")),
                real,
                "the real data: {format}"
            );
        }
    }

    /// A format whose upgrade would ask a source cannot be moved here: the demo is given up for
    /// the real data, which is not touched either.
    #[test]
    fn a_demo_too_old_to_be_upgraded_without_a_source_is_given_up() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir_all(data_root.join("data-plane/files")).unwrap();
        fs::write(data_root.join("data-plane/CURRENT"), "7").unwrap();
        let real = tree(&data_root.join("data-plane"));
        demo_of_format(&data_root, 3);
        assert_eq!(bring_up_to_format(&data_root), Some("given_up"));
        assert!(!active(&data_root));
        assert_eq!(read_root(&data_root), data_root);
        assert_eq!(tree(&data_root.join("data-plane")), real);
        assert_eq!(bring_up_to_format(&data_root), None);
    }

    /// An upgrade that fails for a reason of the moment (here a file the manifest names is not
    /// there) does not give the demo up: the mark stays, the files stay, the screens read what
    /// they read, and the next start moves it once the cause is gone (旧番号 1662).
    #[test]
    fn a_failed_upgrade_of_a_format_that_can_be_moved_is_tried_again_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir_all(data_root.join("data-plane/files")).unwrap();
        fs::write(data_root.join("data-plane/CURRENT"), "7").unwrap();
        demo_of_format(&data_root, 9);
        let files = dir_of_files(&data_root);
        let kept = tree(&files);
        let aside = dir.path().join("aside");
        fs::rename(&files, &aside).unwrap();
        fs::create_dir(&files).unwrap();
        assert_eq!(bring_up_to_format(&data_root), Some("retry"));
        assert!(active(&data_root), "the demo is not given up");
        // The cause is gone: the next start upgrades it, rows and all.
        fs::remove_dir_all(&files).unwrap();
        fs::rename(&aside, &files).unwrap();
        assert_eq!(tree(&files), kept);
        assert_eq!(bring_up_to_format(&data_root), Some("upgraded"));
        assert!(active(&data_root));
    }

    #[test]
    fn a_fetch_without_priced_days_keeps_the_demo() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir(&data_root).unwrap();
        install(&dist_with_demo(dir.path()), &data_root).unwrap();
        finish_after_fetch(&data_root);
        assert!(active(&data_root));
    }

    #[test]
    fn writes_are_refused_only_while_the_demo_is_active() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir(&data_root).unwrap();
        assert!(refuse_while_active(&data_root, "Paper").is_ok());
        install(&dist_with_demo(dir.path()), &data_root).unwrap();
        assert!(refuse_while_active(&data_root, "Paper").is_err());
    }
}
