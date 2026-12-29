//! The sources the app itself reads from, declared (docs/spec/data.md §2.3): what each is,
//! whether it needs a key, and which relations and series files it fills. J-Quants is one of
//! them, beside 日本銀行, JPX and the files a person imports; none of them is a provider process
//! (docs/spec/provider.md), because their ingestion is one with the Data Plane's writes. The
//! declaration is what the screens list and what tells which kinds of data a data root holds;
//! nothing on the evaluation's path reads it.

/// How a source's data comes in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Arrival {
    /// The Service fetches it (the data settings screen and the daily fetch).
    Fetched,
    /// A person imports a file they downloaded (a CLI operation).
    Imported,
}

impl Arrival {
    pub fn code(self) -> &'static str {
        match self {
            Arrival::Fetched => "FETCHED",
            Arrival::Imported => "IMPORTED",
        }
    }
}

/// One source of data the app reads from by itself.
#[derive(Clone, Copy, Debug)]
pub struct BuiltinSource {
    /// The name that does not change (`jquants`).
    pub id: &'static str,
    /// The name a person reads.
    pub name: &'static str,
    /// The markets its data is of (`JP`, `FX`): which screens the data serves.
    pub markets: &'static [&'static str],
    /// Whether a person's own key is needed to fetch from it.
    pub needs_key: bool,
    pub arrival: Arrival,
    /// The relations of the Data Plane it fills.
    pub relations: &'static [&'static str],
    /// The files under `<data root>/series/` it fills.
    pub series: &'static [&'static str],
}

/// Every built-in source. A relation or a series file belongs to one source, and every
/// relation a view tells the coverage of has one (the tests below): a relation added later
/// is declared here or the tests fail.
pub const BUILTIN_SOURCES: &[BuiltinSource] = &[
    BuiltinSource {
        id: "jquants",
        name: "J-Quants",
        markets: &["JP"],
        needs_key: true,
        arrival: Arrival::Fetched,
        relations: &[
            "daily_market",
            "daily_adjustment",
            "source_null_ohlc",
            "classification",
            "daily_valuation",
            "fins",
            "index_topix",
            "calendar",
            "margin_interest",
            "short_ratio",
            "short_positions",
            "margin_alert",
            "index_bars",
        ],
        series: &[],
    },
    BuiltinSource {
        id: "jpx",
        name: "日本取引所グループ（上場廃止・監理銘柄）",
        markets: &["JP"],
        needs_key: false,
        arrival: Arrival::Fetched,
        relations: &[
            "delisting_notices",
            "supervision_events",
            "delisting_fetches",
        ],
        series: &[],
    },
    BuiltinSource {
        id: "boj",
        name: "日本銀行（ドル円）",
        markets: &["JP"],
        needs_key: false,
        arrival: Arrival::Fetched,
        relations: &["fx_usdjpy"],
        series: &[],
    },
    BuiltinSource {
        id: "ecb",
        name: "欧州中央銀行（ユーロ参照レート）",
        markets: &["FX"],
        needs_key: false,
        arrival: Arrival::Imported,
        relations: &[],
        series: &["fx_ref_ecb.csv"],
    },
    BuiltinSource {
        id: "cftc",
        name: "CFTC（建玉報告）",
        markets: &["FX"],
        needs_key: false,
        arrival: Arrival::Imported,
        relations: &[],
        series: &["cot.csv", "cot_released.csv"],
    },
    BuiltinSource {
        id: "bis",
        name: "BIS（政策金利）",
        markets: &["FX"],
        needs_key: false,
        arrival: Arrival::Imported,
        relations: &[],
        series: &["policy_rate.csv"],
    },
];

/// The relations and series files a provider process fills (docs/spec/provider.md), which no
/// built-in source declares.
pub const PROVIDER_FILLED: &[&str] = &["fx_bar_m1", "crypto_bar_m1", "fx_swap.csv"];

/// The built-in source that fills a relation or a series file.
pub fn builtin_source_of(name: &str) -> Option<&'static BuiltinSource> {
    BUILTIN_SOURCES
        .iter()
        .find(|source| source.relations.contains(&name) || source.series.contains(&name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relation_or_file_has_one_source() {
        let mut seen = std::collections::BTreeSet::new();
        for source in BUILTIN_SOURCES {
            for name in source.relations.iter().chain(source.series) {
                assert!(seen.insert(*name), "{name} is declared twice");
                assert!(!PROVIDER_FILLED.contains(name), "{name}");
            }
        }
        assert_eq!(builtin_source_of("fins").unwrap().id, "jquants");
        assert_eq!(builtin_source_of("cot.csv").unwrap().id, "cftc");
        assert!(builtin_source_of("fx_bar_m1").is_none());
    }

    #[test]
    fn every_relation_a_view_tells_of_is_declared() {
        let root = tempfile::tempdir().unwrap();
        let view = crate::DataPlane::new(root.path()).open_view().unwrap();
        for covered in view.relation_coverage() {
            assert!(
                builtin_source_of(covered.relation).is_some(),
                "{} has no source",
                covered.relation
            );
        }
    }
}
