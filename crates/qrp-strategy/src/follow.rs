//! The rule by which an operation that follows its Strategy picks the version each decision
//! day runs (docs/spec/operations.md), and the
//! check a version passes before the operation switches to it. Nothing here reads or writes an
//! operation: the caller records the answer (`versions.ndjson`) before it runs the day.

use qrp_data::Date;
use qrp_dsl::ParamValue;

use crate::preview::{PreviewError, bind, declarations, declared_values};
use crate::store::StrategyStore;
use crate::trading::expand_version;

/// The hour of the day (JST) a Strategy saved at or after it is first used the next decision
/// day: a version saved before 18:00 JST on day S decides S, one saved later decides the day
/// after. 18:00 JST is 09:00 UTC.
const CUTOFF_UTC: &str = "T09:00:00";

/// The version the decision of `day` runs: of the versions saved before 18:00 JST on `day`
/// (`saved`: version and when it was saved, UTC RFC 3339), the latest. Whether a version was
/// hidden by an overwrite does not matter: only when it was saved decides, so that hiding one
/// never moves an earlier day to another version. `None` when nothing was saved by then.
pub fn version_for_day(saved: &[(u32, String)], day: Date) -> Option<u32> {
    let cutoff = format!("{day}{CUTOFF_UTC}");
    saved
        .iter()
        // To the second: a fraction of a second is not compared (a time on the cutoff second is
        // after it, `<` below).
        .filter(|(_, at)| at.get(..19).is_some_and(|t| t < cutoff.as_str()))
        .map(|(version, _)| *version)
        .max()
}

/// Why a version cannot be switched to: a code and words for the notice.
#[derive(Clone, PartialEq, Debug)]
pub struct NotRunnable {
    pub code: &'static str,
    pub message: String,
}

/// What becomes of the parameter values an operation holds when it switches to a version.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Switch {
    /// The values the version takes as they are (names it declares).
    pub carried: Vec<(String, ParamValue)>,
    /// The values the version in force uses and the new one does not declare: they stop
    /// having any effect.
    pub dropped: Vec<(String, ParamValue)>,
    /// The names the version newly declares, with the declared defaults they are given.
    pub filled: Vec<(String, ParamValue)>,
}

/// The switch from version `in_force` to `wanted` of the Strategy under the parameter values
/// the operation holds, when the version can run: the script reads, the Feature calls expand,
/// the parameters bind (the version's declared names, each given; a value of a name it does
/// not declare is left out, and a name it newly declares is given its declared default), and
/// the structure is the in-force version's ([`crate::Strategy::same_structure`]; a version of
/// another structure is not run until the engine can change midway).
pub fn plan_switch(
    store: &StrategyStore,
    library: &qrp_feature::Library,
    strategy_id: &str,
    in_force: u32,
    wanted: u32,
    values: &[(String, ParamValue)],
) -> Result<Switch, NotRunnable> {
    let refused = |e: PreviewError| NotRunnable {
        code: e.code,
        message: e.message,
    };
    let expand = |version: u32| {
        expand_version(store, library, strategy_id, version).map_err(|e| NotRunnable {
            code: e.code,
            message: e.message,
        })
    };
    let current = expand(in_force)?;
    let used = declarations(&current.definition).map_err(refused)?;
    let current = bind(
        &current.definition,
        &declared_values(&current.definition, values).map_err(refused)?,
    )
    .map_err(refused)?;
    let next = expand(wanted)?;
    let declared = declarations(&next.definition).map_err(refused)?;
    let declares = |name: &str| declared.iter().any(|(d, _)| d == name);
    let filled: Vec<(String, ParamValue)> = declared
        .iter()
        .filter(|(name, _)| !values.iter().any(|(n, _)| n == name))
        .cloned()
        .collect();
    let all: Vec<(String, ParamValue)> = values.iter().cloned().chain(filled.clone()).collect();
    let next = bind(
        &next.definition,
        &declared_values(&next.definition, &all).map_err(refused)?,
    )
    .map_err(refused)?;
    current
        .same_structure(&next)
        .map_err(|difference| NotRunnable {
            code: "STRATEGY_VERSION_STRUCTURE_DIFFERS",
            message: format!(
                "新しく保存した内容は、いま動いている内容と構造が違うため、運用はまだ切り替えられません: {difference}"
            ),
        })?;
    Ok(Switch {
        carried: values
            .iter()
            .filter(|(name, _)| declares(name))
            .cloned()
            .collect(),
        dropped: values
            .iter()
            .filter(|(name, _)| !declares(name) && used.iter().any(|(u, _)| u == name))
            .cloned()
            .collect(),
        filled,
    })
}

/// Whether an operation that follows its Strategy switches from version `in_force` to `wanted`
/// by itself: [`plan_switch`] passes, and no value the version in force uses is dropped
/// (`OPERATION_PARAMETER_DROPPED`: a parameter that was renamed or removed would otherwise
/// lose its value without a word, the new name taking its default; the switch then waits
/// for a person, [`crate::OperationStore::switch_version`]). The defaults given to the names
/// `wanted` newly declares are returned, for the caller to write down.
pub fn check_version(
    store: &StrategyStore,
    library: &qrp_feature::Library,
    strategy_id: &str,
    in_force: u32,
    wanted: u32,
    values: &[(String, ParamValue)],
) -> Result<Vec<(String, ParamValue)>, NotRunnable> {
    let switch = plan_switch(store, library, strategy_id, in_force, wanted, values)?;
    if !switch.dropped.is_empty() {
        let names: Vec<String> = switch
            .dropped
            .iter()
            .map(|(name, _)| format!("${name}"))
            .collect();
        return Err(NotRunnable {
            code: "OPERATION_PARAMETER_DROPPED",
            message: format!(
                "新しい内容は、運用が値を持つ {} を宣言していません（値が使われなくなります）。parameter の対応を確かめてから、切り替えを承認してください",
                names.join("・")
            ),
        });
    }
    Ok(switch.filled)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    fn at(list: &[(u32, &str)]) -> Vec<(u32, String)> {
        list.iter().map(|(v, t)| (*v, (*t).to_owned())).collect()
    }

    #[test]
    fn a_version_saved_before_1800_jst_decides_the_same_day_and_a_later_one_the_next() {
        // 17:00 JST Thursday 2024-06-06 is 08:00 UTC; 18:30 JST is 09:30 UTC.
        let saved = at(&[
            (1, "2024-06-01T00:00:00Z"),
            (2, "2024-06-06T08:00:00Z"),
            (3, "2024-06-06T09:30:00Z"),
        ]);
        assert_eq!(version_for_day(&saved, day("2024-06-05")), Some(1));
        assert_eq!(version_for_day(&saved, day("2024-06-06")), Some(2));
        assert_eq!(version_for_day(&saved, day("2024-06-07")), Some(3));
        assert_eq!(version_for_day(&saved, day("2024-05-31")), None);
    }

    #[test]
    fn the_cutoff_is_exact_and_the_latest_version_wins_not_the_latest_time() {
        let saved = at(&[
            (1, "2024-06-06T08:59:59Z"),
            (2, "2024-06-06T09:00:00Z"),
            (3, "2024-06-06T08:59:59.9Z"),
        ]);
        // 09:00:00 UTC is 18:00 JST: not before it.
        assert_eq!(version_for_day(&saved, day("2024-06-06")), Some(3));
        assert_eq!(version_for_day(&saved, day("2024-06-07")), Some(3));
        // A later number is the later version whatever the clock said when it was saved.
        let skewed = at(&[(2, "2024-06-01T00:00:00Z"), (1, "2024-06-02T00:00:00Z")]);
        assert_eq!(version_for_day(&skewed, day("2024-06-03")), Some(2));
    }
}
