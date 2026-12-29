//! The features a handed-out build keeps shut (`docs/release/shut.json`, docs/spec/runtime.md 1.11).
//!
//! The list is one file of the repository. The handbook's build reads it to leave out the
//! passages of a shut feature; the Service reads it, in a handed-out build only, to answer 404
//! `FEATURE_SHUT` on the API of the feature, to leave the providers of its markets out of the
//! list that can be approved, and to tell the screen which features are shut
//! (`GET /api/health`, `shut`).
//!
//! A handed-out build is one built with the cargo feature `handed-out` (`scripts/make-dist.sh
//! --handed-out`, which `--with-demo`, the dist for other people, implies). The build one's own
//! machine runs, and a build of the repository, shut nothing: a feature shut for others is not
//! shut for the person who builds it. A handed-out build opens a feature again when the home
//! holds a file `open-features` that names it (one name per line, `#` starts a comment), as
//! `fx-orders-owner` is kept by the owner of the machine.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

/// `docs/release/shut.json` as the build carries it.
const LIST: &str = include_str!("../../../docs/release/shut.json");

/// Whether this binary was built as a handed-out build.
pub const HANDED_OUT: bool = cfg!(feature = "handed-out");

/// The features shut for this Service, and what belongs to each.
#[derive(Debug, Clone, Default)]
pub struct Shut {
    shut: Vec<Feature>,
}

#[derive(Debug, Clone)]
struct Feature {
    name: String,
    /// The first segments after `/api/` that belong to the feature.
    api: Vec<String>,
    /// The beginnings of the names of the assets of the feature (`gmo.crypto.`): a QQL query
    /// that names one is of the feature, though its path (`/api/qql/run`) is not.
    assets: Vec<String>,
    /// The kinds of import line (`alt` of `import alt …`) that belong to the feature: a Strategy
    /// that declares one is of the feature, whatever else its text says.
    imports: Vec<String>,
    /// The markets a provider declares for the feature (`spec.markets`, known once it ran).
    markets: Vec<String>,
    /// The providers named for the feature (known before they ran).
    providers: Vec<String>,
}

impl Shut {
    /// What nothing is shut by: the build of one's own machine, and every test that does not
    /// ask for it.
    pub fn none() -> Shut {
        Shut::default()
    }

    /// The features of the list this build is handed out with, but for those the home opens
    /// (`open_features`: the contents of the file `open-features`, if there is one). Of a build
    /// that is not handed out nothing is shut.
    pub fn of_this_build(open_features: Option<&str>) -> Shut {
        if HANDED_OUT {
            Shut::handed_out(LIST, open_features)
        } else {
            Shut::none()
        }
    }

    /// Reads `list` (the contents of shut.json) as a handed-out build does.
    pub fn handed_out(list: &str, open_features: Option<&str>) -> Shut {
        let opened: BTreeSet<&str> = open_features
            .unwrap_or_default()
            .lines()
            .map(|line| line.split('#').next().unwrap_or("").trim())
            .filter(|line| !line.is_empty())
            .collect();
        let list: Value = serde_json::from_str(list).unwrap_or(Value::Null);
        let strings = |entry: &Value, key: &str| -> Vec<String> {
            entry[key]
                .as_array()
                .map(|all| {
                    all.iter()
                        .filter_map(|one| one.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        let shut = list["shut"]
            .as_array()
            .map(|all| {
                all.iter()
                    .filter_map(|entry| {
                        let name = entry["feature"].as_str()?;
                        (!opened.contains(name)).then(|| Feature {
                            name: name.to_owned(),
                            api: strings(entry, "api"),
                            assets: strings(entry, "assets"),
                            imports: strings(entry, "imports"),
                            markets: strings(entry, "markets"),
                            providers: strings(entry, "providers"),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Shut { shut }
    }

    /// The file `open-features` of `home_file`, read once when the Service starts.
    pub fn of_this_build_at(open_features_file: &Path) -> Shut {
        let text = std::fs::read_to_string(open_features_file).ok();
        let shut = Shut::of_this_build(text.as_deref());
        shut.shut_the_compile();
        shut
    }

    /// Tells the compile of an expression which kinds of import line it refuses
    /// (`qrp_dsl::shut_import_kinds`), so that what a request's text cannot show (a saved
    /// Strategy called by its id, an operation, the nightly computation) is refused where the
    /// expression is read. Once, when the Service starts: it is the process's, so a test
    /// that builds a `Shut` of its own does not set it.
    pub fn shut_the_compile(&self) {
        let kinds: Vec<&str> = self
            .shut
            .iter()
            .flat_map(|f| f.imports.iter().map(String::as_str))
            .collect();
        qrp_dsl::shut_import_kinds(&kinds);
    }

    /// The names of the shut features, for the screen.
    pub fn names(&self) -> Vec<&str> {
        self.shut.iter().map(|f| f.name.as_str()).collect()
    }

    /// The feature the API path (the segments after `/api/`) belongs to, if it is shut.
    pub fn api_of(&self, first_segment: &str) -> Option<&str> {
        self.shut
            .iter()
            .find(|f| f.api.iter().any(|api| api == first_segment))
            .map(|f| f.name.as_str())
    }

    /// The shut feature one of whose assets `text` names (a QQL query's text: its `asset`, its
    /// `assets`, the `asset =` of a script), if any.
    pub fn asset_in(&self, text: &str) -> Option<&str> {
        self.shut
            .iter()
            .find(|f| f.assets.iter().any(|asset| text.contains(asset.as_str())))
            .map(|f| f.name.as_str())
    }

    /// The shut feature one of whose import kinds a text of `body` (a string anywhere in it: a
    /// Strategy's script, its declarations) declares as an import line (`import alt …`), if
    /// any. The lines are read the way the parser reads a declaration
    /// ([`qrp_dsl::import_kinds`]): extra blanks, a tab or a JSON escape do not hide one, and a
    /// word that only appears in a comment or in the middle of a line is not one.
    pub fn import_in(&self, body: &Value) -> Option<&str> {
        fn strings<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
            match value {
                Value::String(text) => out.push(text),
                Value::Array(all) => all.iter().for_each(|one| strings(one, out)),
                Value::Object(map) => map.values().for_each(|one| strings(one, out)),
                _ => {}
            }
        }
        if self.shut.iter().all(|f| f.imports.is_empty()) {
            return None;
        }
        let mut texts = Vec::new();
        strings(body, &mut texts);
        let kinds: Vec<&str> = texts.into_iter().flat_map(qrp_dsl::import_kinds).collect();
        self.shut
            .iter()
            .find(|f| f.imports.iter().any(|kind| kinds.contains(&kind.as_str())))
            .map(|f| f.name.as_str())
    }

    /// Whether the provider `name`, which declares these markets (none while it has not run),
    /// belongs to a shut feature.
    pub fn shuts_provider<'a>(
        &self,
        name: &str,
        markets: impl IntoIterator<Item = &'a str>,
    ) -> bool {
        let markets: Vec<&str> = markets.into_iter().collect();
        self.shut.iter().any(|f| {
            f.providers.iter().any(|p| p == name)
                || f.markets.iter().any(|m| markets.contains(&m.as_str()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const LIST: &str = r#"{"shut": [
        {"feature": "crypto", "since": "2026-12-16", "why": "x", "words": ["w"],
         "api": ["crypto"], "assets": ["gmo.crypto."], "markets": ["CRYPTO"],
         "providers": ["gmo-coin"]},
        {"feature": "other", "since": "2026-12-16", "why": "x", "words": ["o"], "api": ["other"]}]}"#;

    /// A handed-out build shuts what the list names; the home opens a feature by name; a build
    /// that is not handed out shuts nothing.
    #[test]
    fn the_list_shuts_features_and_the_home_opens_them_again() {
        let shut = Shut::handed_out(LIST, None);
        assert_eq!(shut.names(), ["crypto", "other"]);
        assert_eq!(shut.api_of("crypto"), Some("crypto"));
        assert_eq!(shut.api_of("fx"), None);
        assert_eq!(
            shut.asset_in(r#"{"asset":"gmo.crypto.btcjpy.m1"}"#),
            Some("crypto")
        );
        assert_eq!(shut.asset_in(r#"{"asset":"gmo.fx.usdjpy.m1"}"#), None);
        assert!(shut.shuts_provider("x", ["FX", "CRYPTO"]));
        assert!(shut.shuts_provider("gmo-coin", []));
        assert!(!shut.shuts_provider("gmo-fx", ["FX"]));
        let opened = Shut::handed_out(
            LIST,
            Some("# mine\ncrypto  # my machine keeps the trades\n"),
        );
        assert_eq!(opened.names(), ["other"]);
        assert_eq!(opened.api_of("crypto"), None);
        assert_eq!(opened.asset_in("gmo.crypto.btcjpy.m1"), None);
        assert!(!opened.shuts_provider("gmo-coin", ["CRYPTO"]));
        assert!(Shut::none().names().is_empty());
        assert!(Shut::handed_out("not json", None).names().is_empty());
    }

    /// The list the build carries is read as it is written: a handed-out build shuts each
    /// feature it names, with the API, the assets, the market and the providers that belong
    /// to it (it names none while nothing is shut: crypto was opened on 2026-12-22, without
    /// orders).
    #[test]
    fn the_list_of_the_repository_shuts_what_it_names() {
        let list: Value = serde_json::from_str(super::LIST).unwrap();
        let entries = list["shut"].as_array().expect("a list of features");
        let shut = Shut::handed_out(super::LIST, None);
        let named: Vec<&str> = entries
            .iter()
            .map(|e| e["feature"].as_str().expect("a name"))
            .collect();
        assert_eq!(shut.names(), named);
        for entry in entries {
            let name = entry["feature"].as_str().unwrap();
            let each = |key: &str| -> Vec<&str> {
                entry[key]
                    .as_array()
                    .map(|all| all.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default()
            };
            for api in each("api") {
                assert_eq!(shut.api_of(api), Some(name), "{name} {api}");
            }
            for asset in each("assets") {
                assert_eq!(shut.asset_in(&format!("asset = {asset}x")), Some(name));
            }
            for kind in each("imports") {
                let body = json!({"strategy": {"script": format!("import {kind} x.y.v1 as a")}});
                assert_eq!(shut.import_in(&body), Some(name), "{name} {kind}");
            }
            for market in each("markets") {
                assert!(shut.shuts_provider("another", [market]), "{name} {market}");
            }
            for provider in each("providers") {
                assert!(shut.shuts_provider(provider, []), "{name} {provider}");
            }
        }
        // Nothing the list does not name is shut.
        assert_eq!(shut.api_of("fx"), None);
        assert_eq!(shut.asset_in("asset = gmo.fx.usdjpy.m1"), None);
        assert_eq!(
            shut.import_in(&json!({"script": "import primary jquants.equity.daily as s"})),
            None
        );
        assert!(!shut.shuts_provider("gmo-fx", ["FX"]));
    }

    /// In a build handed out the feature is shut; in the other builds nothing is: one
    /// assertion of the pair runs in each of the two builds (`cargo test --features handed-out`).
    #[test]
    fn a_build_that_is_handed_out_shuts_the_list_and_another_shuts_nothing() {
        let shut = Shut::of_this_build(None);
        if HANDED_OUT {
            let all: Value = serde_json::from_str(super::LIST).unwrap();
            let named: Vec<&str> = all["shut"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|e| e["feature"].as_str())
                .collect();
            assert_eq!(shut.names(), named);
            // The home opens each of them by name.
            let opened = format!("{}\n", named.join("\n"));
            assert!(Shut::of_this_build(Some(&opened)).names().is_empty());
        } else {
            assert!(shut.names().is_empty());
        }
    }
}
