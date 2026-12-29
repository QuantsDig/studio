//! Whether the fields read of a source's rows are in the rows it answers
//! (docs/spec/data.md §2.3). A reader that asks for a field under a name the source does
//! not use reads "nothing stated" from every row, which no rejection tells (2026-12-06:
//! `NxFNP` for `NxFNp`). Counting the rows that hold each read field's key tells it at the
//! first answer.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::jquants::jquants_read_fields;

/// Of one endpoint: the rows counted, and for each field read of a row how many of them
/// hold its key (whatever the value, null included).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EndpointFields {
    pub rows: u64,
    pub present: BTreeMap<&'static str, u64>,
}

/// A read field that none of the counted rows of its endpoint holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AbsentField {
    pub endpoint: &'static str,
    pub field: &'static str,
    pub rows: u64,
}

/// The counts of the J-Quants answers given to [`SourceFields::count`], by endpoint.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceFields {
    endpoints: BTreeMap<&'static str, EndpointFields>,
}

#[derive(Deserialize)]
struct Keys {
    data: Vec<BTreeMap<String, IgnoredAny>>,
}

impl SourceFields {
    pub fn new() -> Self {
        SourceFields::default()
    }

    /// Counts the rows of one answer of `endpoint` (one of
    /// [`crate::JQUANTS_ENDPOINTS`]). An endpoint this crate does not read and a body
    /// that is not `{"data": [{...}]}` count nothing: telling those is the reader's part.
    pub fn count(&mut self, endpoint: &str, body: &[u8]) {
        let Some((&endpoint, fields)) = crate::JQUANTS_ENDPOINTS
            .iter()
            .find(|known| **known == endpoint)
            .zip(jquants_read_fields(endpoint))
        else {
            return;
        };
        let Ok(keys) = serde_json::from_slice::<Keys>(body) else {
            return;
        };
        let counted = self.endpoints.entry(endpoint).or_default();
        for field in fields {
            counted.present.entry(field).or_default();
        }
        for row in &keys.data {
            counted.rows += 1;
            for field in fields {
                if row.contains_key(*field) {
                    *counted.present.entry(field).or_default() += 1;
                }
            }
        }
    }

    /// The endpoints counted, in name order.
    pub fn endpoints(&self) -> impl Iterator<Item = (&'static str, &EndpointFields)> {
        self.endpoints
            .iter()
            .map(|(name, counted)| (*name, counted))
    }

    /// The read fields that none of the rows of their endpoint holds (an endpoint without
    /// a row tells nothing).
    pub fn absent(&self) -> Vec<AbsentField> {
        let mut absent = Vec::new();
        for (endpoint, counted) in &self.endpoints {
            if counted.rows == 0 {
                continue;
            }
            for (field, present) in &counted.present {
                if *present == 0 {
                    absent.push(AbsentField {
                        endpoint,
                        field,
                        rows: counted.rows,
                    });
                }
            }
        }
        absent
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Every endpoint's reader is a struct with named fields, so the list of what is read
    /// comes from the reader itself.
    #[test]
    fn every_endpoint_tells_the_fields_it_reads() {
        for endpoint in crate::JQUANTS_ENDPOINTS {
            let fields = jquants_read_fields(endpoint).unwrap();
            assert!(!fields.is_empty(), "{endpoint}");
        }
        assert_eq!(jquants_read_fields("fins/dividend"), None);
        assert_eq!(
            jquants_read_fields("equities/valuation").unwrap(),
            ["Code", "Date", "MktCap"]
        );
        let margin = jquants_read_fields("markets/margin-interest").unwrap();
        assert_eq!(margin.len(), 16);
        assert!(margin.contains(&"LongStdVal"));
    }

    /// The synthetic answers of this crate's own definition of what it reads of each endpoint
    /// (`tests/fixtures/jquants/synthetic-answers.json`): one answer per endpoint with one row that holds every
    /// field the reader asks for, each with a null value (a key with a null value is there). Written by this
    /// project, not copied from the source's data-spec; the names are the ones the readers look for in the API's
    /// answers (data.md §2.2). A tree that has only this file and the code is enough to run the tests below.
    const SYNTHETIC_ANSWERS: &str =
        include_str!("../tests/fixtures/jquants/synthetic-answers.json");

    fn synthetic_answers() -> BTreeMap<String, serde_json::Value> {
        serde_json::from_str(SYNTHETIC_ANSWERS).expect("synthetic-answers.json")
    }

    /// The fields of the one row of a synthetic answer, in name order.
    fn fixture_fields(answer: &serde_json::Value) -> Vec<String> {
        let rows = answer["data"].as_array().expect("data");
        assert_eq!(rows.len(), 1, "one row per synthetic answer");
        rows[0].as_object().expect("row").keys().cloned().collect()
    }

    /// What the readers ask for and what the definition says are the same names, both ways: a reader that
    /// loses a field or asks for it under another name (`NxFNP` for `NxFNp`, 2026-12-06) fails here, in a tree
    /// that has nothing but this crate. Changing a field a reader asks for means changing the definition in
    /// the same change, on purpose.
    #[test]
    fn the_synthetic_answers_hold_exactly_the_fields_the_readers_ask_for() {
        let answers = synthetic_answers();
        for endpoint in crate::JQUANTS_ENDPOINTS {
            let answer = answers
                .get(endpoint)
                .unwrap_or_else(|| panic!("{endpoint}: no synthetic answer"));
            let defined = fixture_fields(answer);
            let mut read: Vec<String> = jquants_read_fields(endpoint)
                .unwrap()
                .iter()
                .map(|f| (*f).to_owned())
                .collect();
            read.sort();
            let only_read: Vec<_> = read.iter().filter(|f| !defined.contains(f)).collect();
            let only_defined: Vec<_> = defined.iter().filter(|f| !read.contains(f)).collect();
            assert!(
                only_read.is_empty() && only_defined.is_empty(),
                "{endpoint}: read but not defined {only_read:?}; defined but not read {only_defined:?}"
            );
        }
        for endpoint in answers.keys() {
            assert!(
                crate::JQUANTS_ENDPOINTS.contains(&endpoint.as_str()),
                "{endpoint}: a synthetic answer of an endpoint that is not read"
            );
        }
    }

    /// The spelling that was read wrongly until 2026-12-06 (`NxFNP` for `NxFNp`), checked in a tree that has
    /// nothing but this crate: the definition and the reader both say `NxFNp`.
    #[test]
    fn the_forecast_net_profit_field_is_read_by_its_spelling() {
        let summary = jquants_read_fields("fins/summary").unwrap();
        assert!(summary.contains(&"NxFNp"));
        assert!(!summary.contains(&"NxFNP"));
        let defined = fixture_fields(&synthetic_answers()["fins/summary"]);
        assert!(defined.iter().any(|f| f == "NxFNp"));
        assert!(!defined.iter().any(|f| f == "NxFNP"));
    }

    /// A synthetic answer holds every field read (null values included), so counting it tells nothing
    /// absent; with one field taken out, or its name misspelt (the case of its last letter changed), the
    /// count tells exactly that field, for every field of every endpoint.
    #[test]
    fn a_field_taken_out_or_misspelt_in_a_synthetic_answer_is_told() {
        let answers = synthetic_answers();
        let flip = |name: &str| -> String {
            let mut chars: Vec<char> = name.chars().collect();
            let last = chars.pop().unwrap();
            chars.push(if last.is_ascii_lowercase() {
                last.to_ascii_uppercase()
            } else if last.is_ascii_uppercase() {
                last.to_ascii_lowercase()
            } else {
                'x'
            });
            chars.into_iter().collect()
        };
        for endpoint in crate::JQUANTS_ENDPOINTS {
            let answer = &answers[endpoint];
            let mut whole = SourceFields::new();
            whole.count(endpoint, answer.to_string().as_bytes());
            assert_eq!(whole.absent(), [], "{endpoint}");
            let (_, counted) = whole.endpoints().next().unwrap();
            assert_eq!(counted.rows, 1, "{endpoint}");
            for field in jquants_read_fields(endpoint).unwrap() {
                let mut taken = answer.clone();
                taken["data"][0].as_object_mut().unwrap().remove(*field);
                let mut misspelt = answer.clone();
                let row = misspelt["data"][0].as_object_mut().unwrap();
                let value = row.remove(*field).unwrap();
                row.insert(flip(field), value);
                for (how, changed) in [("taken out", taken), ("misspelt", misspelt)] {
                    let mut counted = SourceFields::new();
                    counted.count(endpoint, changed.to_string().as_bytes());
                    assert_eq!(
                        counted.absent(),
                        [AbsentField {
                            endpoint,
                            field,
                            rows: 1
                        }],
                        "{endpoint}: {field} {how}"
                    );
                }
            }
        }
    }

    /// A field read under a name the source does not use is in none of the rows, and is
    /// told once a row is counted; a key with a null value is there.
    #[test]
    fn a_field_read_under_another_name_is_told_absent() {
        let mut counted = SourceFields::new();
        counted.count("equities/valuation", br#"{"data": []}"#);
        assert_eq!(counted.absent(), []);
        let body = json!({"data": [
            {"Code": "72030", "Date": "2024-01-04", "MktCAP": 1.0, "Other": 2},
            {"Code": "67580", "Date": "2024-01-04", "MktCAP": null},
        ]});
        counted.count("equities/valuation", body.to_string().as_bytes());
        assert_eq!(
            counted.absent(),
            [AbsentField {
                endpoint: "equities/valuation",
                field: "MktCap",
                rows: 2,
            }]
        );
        let body = json!({"data": [{"Code": "72030", "Date": "2024-01-05", "MktCap": null}]});
        counted.count("equities/valuation", body.to_string().as_bytes());
        assert_eq!(counted.absent(), []);
        let (_, valuation) = counted.endpoints().next().unwrap();
        assert_eq!(valuation.rows, 3);
        assert_eq!(valuation.present["MktCap"], 1);
        assert_eq!(valuation.present["Code"], 3);
        // Not this crate's to count.
        counted.count("fins/dividend", br#"{"data": [{"Code": "1"}]}"#);
        counted.count("equities/valuation", b"not json");
        assert_eq!(counted.endpoints().count(), 1);
    }
}
