//! The data a provider declares outside the markets (`spec.data.datasets`,
//! docs/spec/provider.md §3.4) and what QRP does with it: which dataset becomes which
//! declared relation of the Data Plane (docs/spec/data.md §4.23) and which is not used (with
//! the fact that says why), and one batch of `data.read` (§4.8) into the Data Plane.
//!
//! No company and no use is named here. A dataset is taken in from what it declares: its
//! shape, what its rows hang on, what its period is and the types of its fields.
//!
//! What only QRP states about a row is decided here: when this machine received it
//! (`fetched_at`), the ingestion that brought it (`batch`), and the instant from which a
//! decision may read it (`usable_from`).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use qrp_data::{
    Availability, DataPlane, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue,
    PeriodKind, View,
};
use qrp_provider::data::{self, DataSet, Kind, Observation, Scalar};
use qrp_provider::history::{Rate, Storable};
use qrp_provider::time::format_rfc3339_utc;
use qrp_provider::{CallError, Session};
use serde_json::{Value, json};

use crate::provider_history::{NotUsed, Refusal};

/// One batch ends after this many calls, this long, or this many rows, whichever comes
/// first: the caller asks again for the rest. The rows bound keeps the memory of a backfill
/// in proportion to a page, not to the history (data.md §4.23).
const BATCH_CALLS: u32 = 20;
const BATCH_TIME: Duration = Duration::from_secs(10);
const BATCH_ROWS: usize = 100_000;

/// The pace when the dataset declares no `rate_limit`: one call a second.
const UNDECLARED_RATE: Rate = Rate { calls: 1, per_s: 1 };

/// What a row can hang on (`entity.kind`): the entity is stored as the provider wrote it.
const ENTITY_KINDS: [&str; 5] = ["instrument", "fx_pair", "currency", "market", "custom"];

fn not_used(code: &'static str, fact: impl Into<String>) -> NotUsed {
    NotUsed {
        code,
        fact: fact.into(),
    }
}

fn or_none(declared: Option<&str>) -> &str {
    declared.unwrap_or("宣言なし")
}

/// The declared relation a dataset of `provider` becomes, from what it declares.
pub fn declaration(provider: &str, dataset: &DataSet) -> Result<Declaration, NotUsed> {
    if dataset.shape != "series" {
        return Err(not_used(
            "SHAPE_NOT_USED",
            format!("QuantsDig はこの形({})をまだ取り込まない", dataset.shape),
        ));
    }
    let entity = dataset
        .entity_kind
        .as_deref()
        .filter(|kind| ENTITY_KINDS.contains(kind))
        .ok_or_else(|| {
            not_used(
                "ENTITY_NOT_USED",
                format!(
                    "entity.kind は {}。QuantsDig が取り込むのは {}",
                    or_none(dataset.entity_kind.as_deref()),
                    ENTITY_KINDS.join("・")
                ),
            )
        })?;
    let period = match dataset.period_kind.as_deref() {
        Some("date") => PeriodKind::Date,
        Some("time") => PeriodKind::Time,
        other => {
            return Err(not_used(
                "PERIOD_NOT_USED",
                format!(
                    "period.kind は {}。QuantsDig が取り込むのは date・time",
                    or_none(other)
                ),
            ));
        }
    };
    if dataset.fields.is_empty() {
        return Err(not_used("FIELD_TYPE_NOT_USED", "fields が空"));
    }
    let mut fields = Vec::with_capacity(dataset.fields.len());
    for field in &dataset.fields {
        let kind = match Kind::parse(&field.kind) {
            Some(Kind::Decimal) => FieldKind::Decimal,
            Some(Kind::Integer) => FieldKind::Integer,
            Some(Kind::Text) => FieldKind::Text,
            Some(Kind::Flag) => FieldKind::Flag,
            None => {
                return Err(not_used(
                    "FIELD_TYPE_NOT_USED",
                    format!(
                        "{} の type は {}。QuantsDig が取り込むのは decimal・integer・string・boolean",
                        field.name, field.kind
                    ),
                ));
            }
        };
        fields.push(DeclaredField {
            name: field.name.clone(),
            kind,
            unit: field.unit.clone(),
        });
    }
    let availability = match dataset.availability.as_str() {
        "next_day" => Availability::NextDay,
        "instant" => Availability::Instant,
        other => {
            return Err(not_used(
                "AVAILABILITY_NOT_USED",
                format!(
                    "publication.availability は {other}。QuantsDig が取り込むのは next_day・instant"
                ),
            ));
        }
    };
    let declaration = Declaration {
        provider: provider.to_owned(),
        dataset: dataset.id.clone(),
        schema_version: dataset.schema_version,
        entity: entity.to_owned(),
        period,
        fields,
        availability,
        sealed: dataset.sealed(),
    };
    if declaration.check().is_err() {
        return Err(not_used(
            "NAME_NOT_USED",
            "プロバイダー名は英小文字・数字・「-」「_」、id は英小文字・数字・「.」「_」、fields の name は英小文字・数字・「_」で、重ならず、QuantsDig が付ける列の名前(entity・usable_from・period・period_end・published_at・fetched_at・batch)でないこと",
        ));
    }
    if qrp_data::BUILTIN_SOURCES
        .iter()
        .any(|source| source.id == provider)
    {
        return Err(not_used(
            "NAME_NOT_USED",
            "プロバイダー名が、QuantsDig が自分で読む取得元の名前と同じです(その名前の relation は QuantsDig のものです)",
        ));
    }
    match dataset.access.as_deref() {
        Some("GRANTED") => Ok(declaration),
        other => Err(not_used(
            "ACCESS_NOT_GRANTED",
            format!("access は {}", or_none(other)),
        )),
    }
}

fn storable_json(storable: &Storable) -> Value {
    match storable {
        Storable::Yes => json!({"value": "YES"}),
        Storable::Conditional(conditions) => {
            json!({"value": "CONDITIONAL", "conditions": conditions})
        }
        Storable::No(value) => json!({"value": value}),
    }
}

/// The datasets of `spec.data` for the screen: every declared fact, and for each either the
/// relation it becomes or why it is not used.
pub fn listing(provider: &str, spec: &Value) -> Value {
    let rows: Vec<Value> = data::datasets(spec)
        .iter()
        .map(|dataset| {
            let fields: Vec<Value> = dataset
                .fields
                .iter()
                .map(|field| {
                    json!({"name": field.name, "type": field.kind, "unit": field.unit,
                        "description": field.description})
                })
                .collect();
            let mut row = json!({
                "id": dataset.id, "shape": dataset.shape,
                "schema_version": dataset.schema_version,
                "title": dataset.title, "description": dataset.description,
                "entity": {"kind": dataset.entity_kind, "scheme": dataset.entity_scheme,
                    "class": dataset.entity_class},
                "period": {"kind": dataset.period_kind, "zone": dataset.period_zone,
                    "frequency": dataset.period_frequency},
                "fields": fields,
                "publication": {"stamped": dataset.stamped, "lag": dataset.lag,
                    "availability": dataset.availability},
                "sealed": dataset.sealed(), "daily": dataset.daily,
                "history_from": dataset.history_from, "access": dataset.access,
                "rate_limit": dataset.rate.map(|r| format!("{}/{}s", r.calls, r.per_s)),
                "storable": storable_json(&dataset.storable),
            });
            match declaration(provider, dataset) {
                Ok(declaration) => row["relation"] = json!(declaration.relation()),
                Err(why) => row["not_used"] = json!({"code": why.code, "fact": why.fact}),
            }
            row
        })
        .collect();
    json!({"datasets": rows})
}

/// A period named by hand: `from <= period < to`, as the texts the provider is asked with
/// and as the numbers the rows are checked against.
pub struct Span {
    from: Option<(String, i64)>,
    to: Option<(String, i64)>,
    /// Where an earlier batch of the same period stopped (its `next_cursor`).
    cursor: Option<String>,
}

/// What a request names: a dataset, and optionally a period to read again.
pub struct Request<'a> {
    pub id: &'a str,
    period_from: Option<&'a str>,
    period_to: Option<&'a str>,
    cursor: Option<&'a str>,
    /// Ask the provider for what it says now, over the whole of what it has (or the period
    /// given), and say how that differs from what is shown: nothing is stored, and the saved
    /// progress stays.
    check: bool,
    /// A period read again by hand whose rows are read from now (as the rows of an ordinary
    /// fetch are), not from their publication: what a question showed for an earlier instant
    /// stays as it was.
    from_now: bool,
}

impl<'a> Request<'a> {
    pub fn read(body: &'a Value) -> Result<Request<'a>, Refusal> {
        let invalid = |what: String| (400, "INVALID_BODY", what);
        let text = |key: &'static str, most: usize| match body.get(key).filter(|v| !v.is_null()) {
            None => Ok(None),
            Some(value) => value
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= most)
                .map(Some)
                .ok_or_else(|| invalid(format!("{key} must be a string"))),
        };
        let request = Request {
            id: text("id", 100)?.ok_or_else(|| invalid("id must be a string".to_owned()))?,
            period_from: text("period_from", 40)?,
            period_to: text("period_to", 40)?,
            cursor: text("cursor", 4096)?,
            check: body.get("check") == Some(&Value::Bool(true)),
            from_now: body.get("from_now") == Some(&Value::Bool(true)),
        };
        if request.from_now
            && (request.check || (request.period_from.is_none() && request.period_to.is_none()))
        {
            return Err(invalid(
                "from_now reads a period again (period_from or period_to) and is not a check"
                    .to_owned(),
            ));
        }
        if request.cursor.is_some()
            && request.period_from.is_none()
            && request.period_to.is_none()
            && !request.check
        {
            return Err(invalid(
                "cursor continues a period asked by hand: give period_from or period_to with it"
                    .to_owned(),
            ));
        }
        Ok(request)
    }
}

/// A request checked against the declaration.
pub struct Resolved {
    pub dataset: DataSet,
    pub declaration: Declaration,
    /// The period asked by hand; `None`: the fetch continues from where the last one came.
    span: Option<Span>,
    /// A check (see [`Request::check`]): the rows are compared with what is shown, not stored.
    check: bool,
    /// A period read again whose rows are read from now (see [`Request::from_now`]).
    from_now: bool,
}

/// The key of a dataset's progress and confirmation in the provider's saved state: the
/// dataset and its `schema_version` (another version is another relation).
pub fn key(dataset: &DataSet) -> String {
    format!("{}/v{}", dataset.id, dataset.schema_version)
}

pub fn resolve(provider: &str, spec: &Value, request: &Request<'_>) -> Result<Resolved, Refusal> {
    let dataset = data::datasets(spec)
        .into_iter()
        .find(|d| d.id == request.id)
        .ok_or((404, "DATASET_NOT_FOUND", "no such dataset".to_owned()))?;
    let declaration = declaration(provider, &dataset).map_err(|why| (409, why.code, why.fact))?;
    let dated = declaration.period == PeriodKind::Date;
    let bound = |key: &str, text: Option<&str>| match text {
        None => Ok(None),
        Some(text) => (if dated { data::day } else { data::micros })(text)
            .map(|at| Some((text.to_owned(), at)))
            .ok_or((
                400,
                "INVALID_BODY",
                format!(
                    "{key} must be {}",
                    if dated {
                        "a day (YYYY-MM-DD)"
                    } else {
                        "an instant (YYYY-MM-DDTHH:MM:SSZ)"
                    }
                ),
            )),
    };
    let (from, to) = (
        bound("period_from", request.period_from)?,
        bound("period_to", request.period_to)?,
    );
    let span = (from.is_some() || to.is_some() || request.check).then(|| Span {
        from,
        to,
        cursor: request.cursor.map(str::to_owned),
    });
    Ok(Resolved {
        dataset,
        declaration,
        span,
        check: request.check,
        from_now: request.from_now,
    })
}

/// How far the fetches of a dataset came (kept in the provider's saved state).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// The provider's `next_cursor` of the last answer.
    pub cursor: Option<String>,
    /// The last period received, for a provider that gives no cursor (days or microseconds).
    pub period_through: Option<i64>,
    /// Whether a fetch once reached the end of what the provider had: from then on the
    /// rows are the ordinary ones (data.md §4.23), before that they are the past.
    pub caught_up: bool,
}

fn period_text(declaration: &Declaration, period: i64) -> String {
    match declaration.period {
        PeriodKind::Date => format_rfc3339_utc(period * 86_400)[..10].to_owned(),
        PeriodKind::Time => format_rfc3339_utc(period.div_euclid(1_000_000)),
    }
}

impl Resolved {
    /// Whether the request reads a period again (it does not move the saved progress).
    pub fn by_hand(&self) -> bool {
        self.span.is_some()
    }

    /// The plan for the screen (read only). The number of calls is not known before the
    /// provider answers, and is not guessed.
    pub fn plan(&self, view: &View, progress: &Progress) -> Value {
        let stored = view.declared(&self.declaration.relation());
        let day = |date: qrp_data::Date| date.to_string();
        json!({
            "relation": self.declaration.relation(),
            "sealed": self.declaration.sealed,
            "storable": storable_json(&self.dataset.storable),
            "rate_limit_declared": self.dataset.rate.is_some(),
            "stored_rows": stored.map_or(0, |stored| stored.rows()),
            "stored_span": stored.and_then(|stored| stored.span())
                .map(|(first, last)| json!({"from": day(first), "to": day(last)})),
            "continues": progress.cursor.is_some() || progress.period_through.is_some(),
            "caught_up": progress.caught_up,
            "by_hand": self.by_hand(),
        })
    }
}

/// What one batch did.
pub struct Batch {
    /// The saved progress after the batch; `None` for a period read by hand.
    pub progress: Option<Progress>,
    pub answer: Value,
}

/// Why a batch stored nothing.
pub enum Failure {
    Call(CallError),
    /// The provider's answer is not what the spec says.
    BadAnswer(String),
    /// The Data Plane refused the rows or the declaration (a stable code).
    Refused(&'static str),
    Data(String),
}

/// The instant from which a decision may read a row received at `fetched_at`
/// (data.md §4.23). The instant itself is stored; the boundary the declaration's
/// availability asks for (the next day) is the reader's, with its own market's clock.
///
/// An ordinary fetch: the later of the source's publication and this machine's receipt, so
/// that a late arrival is not read before it was here. The past: the source's publication
/// when the row states it, and otherwise the row is held (not read) until a person adds
/// the publication's record or chooses the declared lag.
fn usable_from(ordinary: bool, published_at: Option<i64>, fetched_at: i64) -> Option<i64> {
    if ordinary {
        Some(published_at.map_or(fetched_at, |published| published.max(fetched_at)))
    } else {
        published_at
    }
}

fn row(observation: Observation, ordinary: bool, fetched_at: i64, batch: u64) -> DeclaredRow {
    DeclaredRow {
        entity: observation.entity,
        period: observation.period,
        period_end: observation.period_end,
        published_at: observation.published_at,
        fetched_at,
        batch,
        usable_from: usable_from(ordinary, observation.published_at, fetched_at),
        fields: observation
            .values
            .into_iter()
            .map(|value| {
                value.map(|value| match value {
                    Scalar::Decimal(v) => FieldValue::Decimal(v),
                    Scalar::Integer(v) => FieldValue::Integer(v),
                    Scalar::Text(v) => FieldValue::Text(v),
                    Scalar::Flag(v) => FieldValue::Flag(v),
                })
            })
            .collect(),
    }
}

/// The number of the next ingestion of a relation: one more than the largest stored.
fn next_batch(view: &View, relation: &str) -> u64 {
    let stored = view.declared(relation).map_or(0, |declared| {
        declared
            .all()
            .iter()
            .flat_map(|chunk| (0..chunk.len()).map(|i| chunk.batch(i)))
            .max()
            .unwrap_or(0)
    });
    stored + 1
}

/// Reads at most one batch of `data.read` and publishes its rows as one view. Without a
/// period asked by hand the fetch continues from `progress`; the rows of a fetch that
/// follows one which reached the end are the ordinary ones.
pub fn fetch(
    session: &Session,
    plane: &DataPlane,
    resolved: &Resolved,
    progress: &Progress,
    fetched_at: i64,
) -> Result<Batch, Failure> {
    let declaration = &resolved.declaration;
    let pause = Duration::from_millis(
        resolved
            .dataset
            .rate
            .unwrap_or(UNDECLARED_RATE)
            .interval_ms(),
    );
    let dated = declaration.period == PeriodKind::Date;
    let kinds: Vec<(&str, Kind)> = resolved
        .dataset
        .fields
        .iter()
        .filter_map(|field| Some((field.name.as_str(), Kind::parse(&field.kind)?)))
        .collect();
    // The rows of a fetch after one that reached the end are the ordinary ones. So are the
    // stamped rows of a fetch that finds rows stored and no progress at all (the progress of
    // the fetch that stored them was not kept: the Service stopped before it wrote
    // `state.json`, or could not write it): that fetch may well have reached the end, and rows
    // read as the past are read from their publication, before this machine had them. When it
    // was not so, the rows added are read late, never early. What is stored already is not
    // added again, and a row with no publication is held as in the past (it is not read at
    // all), so what this fetch says again of the past stays as it was.
    let restarted = !resolved.by_hand()
        && !progress.caught_up
        && *progress == Progress::default()
        && plane
            .open_view()
            .ok()
            .and_then(|view| view.declared(&declaration.relation()).map(|d| d.rows() > 0))
            .unwrap_or(false);
    let ordinary = if resolved.by_hand() {
        resolved.from_now
    } else {
        progress.caught_up || restarted
    };
    let mut cursor = match &resolved.span {
        Some(span) => span.cursor.clone(),
        None => progress.cursor.clone(),
    };
    // A provider that gives no cursor is asked from the last period it gave (that period
    // again: a value of it that came later is seen, and the same values are not added).
    let (from, to) = match &resolved.span {
        Some(span) => (span.from.clone(), span.to.clone()),
        None => (
            progress
                .period_through
                .filter(|_| cursor.is_none())
                .map(|through| (period_text(declaration, through), through)),
            None,
        ),
    };
    let asked = (
        from.as_ref().map(|(_, at)| *at),
        to.as_ref().map(|(_, at)| *at),
    );
    let started_from_cursor = cursor.is_some();
    let started = Instant::now();
    let mut observations: Vec<Observation> = Vec::new();
    let (mut calls, mut complete) = (0, false);
    while calls < BATCH_CALLS && started.elapsed() < BATCH_TIME && observations.len() < BATCH_ROWS {
        if calls > 0 {
            std::thread::sleep(pause);
        }
        let mut params = json!({"dataset": resolved.dataset.id});
        if let Some((text, _)) = &from {
            params["period_from"] = json!(text);
        }
        if let Some((text, _)) = &to {
            params["period_to"] = json!(text);
        }
        if let Some(cursor) = &cursor {
            params["cursor"] = json!(cursor);
        }
        let answer = session.call("data.read", &params).map_err(Failure::Call)?;
        calls += 1;
        let page = data::page(&answer, dated, &kinds, asked).map_err(Failure::BadAnswer)?;
        if !page.complete && page.rows.is_empty() && page.next_cursor == cursor {
            return Err(Failure::BadAnswer(
                "the answer is not complete, has no rows and does not move the cursor".into(),
            ));
        }
        observations.extend(page.rows);
        if page.next_cursor.is_some() {
            cursor = page.next_cursor;
        }
        if page.complete {
            complete = true;
            break;
        }
    }
    // What was asked, said in the answer so that a reader sees how far back this call looked.
    let asked_json = json!({
        "from": from.as_ref().map(|(text, _)| text),
        "to": to.as_ref().map(|(text, _)| text),
        "from_cursor": started_from_cursor,
    });
    if resolved.check {
        let view = plane
            .open_view()
            .map_err(|e| Failure::Data(e.to_string()))?;
        let received = observations.len();
        let unstamped = observations
            .iter()
            .filter(|observation| observation.published_at.is_none())
            .count();
        let found = compare_with_shown(&view, declaration, observations, fetched_at);
        return Ok(Batch {
            progress: None,
            answer: json!({
                "relation": declaration.relation(),
                "check": true, "asked": asked_json,
                "calls": calls, "received": received, "rows": 0, "same": 0, "held": 0,
                "unstamped": unstamped,
                "checked": found.checked, "agree": found.agree,
                "differ": found.differ, "missing": found.missing,
                "examples": found.examples,
                "differ_span": found.span.map(|(first, last)| json!({
                    "from": period_text(declaration, first),
                    // `period_to` is exclusive (provider.md 4.8): the day after the last period. A series
                    // of instants has no next instant to name, so none is given.
                    "to": (declaration.period == PeriodKind::Date).then(|| period_text(declaration, last + 1)),
                    "last": period_text(declaration, last),
                })),
                "ordinary": false, "view": Value::Null, "done": complete,
                "next_cursor": if complete { Value::Null } else { json!(cursor) },
            }),
        });
    }
    let received = observations.len();
    let unstamped = observations
        .iter()
        .filter(|observation| observation.published_at.is_none())
        .count();
    let through = observations.iter().map(|o| o.period).max();
    let (mut added, mut same, mut view) = (0, 0, None);
    if !observations.is_empty() {
        let data = |e: qrp_data::Error| match e {
            qrp_data::Error::Rejected(rejection) => Failure::Refused(rejection.code()),
            other => Failure::Data(other.to_string()),
        };
        let mut ingest = plane.ingest().map_err(data)?;
        let batch = next_batch(&plane.open_view().map_err(data)?, &declaration.relation());
        let rows = observations
            .into_iter()
            .map(|observation| {
                let stamped = observation.published_at.is_some();
                row(
                    observation,
                    ordinary && (stamped || !restarted),
                    fetched_at,
                    batch,
                )
            })
            .collect();
        let staged = ingest.add_declared(declaration, rows).map_err(data)?;
        (added, same) = (staged.added, staged.same);
        if let qrp_data::Publication::Published { view: number, .. } =
            ingest.publish().map_err(data)?
        {
            view = Some(number);
        }
    }
    let by_hand = resolved.by_hand();
    Ok(Batch {
        progress: (!by_hand).then(|| Progress {
            cursor: cursor.clone(),
            period_through: through.max(progress.period_through),
            caught_up: progress.caught_up || complete,
        }),
        answer: json!({
            "relation": declaration.relation(), "asked": asked_json,
            "calls": calls, "received": received, "rows": added, "same": same,
            // Rows without the source's publication: held (not read) when they are the past.
            "unstamped": unstamped,
            "held": if ordinary && !restarted { 0 } else { unstamped },
            "ordinary": ordinary, "view": view, "done": complete,
            // A period read by hand is continued by sending this back with the same period.
            "next_cursor": if by_hand && !complete { json!(cursor) } else { Value::Null },
        }),
    })
}

/// What a check found: of the (entity, period) the provider told, how many are shown as it tells
/// them now, how many are shown another way, and how many are shown nothing.
#[derive(Default)]
struct Found {
    checked: u64,
    agree: u64,
    differ: u64,
    missing: u64,
    examples: Vec<Value>,
    /// The first and the last period that is shown another way or not at all (any of them, not only the
    /// examples): what a reader asks to read again.
    span: Option<(i64, i64)>,
}

/// How many examples a check names.
const EXAMPLES: usize = 5;

/// The state a row tells (the end of its period, its values), widened to `width` fields.
type State = (Option<i64>, Vec<Option<FieldValue>>);

/// What is shown now of `entity` in `period`: the row read last by `now` (the later of two from the
/// same instant is the later received), as the questions read it. `None` when no row is read by then.
fn shown_state(
    stored: &qrp_data::Declared<'_>,
    stored_width: usize,
    width: usize,
    entity: &str,
    period: i64,
    now: i64,
) -> Option<State> {
    let mut best: Option<((i64, u64, i64), State)> = None;
    for chunk in stored.entity(entity) {
        for i in 0..chunk.len() {
            let Some(from) = chunk.usable_from(i).filter(|from| *from <= now) else {
                continue;
            };
            if chunk.period(i) != period {
                continue;
            }
            let order = (from, chunk.batch(i), chunk.fetched_at(i));
            if best.as_ref().is_none_or(|(at, _)| order >= *at) {
                let fields = (0..width)
                    .map(|field| {
                        if field < stored_width {
                            chunk.value(field, i)
                        } else {
                            None
                        }
                    })
                    .collect();
                best = Some((order, (chunk.period_end(i), fields)));
            }
        }
    }
    best.map(|(_, state)| state)
}

/// Compares what the provider says now with what is shown, key by key. Of each (entity, period)
/// the last row told counts (what an ordinary intake would end up showing). Nothing is stored.
fn compare_with_shown(
    view: &View,
    declaration: &Declaration,
    observations: Vec<Observation>,
    now: i64,
) -> Found {
    let mut told: BTreeMap<(String, i64), DeclaredRow> = BTreeMap::new();
    for observation in observations {
        let row = row(observation, true, now, 0);
        told.insert((row.entity.clone(), row.period), row);
    }
    let stored = view.declared(&declaration.relation());
    let stored_width = stored.as_ref().map_or(0, |s| s.declaration().fields.len());
    let mut found = Found::default();
    for ((entity, period), row) in &told {
        found.checked += 1;
        let shown = stored.as_ref().and_then(|stored| {
            shown_state(stored, stored_width, row.fields.len(), entity, *period, now)
        });
        let kind = match shown {
            None => {
                found.missing += 1;
                "missing"
            }
            Some(state) if state == (row.period_end, row.fields.clone()) => {
                found.agree += 1;
                continue;
            }
            Some(_) => {
                found.differ += 1;
                "differ"
            }
        };
        found.span = Some(found.span.map_or((*period, *period), |(first, last)| {
            (first.min(*period), last.max(*period))
        }));
        if found.examples.len() < EXAMPLES {
            found.examples.push(json!({
                "entity": entity, "period": period_text(declaration, *period), "kind": kind,
            }));
        }
    }
    found
}

#[cfg(test)]
mod chain_test;
#[cfg(test)]
mod csv_compare_test;
#[cfg(test)]
mod csv_silent_zero_base_test;
#[cfg(test)]
mod daily_bars_test;
#[cfg(test)]
mod edinet_pit_test;
#[cfg(test)]
mod frozen_test;
#[cfg(all(test, unix))]
mod http_test;
#[cfg(test)]
mod mistakes_test;
#[cfg(test)]
mod story_restart_test;
#[cfg(test)]
mod story_test;
#[cfg(test)]
mod unstamped_test;
#[cfg(test)]
mod usdjpy_series_test;
#[cfg(test)]
mod verdict_table_test;

#[cfg(test)]
mod tests {
    use super::*;

    fn dataset(change: impl FnOnce(&mut Value)) -> DataSet {
        let mut entry = json!({"id": "retail.footfall.d1", "shape": "series",
            "entity": {"kind": "instrument", "scheme": "JP_CODE"},
            "period": {"kind": "date"},
            "fields": [{"name": "visits", "type": "decimal", "unit": "count"},
                       {"name": "open", "type": "boolean"}],
            "terms": {"storable": "YES"}});
        change(&mut entry);
        let spec = json!({"data": {"access": "GRANTED", "datasets": [entry]}});
        data::datasets(&spec).remove(0)
    }

    #[test]
    fn what_is_taken_in_is_decided_from_the_declared_facts() {
        let declared = declaration("mock", &dataset(|_| {})).unwrap();
        assert_eq!(declared.relation(), "mock.retail.footfall.d1.v1");
        assert_eq!(
            (declared.entity.as_str(), declared.period),
            ("instrument", PeriodKind::Date)
        );
        assert_eq!(
            (declared.availability, declared.sealed),
            (Availability::NextDay, false)
        );
        assert_eq!(declared.fields[0].unit.as_deref(), Some("count"));
        assert_eq!(declared.fields[1].kind, FieldKind::Flag);
        let code =
            |change: &dyn Fn(&mut Value)| declaration("mock", &dataset(change)).unwrap_err().code;
        assert_eq!(code(&|d| d["shape"] = json!("x-table")), "SHAPE_NOT_USED");
        assert_eq!(
            declaration("ecb", &dataset(|_| ())).unwrap_err().code,
            "NAME_NOT_USED"
        );
        assert_eq!(
            code(&|d| d["entity"] = json!({"kind": "x-store"})),
            "ENTITY_NOT_USED"
        );
        assert_eq!(code(&|d| d["entity"] = Value::Null), "ENTITY_NOT_USED");
        assert_eq!(
            code(&|d| d["period"] = json!({"kind": "week"})),
            "PERIOD_NOT_USED"
        );
        assert_eq!(code(&|d| d["fields"] = json!([])), "FIELD_TYPE_NOT_USED");
        assert_eq!(
            code(&|d| d["fields"][0]["type"] = json!("x-ratio")),
            "FIELD_TYPE_NOT_USED"
        );
        assert_eq!(
            code(&|d| d["publication"] = json!({"availability": "weekly"})),
            "AVAILABILITY_NOT_USED"
        );
        assert_eq!(code(&|d| d["id"] = json!("Retail")), "NAME_NOT_USED");
        assert_eq!(
            code(&|d| d["fields"][0]["name"] = json!("period")),
            "NAME_NOT_USED"
        );
        assert_eq!(
            code(&|d| d["access"] = json!("UNTESTED")),
            "ACCESS_NOT_GRANTED"
        );
        // Every kind of entity and both kinds of period, with the same declaration's shape.
        for kind in ENTITY_KINDS {
            let timed = dataset(|d| {
                d["entity"] = json!({"kind": kind});
                d["period"] = json!({"kind": "time"});
                d["publication"] = json!({"availability": "instant"});
                d["schema_version"] = json!(3);
            });
            let declared = declaration("mock", &timed).unwrap();
            assert_eq!(declared.relation(), "mock.retail.footfall.d1.v3");
            assert_eq!(
                (
                    declared.entity.as_str(),
                    declared.period,
                    declared.availability
                ),
                (kind, PeriodKind::Time, Availability::Instant)
            );
        }
        // Sealed as declared, else by the terms.
        let conditional = |d: &mut Value| d["terms"] = json!({"storable": "CONDITIONAL"});
        assert!(declaration("mock", &dataset(conditional)).unwrap().sealed);
        let plain = dataset(|d| {
            conditional(d);
            d["storage"] = json!({"sealed": false});
        });
        assert!(!declaration("mock", &plain).unwrap().sealed);
    }

    #[test]
    fn the_instant_a_row_may_be_read_from_is_never_before_it_was_here() {
        let (published, fetched) = (1_000, 5_000);
        // Ordinary: the later of the two; without the source's word, the receipt.
        assert_eq!(usable_from(true, Some(published), fetched), Some(fetched));
        assert_eq!(usable_from(true, Some(9_000), fetched), Some(9_000));
        assert_eq!(usable_from(true, None, fetched), Some(fetched));
        // The past: the source's publication, and without it the row is held.
        assert_eq!(
            usable_from(false, Some(published), fetched),
            Some(published)
        );
        assert_eq!(usable_from(false, None, fetched), None);
    }

    #[test]
    fn a_spec_that_declares_no_dataset_lists_none_and_resolves_nothing() {
        // Every shape an old or a bare provider's spec can have: no `data`, an empty `data`,
        // an empty list, a list of something that is not a dataset (no `id` or no `shape`).
        let specs = [
            json!({"provider": {"name": "old"}, "protocol": {"min": "0.1", "max": "0.2"}}),
            json!({"data": {}}),
            json!({"data": {"datasets": []}}),
            json!({"data": {"datasets": "none"}}),
            json!({"data": {"access": "GRANTED", "datasets": [
                {"shape": "series"}, {"id": "no.shape"}, {"id": 5, "shape": "series"}, 3]}}),
        ];
        for spec in specs {
            assert_eq!(listing("old", &spec), json!({"datasets": []}), "{spec}");
            // Resolving stops before any read: `fetch` takes only what `resolve` returned, so
            // a dataset nobody declared is never asked of the provider.
            for body in [json!({"id": "mock.series.d1"}), json!({"id": "no.shape"})] {
                let request = Request::read(&body).unwrap();
                assert_eq!(
                    resolve("old", &spec, &request).err().map(|r| (r.0, r.1)),
                    Some((404, "DATASET_NOT_FOUND")),
                    "{spec} {body}"
                );
            }
        }
    }

    #[test]
    fn a_request_names_a_dataset_and_optionally_a_period_of_its_kind() {
        let spec = json!({"data": {"access": "GRANTED", "terms": {"storable": "YES"},
            "datasets": [
                {"id": "a.d1", "shape": "series", "entity": {"kind": "custom"},
                 "period": {"kind": "date"}, "fields": [{"name": "level", "type": "decimal"}]},
                {"id": "a.t", "shape": "series", "schema_version": 2,
                 "entity": {"kind": "market"}, "period": {"kind": "time"},
                 "fields": [{"name": "level", "type": "decimal"}]},
                {"id": "a.x", "shape": "x-table"}]}});
        let resolve = |body: Value| {
            let request = Request::read(&body)?;
            resolve("mock", &spec, &request)
        };
        let plain = resolve(json!({"id": "a.d1"})).ok().unwrap();
        assert!(!plain.by_hand());
        assert_eq!(key(&plain.dataset), "a.d1/v1");
        let timed = resolve(json!({"id": "a.t", "period_from": "2026-12-01T00:00:00Z"}))
            .ok()
            .unwrap();
        assert!(timed.by_hand());
        assert_eq!(key(&timed.dataset), "a.t/v2");
        assert_eq!(period_text(&plain.declaration, 20_000), "2024-10-04");
        assert_eq!(
            period_text(&timed.declaration, 1_500_000),
            "1970-01-01T00:00:01Z"
        );
        for (body, code) in [
            (json!({}), "INVALID_BODY"),
            (json!({"id": 5}), "INVALID_BODY"),
            (json!({"id": "a.d1", "cursor": "c"}), "INVALID_BODY"),
            (
                json!({"id": "a.d1", "period_from": "2026-12-01T00:00:00Z"}),
                "INVALID_BODY",
            ),
            (
                json!({"id": "a.t", "period_to": "2026-12-01"}),
                "INVALID_BODY",
            ),
            (json!({"id": "none"}), "DATASET_NOT_FOUND"),
            (json!({"id": "a.x"}), "SHAPE_NOT_USED"),
        ] {
            assert_eq!(
                resolve(body.clone()).err().map(|r| r.1),
                Some(code),
                "{body}"
            );
        }
    }
}
