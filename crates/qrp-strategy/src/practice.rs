//! The practice (docs/spec/practice.md): a person chooses which of a Strategy's purchase
//! candidates to buy. The Preview runs as ever from the first day, with the person's
//! recorded choices as an input ([`Decisions`]); on the first day with candidates the
//! person has not answered it stops and says what the person is asked ([`Question`]).
//! Everything else (the allocation, the fills, the costs, the delisting rules) is the
//! engine's, so the same Strategy over the same days with every candidate bought is the
//! Preview itself.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::{Arc, Mutex};

use qrp_data::{Date, View};
use qrp_dsl::ParamValue;
use qrp_engine::{
    BuyGate, Choice, Decimal, GateAnswer, GateCandidate, GateDay, GateHandle, Instrument,
};

use crate::area::Summary;
use crate::definition::Definition;
use crate::preview::{DayEvent, PreviewError, PreviewRequest, preview_gated};

/// The code of the stop at a day the person has not decided.
pub const DECISION_PENDING: &str = "PRACTICE_DECISION_PENDING";

/// A person's choice about a candidate they were asked about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    Buy,
    Pass,
}

/// What the person has decided so far.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Decisions {
    /// Per decision day D, the candidates the person was asked about, with their choices
    /// (by instrument id). A candidate of the day that is not listed was not asked about
    /// (`HUMAN_UNASKED`): the free slots were full.
    pub days: BTreeMap<Date, Vec<(String, Pick)>>,
    /// Ranges of decision days (both ends included) in which the person stands aside: they
    /// are not asked and no BUY is submitted (`HUMAN_UNASKED` for every candidate).
    pub stand_aside: Vec<(Date, Date)>,
}

/// A candidate the person is asked about.
#[derive(Clone, PartialEq, Debug)]
pub struct QuestionCandidate {
    pub instrument_id: String,
    /// The position in the day's purchase order (from 1).
    pub rank: u32,
    /// One lot at the latest close with the costs; `None` when the close is not a price.
    pub lot_cost: Option<Decimal>,
}

/// What the person is asked on the first day they have not decided.
#[derive(Clone, PartialEq, Debug)]
pub struct Question {
    /// The decision day D.
    pub decision: Date,
    pub cash: Decimal,
    /// With a holding limit, the free slots for new BUYs.
    pub free_slots: Option<usize>,
    pub holdings: usize,
    /// The held instruments sold at the next session's open (their Exit holds on D).
    pub selling: Vec<String>,
    /// The new BUYs of the day in purchase order.
    pub candidates: Vec<QuestionCandidate>,
}

/// Where the run ended.
#[derive(Clone, PartialEq, Debug)]
pub enum Step {
    /// The person has to decide a day.
    Question(Question),
    /// Every day up to the end was decided.
    Finished(Box<Summary>),
}

/// A recorded choice for an instrument that is not a candidate of its day now (the data or
/// the build changed since it was recorded).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Unmatched {
    pub day: Date,
    pub instrument_id: String,
}

/// [`practice_step`]'s result.
#[derive(Clone, PartialEq, Debug)]
pub struct PracticeRun {
    pub step: Step,
    /// The recorded choices that matched no candidate, in the order met.
    pub unmatched: Vec<Unmatched>,
}

struct Pending {
    day: GateDay,
    candidates: Vec<GateCandidate>,
}

/// The gate of a practice: answers from the recorded choices.
struct RecordedGate {
    picks: BTreeMap<Date, BTreeMap<Instrument, Pick>>,
    stand_aside: Vec<(Date, Date)>,
    pending: Option<Pending>,
    unmatched: Vec<(Date, Instrument)>,
}

impl BuyGate for RecordedGate {
    fn answer(&mut self, day: &GateDay, candidates: &[GateCandidate]) -> GateAnswer {
        let d = day.decision;
        if self
            .stand_aside
            .iter()
            .any(|&(from, to)| from <= d && d <= to)
        {
            return GateAnswer::Choices(vec![Choice::Unasked; candidates.len()]);
        }
        let Some(picks) = self.picks.get(&d) else {
            // With every slot taken nothing can be bought, whatever the person says: the day
            // is not asked (docs/spec/practice.md; the candidates stay unasked).
            if day.free_slots == Some(0) {
                return GateAnswer::Choices(vec![Choice::Unasked; candidates.len()]);
            }
            self.pending = Some(Pending {
                day: day.clone(),
                candidates: candidates.to_vec(),
            });
            return GateAnswer::Pending;
        };
        for &instrument in picks.keys() {
            if !candidates.iter().any(|c| c.instrument == instrument) {
                self.unmatched.push((d, instrument));
            }
        }
        GateAnswer::Choices(
            candidates
                .iter()
                .map(|c| match picks.get(&c.instrument) {
                    Some(Pick::Buy) => Choice::Buy,
                    Some(Pick::Pass) => Choice::Pass,
                    None => Choice::Unasked,
                })
                .collect(),
        )
    }
}

/// Runs the Preview of the practice over `request.from..=request.to` with the person's
/// `decisions`. It stops at the first day with new purchase candidates that `decisions`
/// neither answers nor stands aside from, and returns the question; if every day is decided
/// it returns the Preview's summary. `request.to` is the practice's end day; the run never
/// reads a day after the last decided one, so nothing after it is in `area`.
pub fn practice_step(
    view: &View,
    definition: &Definition,
    parameters: &[(&str, ParamValue)],
    request: &PreviewRequest,
    decisions: &Decisions,
    area: &Path,
    on_day: impl FnMut(DayEvent<'_>) -> ControlFlow<()>,
) -> Result<PracticeRun, PreviewError> {
    let mut ids: Vec<&str> = view.instrument_ids().collect();
    ids.sort_unstable();
    let ordinal = |id: &str| ids.binary_search(&id).ok().map(|k| k as Instrument);
    let mut gate = RecordedGate {
        picks: BTreeMap::new(),
        stand_aside: decisions.stand_aside.clone(),
        pending: None,
        unmatched: Vec::new(),
    };
    let mut unknown = Vec::new();
    for (&day, choices) in &decisions.days {
        let picks = gate.picks.entry(day).or_default();
        for (id, pick) in choices {
            match ordinal(id) {
                Some(instrument) => {
                    picks.insert(instrument, *pick);
                }
                None => unknown.push(Unmatched {
                    day,
                    instrument_id: id.clone(),
                }),
            }
        }
    }
    let gate = Arc::new(Mutex::new(gate));
    let handle: GateHandle = gate.clone();
    let result = preview_gated(
        view,
        definition,
        parameters,
        request,
        Some(&handle),
        area,
        on_day,
    );
    let mut gate = gate.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let name = |instrument: Instrument| ids[instrument as usize].to_owned();
    let mut unmatched = unknown;
    unmatched.extend(gate.unmatched.iter().map(|&(day, instrument)| Unmatched {
        day,
        instrument_id: name(instrument),
    }));
    let step = match result {
        Ok(summary) => Step::Finished(Box::new(summary)),
        Err(error) if error.code == DECISION_PENDING => {
            let pending = gate
                .pending
                .take()
                .expect("a pending stop comes from the gate");
            Step::Question(Question {
                decision: pending.day.decision,
                cash: pending.day.cash,
                free_slots: pending.day.free_slots,
                holdings: pending.day.holdings,
                selling: pending.day.selling.iter().map(|&i| name(i)).collect(),
                candidates: pending
                    .candidates
                    .iter()
                    .map(|c| QuestionCandidate {
                        instrument_id: name(c.instrument),
                        rank: c.rank,
                        lot_cost: c.lot_cost,
                    })
                    .collect(),
            })
        }
        Err(error) => return Err(error),
    };
    Ok(PracticeRun { step, unmatched })
}

/// The gate of a shadow run: buys exactly the listed candidates of the listed days.
struct ShadowGate {
    buys: BTreeMap<Date, BTreeSet<Instrument>>,
}

impl BuyGate for ShadowGate {
    fn answer(&mut self, day: &GateDay, candidates: &[GateCandidate]) -> GateAnswer {
        let wanted = self.buys.get(&day.decision);
        GateAnswer::Choices(
            candidates
                .iter()
                .map(|c| match wanted {
                    Some(set) if set.contains(&c.instrument) => Choice::Buy,
                    _ => Choice::Unasked,
                })
                .collect(),
        )
    }
}

/// Runs the Preview of `definition` where the only BUYs are the `buys` (per decision day,
/// instrument ids): what each would have done had it been bought at the next open and held
/// to the Strategy's own exit. Meant for a request with cash and positions that never run
/// out, so that the positions do not touch each other. The ids that are not candidates of
/// their day then are simply not bought; an id already held is not bought again.
pub fn shadow_run(
    view: &View,
    definition: &Definition,
    parameters: &[(&str, ParamValue)],
    request: &PreviewRequest,
    buys: &BTreeMap<Date, Vec<String>>,
    area: &Path,
) -> Result<Summary, PreviewError> {
    let mut ids: Vec<&str> = view.instrument_ids().collect();
    ids.sort_unstable();
    let ordinal = |id: &str| ids.binary_search(&id).ok().map(|k| k as Instrument);
    let gate = ShadowGate {
        buys: buys
            .iter()
            .map(|(&day, names)| {
                (
                    day,
                    names
                        .iter()
                        .filter_map(|n| ordinal(n))
                        .collect::<BTreeSet<_>>(),
                )
            })
            .collect(),
    };
    let handle: GateHandle = Arc::new(Mutex::new(gate));
    preview_gated(
        view,
        definition,
        parameters,
        request,
        Some(&handle),
        area,
        |_| ControlFlow::Continue(()),
    )
}
