//! Staging of validated provider responses and the atomic publish of a new view.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::mem;

use arrow_array::cast::AsArray;
use arrow_array::{Array, RecordBatch, UInt32Array};
use arrow_ipc::writer::FileWriter;
use arrow_select::interleave::interleave;
use arrow_select::take::take_record_batch;
use serde_json::{Value, json};

use crate::date::Date;
use crate::declared::{DECLARATION_SUFFIX, Declaration, DeclaredRow, DeclaredStaged};
use crate::error::{Error, Rejection, Result};
use crate::relation::{
    Calendar, CalendarColumns, Classification, ClassificationRow, CryptoBar, CryptoBarM1,
    DailyAdjustment, DailyMarket, DailyValuation, DelistingFetch, DelistingFetches,
    DelistingNotices, FX_FIRST_REGISTERED_CODE, FX_MINUTE_MICROS, Fins, FxBar, FxBarM1,
    FxInstrument, FxInstrumentRegistry, FxUsdjpy, IndexBars, IndexTopix, MarginAlert,
    MarginInterest, Relation, ShortPositions, ShortRatio, SourceNullOhlc, SupervisionEvents,
    crypto_symbol_code, fx_pair_code, instruments_batch, instruments_schema,
};
use crate::store::{
    DataPlane, FORMAT, Manifest, OLDEST_UPGRADABLE_FORMAT, SEALED_FORMAT, Segment, SegmentFile,
    SegmentMeta, View, map_batch, sync_dir, write_atomically,
};
use crate::{boj, delisting, fins, jpx, jquants};

/// A relation that is not bucketed by month ([`Relation::MONTHLY`]) with more segments than
/// this after a publish is merged into one segment. Month-bucketed relations never merge
/// across months: they keep one segment per calendar month instead.
pub const COMPACTION_THRESHOLD: usize = 20;

/// Staged state per key; `None` removes the key (a priced row that is now all-NULL, or the
/// reverse, moves between `daily_market` and `source_null_ohlc`).
type Staged<R> = Vec<(<R as Relation>::Key, Option<<R as Relation>::Row>)>;

/// Stored rows in key order.
type Rows<R> = Vec<(<R as Relation>::Key, <R as Relation>::Row)>;

#[derive(Debug, PartialEq, Eq)]
pub enum Publication {
    /// Every staged row equals the published row; no view was published.
    Unchanged,
    Published {
        view: u64,
        /// The earliest day whose rows the publish changed (replaced, removed or added) on
        /// or before the previous view's last `daily_market` day, in the relations that an
        /// evaluation reads: a re-received day.
        /// `None` when the publish only appended days after it. The view records it
        /// ([`crate::View::rewritten_since`]), so that state stored for earlier views is
        /// cut back from that day (docs/spec/data.md §4.6).
        rewritten_from: Option<Date>,
    },
}

/// What [`Ingest::add_fx_bars`] staged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FxBarsStaged {
    pub rows: usize,
    /// Of `rows`, the bars whose ASK close is below the BID close.
    pub crossed: usize,
}

/// What [`Ingest::add_crypto_bars`] staged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CryptoBarsStaged {
    pub rows: usize,
    /// Of `rows`, the bars of a minute nothing traded in (a volume of zero).
    pub untraded: usize,
}

/// One ingest: responses are validated and staged by the `add_*` methods, then published
/// together as one new view. A rejected response leaves the staged state unchanged.
pub struct Ingest<'a> {
    plane: &'a DataPlane,
    _write_lock: File,
    base: View,
    instruments: Vec<String>,
    instrument_index: HashMap<String, u32>,
    daily_market: Staged<DailyMarket>,
    daily_adjustment: Staged<DailyAdjustment>,
    source_null_ohlc: Staged<SourceNullOhlc>,
    classification: Staged<Classification>,
    calendar: Staged<Calendar>,
    fx_usdjpy: Staged<FxUsdjpy>,
    fx_bar_m1: Staged<FxBarM1>,
    fx_instrument: Staged<FxInstrumentRegistry>,
    crypto_bar_m1: Staged<CryptoBarM1>,
    daily_valuation: Staged<DailyValuation>,
    index_topix: Staged<IndexTopix>,
    fins: Staged<Fins>,
    delisting_notices: Staged<DelistingNotices>,
    delisting_fetches: Staged<DelistingFetches>,
    supervision_events: Staged<SupervisionEvents>,
    margin_interest: Staged<MarginInterest>,
    short_ratio: Staged<ShortRatio>,
    short_positions: Staged<ShortPositions>,
    margin_alert: Staged<MarginAlert>,
    index_bars: Staged<IndexBars>,
    /// The rows to add to the relations providers declared, by relation
    /// ([`Ingest::add_declared`]).
    declared: BTreeMap<String, (Declaration, Vec<DeclaredRow>)>,
}

/// One instrument's row of one session, as a source read it (unadjusted). `ohlc` is `None`
/// when any of the four prices is null (the row goes to `source_null_ohlc`); the factor is
/// the split factor of the day.
#[derive(Debug, Clone, PartialEq)]
pub struct DailyRecord {
    pub instrument_id: String,
    pub date: Date,
    pub ohlc: Option<crate::relation::Bar>,
    pub adjustment_factor: Option<f64>,
}

/// What the Data Plane asks of the rows of one answer, whoever read them, with the codes
/// that the J-Quants reading refuses the same rows with ([`jquants::daily_bars`], which also
/// checks them for an answer, in the order its rows come): the instrument is one of this
/// market's, the prices, the volume, the turnover and the factor are finite numbers, the volume
/// and the turnover are not negative and the factor is above 0; one row for an instrument and
/// a day; and at least one priced row (an answer with none says the day is not published yet,
/// [`Rejection::JquantsDailyNotAvailable`]).
fn check_daily(records: &[DailyRecord]) -> std::result::Result<(), Rejection> {
    let mut keys = HashSet::with_capacity(records.len());
    for record in records {
        if !jquants::is_instrument_id(&record.instrument_id) {
            return Err(Rejection::JquantsInvalidInstrumentCode);
        }
        if let Some(bar) = &record.ohlc {
            if ![bar.open, bar.high, bar.low, bar.close]
                .iter()
                .all(|price| price.is_finite())
            {
                return Err(Rejection::JquantsInvalidPrice);
            }
            if bar.volume.is_some_and(|v| !v.is_finite() || v < 0.0) {
                return Err(Rejection::JquantsInvalidVolume);
            }
            if bar.turnover.is_some_and(|v| !v.is_finite() || v < 0.0) {
                return Err(Rejection::JquantsInvalidTurnover);
            }
        }
        if record
            .adjustment_factor
            .is_some_and(|f| !f.is_finite() || f <= 0.0)
        {
            return Err(Rejection::JquantsInvalidAdjustmentFactor);
        }
        if !keys.insert((record.instrument_id.as_str(), record.date)) {
            return Err(Rejection::JquantsInvalidResponse);
        }
    }
    if records.iter().all(|record| record.ohlc.is_none()) {
        return Err(Rejection::JquantsDailyNotAvailable);
    }
    Ok(())
}

/// What the Data Plane asks of the days of the USD/JPY rate of one answer, whoever read them: a
/// value is a positive finite number and a day is stated once.
fn check_usdjpy(rows: &[(Date, Option<f64>)]) -> std::result::Result<(), Rejection> {
    let mut seen = HashSet::with_capacity(rows.len());
    for (date, value) in rows {
        if value.is_some_and(|x| !(x.is_finite() && x > 0.0)) || !seen.insert(*date) {
            return Err(Rejection::BojInvalidResponse);
        }
    }
    Ok(())
}

impl<'a> Ingest<'a> {
    pub(crate) fn begin(plane: &'a DataPlane) -> Result<Ingest<'a>> {
        let write_lock = plane.lock_file("write.lock")?;
        write_lock.lock()?;
        let base = plane.open(false)?;
        trim_change_log(plane, base.manifest.change_log_len)?;
        let instruments = base.instrument_list();
        let instrument_index = instruments
            .iter()
            .enumerate()
            .map(|(i, id)| (id.clone(), i as u32))
            .collect();
        Ok(Ingest {
            plane,
            _write_lock: write_lock,
            base,
            instruments,
            instrument_index,
            daily_market: Vec::new(),
            daily_adjustment: Vec::new(),
            source_null_ohlc: Vec::new(),
            classification: Vec::new(),
            calendar: Vec::new(),
            fx_usdjpy: Vec::new(),
            fx_bar_m1: Vec::new(),
            fx_instrument: Vec::new(),
            crypto_bar_m1: Vec::new(),
            daily_valuation: Vec::new(),
            index_topix: Vec::new(),
            fins: Vec::new(),
            delisting_notices: Vec::new(),
            delisting_fetches: Vec::new(),
            supervision_events: Vec::new(),
            margin_interest: Vec::new(),
            short_ratio: Vec::new(),
            short_positions: Vec::new(),
            margin_alert: Vec::new(),
            index_bars: Vec::new(),
            declared: BTreeMap::new(),
        })
    }

    fn intern(&mut self, instrument_id: String) -> u32 {
        if let Some(&i) = self.instrument_index.get(&instrument_id) {
            return i;
        }
        let i = self.instruments.len() as u32;
        self.instruments.push(instrument_id.clone());
        self.instrument_index.insert(instrument_id, i);
        i
    }

    /// Stages one J-Quants `equities/bars/daily` response body: read ([`jquants::daily_bars`],
    /// which refuses an answer in the order its rows come, so that the code of a refusal is as it
    /// was), then staged as any source's rows are ([`Ingest::stage_daily`], which asks the same of
    /// them again, for the sources that read no answer of this form).
    pub fn add_daily_bars(&mut self, body: &[u8]) -> Result<()> {
        self.stage_daily(jquants::daily_bars(body)?)
    }

    /// Stages the daily bars of one answer that a source has read already: what a source says
    /// is read into [`DailyRecord`]s, and what the Data Plane does with them (the key, the
    /// null-priced rows, the factors, which session counts as priced) is this, the same for
    /// every source. Nothing is staged when the rows are refused.
    pub fn stage_daily(&mut self, records: Vec<DailyRecord>) -> Result<()> {
        check_daily(&records)?;
        for record in records {
            let key = (self.intern(record.instrument_id), record.date.0);
            let null_ohlc = record.ohlc.is_none().then_some(());
            self.daily_market.push((key, record.ohlc));
            self.source_null_ohlc.push((key, null_ohlc));
            self.daily_adjustment
                .push((key, Some(record.adjustment_factor)));
        }
        Ok(())
    }

    /// Stages one J-Quants `equities/master` response body.
    pub fn add_master(&mut self, body: &[u8]) -> Result<()> {
        for record in jquants::master(body)? {
            let key = (self.intern(record.instrument_id), record.effective_from.0);
            let row = ClassificationRow {
                code: record.code,
                name: record.name,
                sector33_code: record.sector33_code,
                sector33_name: record.sector33_name,
                market_code: record.market_code,
                product_category: record.product_category,
                scale_category: record.scale_category,
                margin_code: record.margin_code,
            };
            self.classification.push((key, Some(row)));
        }
        Ok(())
    }

    /// Stages one J-Quants `equities/valuation` response body (only `MktCap` is kept).
    pub fn add_valuation(&mut self, body: &[u8]) -> Result<()> {
        for record in jquants::valuation(body)? {
            let key = (self.intern(record.instrument_id), record.date.0);
            self.daily_valuation.push((key, Some(record.market_cap)));
        }
        Ok(())
    }

    /// Stages one J-Quants `indices/bars/daily/topix` response body.
    pub fn add_topix(&mut self, body: &[u8]) -> Result<()> {
        for (date, prices) in jquants::topix(body)? {
            self.index_topix.push((date.0, Some(prices)));
        }
        Ok(())
    }

    /// Stages one J-Quants `markets/margin-interest` response body (docs/spec/data.md
    /// §4.17) and returns how many rows it held. A row is keyed by the day it was published:
    /// `PubDate` where the source tells it, else the second session after its `Date` by the
    /// exchange's rule calendar.
    pub fn add_margin_interest(&mut self, body: &[u8]) -> Result<usize> {
        let records = jquants::margin_interest(body)?;
        let staged = records.len();
        for record in records {
            let published = record
                .published
                .unwrap_or_else(|| second_session_after(record.date));
            let key = (self.intern(record.instrument_id), published.0);
            let row = crate::relation::MarginRow {
                date: record.date.0,
                told: record.published.is_some(),
                issue_type: record.issue_type,
                numbers: record.numbers,
            };
            self.margin_interest.push((key, Some(row)));
        }
        Ok(staged)
    }

    /// Stages one J-Quants `markets/short-ratio` response body (docs/spec/data.md §4.17)
    /// and returns how many rows it held.
    pub fn add_short_ratio(&mut self, body: &[u8]) -> Result<usize> {
        let records = jquants::short_ratio(body)?;
        let staged = records.len();
        for (date, sector, values) in records {
            self.short_ratio.push(((date.0, sector), Some(values)));
        }
        Ok(staged)
    }

    /// Stages one J-Quants `markets/short-sale-report` response body (docs/spec/data.md
    /// §4.19) and returns how many rows it held. A report told again (the same instrument,
    /// day published, reporter and day of the position) is the same row; the last one read
    /// is kept.
    pub fn add_short_sale_report(&mut self, body: &[u8]) -> Result<usize> {
        let records = jquants::short_sale_report(body)?;
        let staged = records.len();
        for record in records {
            let key = (
                self.intern(record.instrument_id),
                record.published.0,
                record.reporter_key,
                record.calculated.0,
            );
            self.short_positions.push((key, Some(record.row)));
        }
        Ok(staged)
    }

    /// Stages one J-Quants `markets/margin-alert` response body (docs/spec/data.md §4.19)
    /// and returns how many rows it held.
    pub fn add_margin_alert(&mut self, body: &[u8]) -> Result<usize> {
        let records = jquants::margin_alert(body)?;
        let staged = records.len();
        for record in records {
            let key = (
                self.intern(record.instrument_id),
                record.published.0,
                record.date.0,
            );
            self.margin_alert.push((key, Some(record.row)));
        }
        Ok(staged)
    }

    /// Stages one J-Quants `indices/bars/daily` response body (docs/spec/data.md §4.19) and
    /// returns how many rows it held.
    pub fn add_index_bars(&mut self, body: &[u8]) -> Result<usize> {
        let records = jquants::index_bars(body)?;
        let staged = records.len();
        for (date, index, prices) in records {
            self.index_bars.push(((date.0, index), Some(prices)));
        }
        Ok(staged)
    }

    /// Stages one J-Quants `equities/investor-types` response body (docs/spec/data.md §4.26)
    /// into the declared relation [`crate::INVESTOR_TYPES_RELATION`]: rows received at
    /// `fetched_at` (UTC microseconds) on `today`. A row that says what the relation says of
    /// its section and week is left out. `SEALING_OFF` while the Data Plane's sealing is off
    /// (the relation holds the source's paid data).
    pub fn add_investor_types(
        &mut self,
        body: &[u8],
        fetched_at: i64,
        today: Date,
    ) -> Result<DeclaredStaged> {
        let records = jquants::investor_types(body)?;
        let declaration = crate::investor_types_declaration();
        let batch = self
            .base
            .declared(crate::INVESTOR_TYPES_RELATION)
            .and_then(|declared| {
                declared
                    .all()
                    .iter()
                    .flat_map(|chunk| (0..chunk.len()).map(move |i| chunk.batch(i)))
                    .max()
            })
            .map_or(1, |batch| batch + 1);
        let rows = crate::investor_types::rows(records, fetched_at, today, batch);
        self.add_declared(&declaration, rows)
    }

    /// Stages one response body of the timely disclosures' list (docs/spec/data.md §4.27) into
    /// the declared relation [`crate::DISCLOSURES_RELATION`]: rows received at `fetched_at`
    /// (UTC microseconds), read from when `intake` says. A disclosure that says what the
    /// relation already says of it is left out; the same number with other content (a
    /// revision, a deletion) is a row of its own. `SEALING_OFF` while the Data Plane's sealing
    /// is off (the relation holds the source's paid data). Nothing in the daily fetch calls
    /// this yet: the source needs a contract the owner has not decided.
    pub fn add_disclosures(
        &mut self,
        body: &[u8],
        fetched_at: i64,
        intake: crate::Intake,
    ) -> Result<DeclaredStaged> {
        let records = jquants::disclosures(body)?;
        let declaration = crate::disclosures_declaration();
        let batch = self
            .base
            .declared(crate::DISCLOSURES_RELATION)
            .and_then(|declared| {
                declared
                    .all()
                    .iter()
                    .flat_map(|chunk| (0..chunk.len()).map(move |i| chunk.batch(i)))
                    .max()
            })
            .map_or(1, |batch| batch + 1);
        let rows = crate::disclosures::rows(records, fetched_at, intake, batch);
        let staged = self
            .declared
            .get(crate::DISCLOSURES_RELATION)
            .map_or(&[][..], |(_, staged)| staged.as_slice());
        if crate::disclosures::key_collision(
            &rows,
            staged,
            self.base.declared(crate::DISCLOSURES_RELATION),
        ) {
            return Err(Rejection::DisclosureKeyCollision.into());
        }
        self.add_declared(&declaration, rows)
    }

    /// Stages one J-Quants `markets/calendar` response body requested for `from..=to`.
    pub fn add_calendar(&mut self, body: &[u8], from: Date, to: Date) -> Result<()> {
        for (date, division) in jquants::calendar(body, from, to)? {
            self.calendar.push((date.0, Some(division)));
        }
        Ok(())
    }

    /// Stages the `fins` rows of `sessions` (each with its previous session, in date order;
    /// `None`: none is known) from J-Quants `fins/summary` bodies, which must cover every day
    /// from the first session's previous session through the last session
    /// (docs/spec/data.md §4.10), and the `fins/earnings-date` bodies of the same days
    /// (`schedules`; none when the source does not serve them, §4.12). Each session's rows are built again from its disclosures
    /// and the rows in effect before it; a row the published view holds that day for an
    /// instrument without a disclosure taking effect then is removed. Disclosures of
    /// instruments the Data Plane does not know are not stored; their number is returned.
    pub fn add_fins(
        &mut self,
        summaries: &[&[u8]],
        schedules: &[&[u8]],
        sessions: &[(Date, Option<Date>)],
    ) -> Result<usize> {
        let mut disclosures = Vec::new();
        for body in summaries {
            disclosures.extend(jquants::fins_summary(body)?);
        }
        for body in schedules {
            disclosures.extend(jquants::earnings_dates(body)?);
        }
        fins::sort(&mut disclosures);
        let index = &self.instrument_index;
        let lookup = |id: &str| index.get(id).copied();
        let mut builder = fins::Builder::new(Some(&self.base));
        for (session, previous) in sessions {
            let rows = builder.session(session.0, previous.map(|d| d.0), &disclosures, &lookup);
            self.fins.extend(rows);
        }
        Ok(builder.ignored)
    }

    /// Stages the `fins` rows of every session whose days `answers` holds, built again as
    /// the daily fetch builds them ([`Ingest::add_fins`], docs/spec/data.md §4.10): a session
    /// is built when the answers hold every calendar day from its previous session through
    /// it, from its disclosures and the rows in effect before it (the rows built here for
    /// the earlier sessions, else the published ones). The other sessions' rows stay as
    /// they are published. A row equal to the published one changes nothing at the publish.
    pub fn rebuild_fins(&mut self, mut answers: FinsAnswers) -> FinsRebuild {
        fins::sort(&mut answers.disclosures);
        let mut sessions = Vec::new();
        for chunk in self
            .base
            .calendar(Date(i32::MIN + 1), Date(i32::MAX))
            .iter()
        {
            let columns = CalendarColumns::new(chunk);
            for (date, division) in columns.session_dates.iter().zip(columns.division) {
                if crate::observed::is_session(*division) {
                    sessions.push(*date);
                }
            }
        }
        sessions.sort_unstable();
        let mut report = FinsRebuild {
            sessions: 0,
            sessions_left: sessions.len().min(1),
            disclosures: answers.summaries,
            schedules: answers.schedules,
            rows: 0,
            removed: 0,
            ignored: 0,
        };
        let index = &self.instrument_index;
        let lookup = |id: &str| index.get(id).copied();
        let mut builder = fins::Builder::new(Some(&self.base));
        for pair in sessions.windows(2) {
            let (previous, session) = (pair[0], pair[1]);
            if !(previous..=session).all(|day| answers.days.contains(&day)) {
                report.sessions_left += 1;
                continue;
            }
            let rows = builder.session(session, Some(previous), &answers.disclosures, &lookup);
            report.sessions += 1;
            report.rows += rows.iter().filter(|(_, row)| row.is_some()).count();
            report.removed += rows.iter().filter(|(_, row)| row.is_none()).count();
            self.fins.extend(rows);
        }
        report.ignored = builder.ignored;
        report
    }

    /// Stages what a fetch of the JPX pages gives (docs/spec/data.md §4.11): a
    /// `delisting_fetches` row for `fetched`, and the `delisting_notices` rows of the pages that
    /// were fetched (`None`: not fetched or rejected). `next_session(day)` is the first session
    /// after `day`. Returns the number of page rows of an instrument the Data Plane does not know
    /// (not stored).
    pub fn add_delisting(
        &mut self,
        fetched: Date,
        list: Option<&[jpx::Delisted]>,
        history: Option<&[jpx::Supervision]>,
        next_session: &dyn Fn(Date) -> Date,
    ) -> Result<usize> {
        self.delisting_fetches.push((
            fetched.0,
            Some(DelistingFetch {
                list_rows: list.map(|rows| rows.len() as i32),
                history_rows: history.map(|rows| rows.len() as i32),
            }),
        ));
        self.stage_delisting(
            &delisting::Fetch {
                fetched,
                list,
                archive: false,
                lookup: &[],
                history,
            },
            next_session,
        )
    }

    /// Stages the delistings of a yearly page of 上場廃止銘柄一覧 (past ones: each is usable from
    /// its own day, its decision day unknown). No fetch is recorded.
    pub fn add_delisting_archive(
        &mut self,
        fetched: Date,
        rows: &[jpx::Delisted],
        next_session: &dyn Fn(Date) -> Date,
    ) -> Result<usize> {
        self.stage_delisting(
            &delisting::Fetch {
                fetched,
                list: Some(rows),
                archive: true,
                lookup: &[],
                history: None,
            },
            next_session,
        )
    }

    /// Stages the decisions of the yearly pages of 指定履歴 (past ones, docs/spec/data.md
    /// §4.11) together with the delistings of the yearly pages of 上場廃止銘柄一覧 `lists`.
    /// A decision takes its delisting day from `lists` or from `current` (the page of the
    /// current year, which only gives that day and is not stated again). No fetch is
    /// recorded. A decision whose key the Data Plane has is not stated again.
    pub fn add_delisting_history_archive(
        &mut self,
        fetched: Date,
        lists: &[jpx::Delisted],
        current: &[jpx::Delisted],
        history: &[jpx::Supervision],
        next_session: &dyn Fn(Date) -> Date,
    ) -> Result<usize> {
        self.stage_delisting(
            &delisting::Fetch {
                fetched,
                list: Some(lists),
                archive: true,
                lookup: current,
                history: Some(history),
            },
            next_session,
        )
    }

    fn stage_delisting(
        &mut self,
        fetch: &delisting::Fetch<'_>,
        next_session: &dyn Fn(Date) -> Date,
    ) -> Result<usize> {
        let mut known: HashSet<(u32, i32)> = HashSet::new();
        for batch in self.base.segments::<DelistingNotices>() {
            for ((i, _), row) in DelistingNotices::rows(batch.batch()) {
                known.extend(row.delisting_date.map(|d| (i, d)));
            }
        }
        for ((i, _), row) in &self.delisting_notices {
            if let Some(d) = row.as_ref().and_then(|r| r.delisting_date) {
                known.insert((*i, d));
            }
        }
        let index = &self.instrument_index;
        let instrument = |code: &str| index.get(&format!("JP_{code}")).copied();
        let (rows, ignored) = delisting::rows(fetch, next_session, &instrument, &known);
        self.delisting_notices
            .extend(rows.into_iter().map(|(key, row)| (key, Some(row))));
        // The supervision events of the same page (docs/spec/data.md §4.11): those the Data
        // Plane does not have yet.
        if let Some(history) = fetch.history {
            self.stage_supervision(history, fetch.archive, next_session);
        }
        Ok(ignored)
    }

    /// Stages the 監理銘柄 events of 指定履歴 rows that the Data Plane does not have yet
    /// (docs/spec/data.md §4.11), and returns how many. `archive`: the rows are from yearly
    /// pages. A row of an instrument the Data Plane does not know is left out.
    fn stage_supervision(
        &mut self,
        history: &[jpx::Supervision],
        archive: bool,
        next_session: &dyn Fn(Date) -> Date,
    ) -> usize {
        let mut have: HashSet<(u32, i32)> = HashSet::new();
        for batch in self.base.segments::<SupervisionEvents>() {
            have.extend(SupervisionEvents::keys(batch.batch()));
        }
        have.extend(self.supervision_events.iter().map(|(key, _)| *key));
        let index = &self.instrument_index;
        let instrument = |code: &str| index.get(&format!("JP_{code}")).copied();
        let events =
            delisting::supervision_rows(history, archive, next_session, &instrument, &have);
        let staged = events.len();
        self.supervision_events
            .extend(events.into_iter().map(|(key, row)| (key, Some(row))));
        staged
    }

    /// Stages the 監理銘柄 events of the yearly pages of 指定履歴 `history` (past ones), and
    /// nothing else (the maintenance `backfill-supervision-history`). No fetch is recorded.
    /// Returns the number of events staged; those the Data Plane has are not stated again.
    pub fn add_supervision_history(
        &mut self,
        history: &[jpx::Supervision],
        next_session: &dyn Fn(Date) -> Date,
    ) -> usize {
        self.stage_supervision(history, true, next_session)
    }

    /// Stages the days `from..=to` of one 日本銀行 `getDataCode` response body for the USD/JPY
    /// spot rate at 17:00 (`FXERD04`).
    pub fn add_boj_usdjpy(&mut self, body: &[u8], from: Date, to: Date) -> Result<()> {
        self.stage_usdjpy(boj::usdjpy(body, from, to)?)
    }

    /// Stages the days of the USD/JPY rate that a source has read already (`(day, JPY per USD)`;
    /// `None` for a day the source states without a value, a holiday): what a source says is read
    /// into rows ([`boj_usdjpy`](crate::boj_usdjpy) for the 日本銀行 answer), and what the Data
    /// Plane does with them is this, the same for every source: a value is a positive finite
    /// number, a day is stated once, and a day without a value is kept as a null. Nothing is
    /// staged when the rows are refused ([`Rejection::BojInvalidResponse`], the code that the
    /// reading of the answer refuses the same rows with).
    pub fn stage_usdjpy(&mut self, rows: Vec<(Date, Option<f64>)>) -> Result<()> {
        check_usdjpy(&rows)?;
        for (date, value) in rows {
            self.fx_usdjpy.push((date.0, Some(value)));
        }
        Ok(())
    }

    /// Stages 1-minute bars of the currency pair `pair` (a name of [`crate::FX_PAIRS`]) for
    /// `fx_bar_m1`. The whole call is rejected, and nothing of it staged, when the pair is not
    /// known (`FX_UNKNOWN_PAIR`) or a bar is not one the relation holds (`FX_INVALID_BAR`):
    /// an `open_time` off a minute's first instant or given twice, a price that is not a
    /// positive finite number, or a side whose high is below its low. A bar whose ASK is
    /// below its BID at the close is stored as stated and counted ([`FxBarsStaged::crossed`]).
    /// A minute already published with the same prices changes nothing; with other prices
    /// the row is replaced and the change log records it.
    pub fn add_fx_bars(&mut self, pair: &str, bars: &[FxBar]) -> Result<FxBarsStaged> {
        let pair = fx_pair_code(pair).ok_or(Rejection::FxUnknownPair)?;
        self.stage_fx_bars(pair, bars)
    }

    /// The pairs registered so far: the published ones and those staged in this ingest.
    fn registered_fx(&self) -> Vec<(u32, FxInstrument)> {
        let mut all = self.base.fx_instruments();
        all.extend(
            self.fx_instrument
                .iter()
                .filter_map(|((_, code), row)| row.as_ref().map(|row| (*code, row.clone()))),
        );
        all
    }

    /// Registers the pair `spec` a provider declared, and gives its code (旧Issue 2223,
    /// prototype). The code is the next of the registry from [`FX_FIRST_REGISTERED_CODE`], by
    /// the order of registering; the same (provider, key) always has the same code. The
    /// same declaration again changes nothing; a declaration of a known (provider, key)
    /// whose digits, tick, pip, currencies or synthetic mark differ is refused
    /// (`FX_INSTRUMENT_CONFLICT`), as is a spec whose parts are not whole
    /// (`FX_INSTRUMENT_INVALID`): the key (`A-Z 0-9 _`, 1 to 16), the provider (`a-z 0-9 -`),
    /// a tick that is a multiple of 10^-digits, a pip that is a multiple of the tick. A
    /// synthetic pair never takes the name of the table's real pairs.
    pub fn register_fx_instrument(&mut self, today: Date, spec: &FxInstrument) -> Result<u32> {
        let key_ok = !spec.key.is_empty()
            && spec.key.len() <= 16
            && spec
                .key
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
        let provider_ok = !spec.provider.is_empty()
            && spec
                .provider
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        let steps = (|| {
            let digits = i32::try_from(spec.price_digits).ok().filter(|d| *d <= 12)?;
            let unit = 10f64.powi(-digits);
            let tick: f64 = spec.tick.parse().ok().filter(|t: &f64| *t > 0.0)?;
            let pip: f64 = spec.pip.parse().ok().filter(|p: &f64| *p > 0.0)?;
            let whole = |value: f64, of: f64| ((value / of) - (value / of).round()).abs() < 1e-9;
            (whole(tick, unit) && whole(pip, tick)).then_some(())
        })();
        let table_name = fx_pair_code(&spec.key).is_some();
        if !(key_ok && provider_ok && steps.is_some() && !(spec.synthetic && table_name)) {
            return Err(Rejection::FxInstrumentInvalid.into());
        }
        let known = self.registered_fx();
        if let Some((code, held)) = known
            .iter()
            .find(|(_, row)| row.provider == spec.provider && row.key == spec.key)
        {
            return if held == spec {
                Ok(*code)
            } else {
                Err(Rejection::FxInstrumentConflict.into())
            };
        }
        // Past the registry's last code and past any code the published bars hold, so that
        // rows left of a pair whose registration is gone are never read as a new pair.
        let code = known
            .iter()
            .map(|(code, _)| *code + 1)
            .chain(self.base.fx_highest_code().map(|code| code + 1))
            .max()
            .unwrap_or(FX_FIRST_REGISTERED_CODE)
            .max(FX_FIRST_REGISTERED_CODE);
        self.fx_instrument
            .push(((today.0, code), Some(spec.clone())));
        Ok(code)
    }

    /// Registers every pair of one declaration, in the order of their (provider, key), whatever
    /// order the declaration lists them in: the same declaration on the same Data Plane gets
    /// the same codes, and a declaration is taken whole or not at all (one spec refused
    /// leaves nothing registered). The codes, in the order given.
    pub fn register_fx_instruments(
        &mut self,
        today: Date,
        specs: &[FxInstrument],
    ) -> Result<Vec<u32>> {
        let staged = self.fx_instrument.len();
        let mut order: Vec<usize> = (0..specs.len()).collect();
        order.sort_by(|a, b| {
            (&specs[*a].provider, &specs[*a].key).cmp(&(&specs[*b].provider, &specs[*b].key))
        });
        let mut codes = vec![0; specs.len()];
        for at in order {
            match self.register_fx_instrument(today, &specs[at]) {
                Ok(code) => codes[at] = code,
                Err(e) => {
                    self.fx_instrument.truncate(staged);
                    return Err(e);
                }
            }
        }
        Ok(codes)
    }

    /// [`Ingest::add_fx_bars`] of a registered pair, by its key (`key`, or `provider:key`).
    pub fn add_fx_bars_registered(&mut self, pair: &str, bars: &[FxBar]) -> Result<FxBarsStaged> {
        let known = self.registered_fx();
        let mut found = known
            .iter()
            .filter(|(_, row)| row.key == pair || format!("{}:{}", row.provider, row.key) == pair);
        let code = match (found.next(), found.next()) {
            (Some((code, _)), None) => *code,
            _ => return Err(Rejection::FxUnknownPair.into()),
        };
        self.stage_fx_bars(code, bars)
    }

    fn stage_fx_bars(&mut self, pair: u32, bars: &[FxBar]) -> Result<FxBarsStaged> {
        let mut seen = HashSet::with_capacity(bars.len());
        let mut crossed = 0;
        for bar in bars {
            let sides = [bar.bid, bar.ask];
            let priced = sides.iter().flatten().all(|p| p.is_finite() && *p > 0.0);
            let ordered = sides.iter().all(|[_, high, low, _]| high >= low);
            let on_minute = bar.open_time.rem_euclid(FX_MINUTE_MICROS) == 0;
            if !(priced && ordered && on_minute && seen.insert(bar.open_time)) {
                return Err(Rejection::FxInvalidBar.into());
            }
            crossed += usize::from(bar.ask[3] < bar.bid[3]);
        }
        self.fx_bar_m1.extend(bars.iter().map(|bar| {
            let [b, a] = [bar.bid, bar.ask];
            let row = [b[0], b[1], b[2], b[3], a[0], a[1], a[2], a[3]];
            ((pair, bar.open_time), Some(row))
        }));
        Ok(FxBarsStaged {
            rows: bars.len(),
            crossed,
        })
    }

    /// Stages 1-minute bars of the crypto asset `symbol` (a name of
    /// [`crate::CRYPTO_SYMBOLS`]) for `crypto_bar_m1`. The whole call is rejected, and nothing
    /// of it staged, when the symbol is not known (`CRYPTO_UNKNOWN_SYMBOL`) or a bar is not
    /// one the relation holds (`CRYPTO_INVALID_BAR`): an `open_time` off a minute's first
    /// instant or given twice, a price that is not a positive finite number, a high below
    /// the low, the open or the close outside them, or a volume that is not a finite number
    /// of zero or more. A bar of a minute nothing traded in is stored as stated and counted
    /// ([`CryptoBarsStaged::untraded`]). A minute already published with the same values
    /// changes nothing; with other values the row is replaced and the change log records it.
    pub fn add_crypto_bars(
        &mut self,
        symbol: &str,
        bars: &[CryptoBar],
    ) -> Result<CryptoBarsStaged> {
        let symbol = crypto_symbol_code(symbol).ok_or(Rejection::CryptoUnknownSymbol)?;
        let mut seen = HashSet::with_capacity(bars.len());
        let mut untraded = 0;
        for bar in bars {
            let [open, high, low, close] = bar.prices;
            let priced = bar.prices.iter().all(|p| p.is_finite() && *p > 0.0);
            let ordered = [open, close].iter().all(|p| low <= *p && *p <= high);
            let traded = bar.volume.is_finite() && bar.volume >= 0.0;
            let on_minute = bar.open_time.rem_euclid(FX_MINUTE_MICROS) == 0;
            if !(priced && ordered && traded && on_minute && seen.insert(bar.open_time)) {
                return Err(Rejection::CryptoInvalidBar.into());
            }
            untraded += usize::from(bar.volume == 0.0);
        }
        self.crypto_bar_m1.extend(bars.iter().map(|bar| {
            let [open, high, low, close] = bar.prices;
            let row = [open, high, low, close, bar.volume];
            ((symbol, bar.open_time), Some(row))
        }));
        Ok(CryptoBarsStaged {
            rows: bars.len(),
            untraded,
        })
    }

    /// Publishes the staged rows as one new view. Rows equal to the published ones change
    /// nothing; when nothing changes no view is published. A failure leaves the published
    /// view as it was.
    /// Stages rows of a relation a provider declared (docs/spec/data.md §4.23). Rows are only
    /// added: a row whose values are those of the latest row of its entity and period (in
    /// the published view, or staged before it) is left out, and the count tells how many
    /// were. The declaration may add fields at the end of the stored one; any other change
    /// is refused with `DECLARED_SCHEMA_CHANGED` (it takes a new schema version, which is
    /// another relation). A declaration that asks for sealed files is refused with
    /// `SEALING_OFF` while the Data Plane's sealing is off. When this fails nothing of the
    /// call is staged.
    ///
    /// Memory is in proportion to the rows of the call and of the months they fall in: the
    /// caller gives a backfill in pages, a publish each.
    pub fn add_declared(
        &mut self,
        declaration: &Declaration,
        rows: Vec<DeclaredRow>,
    ) -> Result<DeclaredStaged> {
        let name = declaration.relation();
        if declaration.sealed && crate::sealed::plane_key(self.plane.dir())?.is_none() {
            return Err(Rejection::DeclaredSealingOff.into());
        }
        let mut all = match self.declared.get(&name) {
            Some((earlier, _)) if earlier != declaration => {
                return Err(Rejection::DeclaredSchemaChanged.into());
            }
            Some((_, staged)) => staged.clone(),
            None => Vec::new(),
        };
        let (earlier, given) = (all.len(), rows.len());
        all.extend(rows);
        let (added, _) = crate::declared::stage(declaration, self.base.declared(&name), all)?;
        let staged = DeclaredStaged {
            added: added.len() - earlier,
            same: given - (added.len() - earlier),
        };
        self.declared.insert(name, (declaration.clone(), added));
        Ok(staged)
    }

    pub fn publish(mut self) -> Result<Publication> {
        let mut publish = Publish {
            plane: self.plane,
            view: self.base.manifest.view + 1,
            instruments: &self.instruments,
            log: String::new(),
            sequence: 0,
            earliest_change: None,
            key: crate::sealed::plane_key(self.plane.dir())?,
        };
        let mut manifest = self.base.manifest.clone();
        manifest.view = publish.view;
        let mut changed = false;
        let base = &self.base;
        let segments = &mut manifest.relations;
        changed |=
            publish.merge::<DailyMarket>(base, mem::take(&mut self.daily_market), segments)?;
        changed |= publish.merge::<DailyAdjustment>(
            base,
            mem::take(&mut self.daily_adjustment),
            segments,
        )?;
        changed |= publish.merge::<SourceNullOhlc>(
            base,
            mem::take(&mut self.source_null_ohlc),
            segments,
        )?;
        changed |=
            publish.merge::<Classification>(base, mem::take(&mut self.classification), segments)?;
        changed |= publish.merge::<Calendar>(base, mem::take(&mut self.calendar), segments)?;
        changed |= publish.merge::<FxUsdjpy>(base, mem::take(&mut self.fx_usdjpy), segments)?;
        let fx_changed =
            publish.merge::<FxBarM1>(base, mem::take(&mut self.fx_bar_m1), segments)?;
        changed |= fx_changed;
        changed |= publish.merge::<FxInstrumentRegistry>(
            base,
            mem::take(&mut self.fx_instrument),
            segments,
        )?;
        changed |=
            publish.merge::<CryptoBarM1>(base, mem::take(&mut self.crypto_bar_m1), segments)?;
        changed |= publish.merge::<DailyValuation>(
            base,
            mem::take(&mut self.daily_valuation),
            segments,
        )?;
        changed |= publish.merge::<IndexTopix>(base, mem::take(&mut self.index_topix), segments)?;
        changed |= publish.merge::<Fins>(base, mem::take(&mut self.fins), segments)?;
        changed |= publish.merge::<DelistingNotices>(
            base,
            mem::take(&mut self.delisting_notices),
            segments,
        )?;
        changed |= publish.merge::<DelistingFetches>(
            base,
            mem::take(&mut self.delisting_fetches),
            segments,
        )?;
        changed |= publish.merge::<SupervisionEvents>(
            base,
            mem::take(&mut self.supervision_events),
            segments,
        )?;
        changed |= publish.merge::<MarginInterest>(
            base,
            mem::take(&mut self.margin_interest),
            segments,
        )?;
        changed |= publish.merge::<ShortRatio>(base, mem::take(&mut self.short_ratio), segments)?;
        changed |= publish.merge::<ShortPositions>(
            base,
            mem::take(&mut self.short_positions),
            segments,
        )?;
        changed |=
            publish.merge::<MarginAlert>(base, mem::take(&mut self.margin_alert), segments)?;
        changed |= publish.merge::<IndexBars>(base, mem::take(&mut self.index_bars), segments)?;
        for (name, (declaration, rows)) in mem::take(&mut self.declared) {
            changed |= publish.merge_declared(base, &name, &declaration, rows, segments)?;
        }
        if !changed {
            return Ok(Publication::Unchanged);
        }
        // A change on or before the base's last market day rewrites a day that was already
        // published (state is derived only through that day).
        let base_last = self.base.daily_market_coverage().map(|c| c.last.0);
        let rewritten_from = publish
            .earliest_change
            .filter(|day| base_last.is_some_and(|last| *day <= last))
            .map(Date);
        manifest.record_publish(rewritten_from);
        let published_instruments = manifest.instruments.as_ref().map_or(0, |f| f.rows);
        if self.instruments.len() > published_instruments {
            let file = publish.file_name("instruments");
            publish.write_batch(&file, &instruments_batch(&self.instruments)?)?;
            manifest.instruments = Some(SegmentFile {
                file,
                rows: self.instruments.len(),
            });
        }
        // The bars of the longer frames made ahead follow the 1-minute segments written now
        // (docs/spec/data.md §4.13): derived, so nothing of the publish waits on them.
        let fx_frames = fx_changed.then(|| {
            (
                manifest.lineage.clone(),
                manifest
                    .relations
                    .get(FxBarM1::NAME)
                    .cloned()
                    .unwrap_or_default(),
            )
        });
        commit(self.plane, &mut publish, manifest, true)?;
        if let (Some((lineage, metas)), Some(root)) = (fx_frames, self.plane.dir().parent()) {
            crate::fx_frames::bring_up(
                &root.join(crate::store::DERIVED_DIR),
                lineage.as_deref(),
                &self.plane.dir().join("files"),
                &metas,
            );
        }
        Ok(Publication::Published {
            view: publish.view,
            rewritten_from,
        })
    }

    /// Publishes the current view again with every month-bucketed relation laid out as one
    /// segment per calendar month: segments that span months (written before month buckets)
    /// are split, and several segments of one month are joined. Values, the change log and
    /// the instrument dictionary do not change. The replaced files and the previous view's
    /// manifest are not deleted here; the next ingest's publish removes them as it removes
    /// any file the current view no longer references.
    pub fn relayout(self) -> Result<Publication> {
        let mut publish = Publish {
            plane: self.plane,
            view: self.base.manifest.view + 1,
            instruments: &self.instruments,
            log: String::new(),
            sequence: 0,
            earliest_change: None,
            key: crate::sealed::plane_key(self.plane.dir())?,
        };
        let mut manifest = self.base.manifest.clone();
        manifest.view = publish.view;
        manifest.record_publish(None);
        let base = &self.base;
        let segments = &mut manifest.relations;
        let mut changed = false;
        changed |= publish.relayout::<DailyMarket>(base, segments)?;
        changed |= publish.relayout::<DailyAdjustment>(base, segments)?;
        changed |= publish.relayout::<SourceNullOhlc>(base, segments)?;
        changed |= publish.relayout::<Classification>(base, segments)?;
        changed |= publish.relayout::<DailyValuation>(base, segments)?;
        changed |= publish.relayout::<Fins>(base, segments)?;
        if !changed {
            return Ok(Publication::Unchanged);
        }
        commit(self.plane, &mut publish, manifest, false)?;
        Ok(Publication::Published {
            view: publish.view,
            rewritten_from: None,
        })
    }
}

impl Ingest<'_> {
    /// Publishes the current view again with the paid relations' segments sealed (`on`) or
    /// plain: every segment that is not yet so is written again, the rows unchanged, and no
    /// day counts as rewritten. `Unchanged` when all already are, and before the first publish
    /// (which then writes them so). Turning
    /// it on makes the Data Plane's key when it has none; turning it off forgets which key it
    /// was (the key itself stays in the key store).
    pub fn seal(self, on: bool) -> Result<Publication> {
        let dir = self.plane.dir();
        let key = if on {
            Some(crate::sealed::plane_key_or_new(dir)?.ok_or(Error::KeyMissing)?)
        } else {
            None
        };
        // Nothing published yet: only what the first publish writes is decided.
        if self.base.manifest.view == 0 {
            if !on {
                crate::sealed::forget(dir)?;
            }
            return Ok(Publication::Unchanged);
        }
        let mut publish = Publish {
            plane: self.plane,
            view: self.base.manifest.view + 1,
            instruments: &self.instruments,
            log: String::new(),
            sequence: 0,
            earliest_change: None,
            key,
        };
        let mut manifest = self.base.manifest.clone();
        manifest.view = publish.view;
        manifest.record_publish(None);
        let base = &self.base;
        let segments = &mut manifest.relations;
        let mut changed = false;
        changed |= publish.reseal::<DailyMarket>(base, segments, on)?;
        changed |= publish.reseal::<DailyAdjustment>(base, segments, on)?;
        changed |= publish.reseal::<Classification>(base, segments, on)?;
        changed |= publish.reseal::<DailyValuation>(base, segments, on)?;
        changed |= publish.reseal::<Fins>(base, segments, on)?;
        changed |= publish.reseal::<MarginInterest>(base, segments, on)?;
        changed |= publish.reseal::<ShortRatio>(base, segments, on)?;
        changed |= publish.reseal::<ShortPositions>(base, segments, on)?;
        changed |= publish.reseal::<MarginAlert>(base, segments, on)?;
        changed |= publish.reseal::<IndexBars>(base, segments, on)?;
        changed |= publish.reseal_declared(base, segments, on)?;
        let format = if on { SEALED_FORMAT } else { FORMAT };
        if !changed && self.base.manifest.format == format {
            return Ok(Publication::Unchanged);
        }
        commit(self.plane, &mut publish, manifest, false)?;
        if !on {
            crate::sealed::forget(dir)?;
        }
        Ok(Publication::Published {
            view: publish.view,
            rewritten_from: None,
        })
    }
}

/// The second trading day after `date` by the exchange's rule calendar (weekdays, where the
/// rules do not reach): the day the week's margin balance is published.
fn second_session_after(date: Date) -> Date {
    let mut day = date;
    let mut sessions = 0;
    while sessions < 2 {
        day = day.next();
        let weekday = (day.0 + 3).rem_euclid(7) < 5;
        sessions += i32::from(crate::jp_calendar::is_session(day).unwrap_or(weekday));
    }
    day
}

/// Appends the publish's change-log entries, writes the manifest and makes it current;
/// with `collect_garbage`, then removes what the new view does not reference.
fn commit(
    plane: &DataPlane,
    publish: &mut Publish<'_>,
    mut manifest: Manifest,
    collect_garbage: bool,
) -> Result<()> {
    let dir = plane.dir();
    fs::create_dir_all(dir.join("files"))?;
    manifest.format = if publish.key.is_some() {
        SEALED_FORMAT
    } else {
        FORMAT
    };
    // The observation index of the new view's `daily_market` and calendar.
    let view = View::load(
        &dir.join("files"),
        Manifest {
            observations: None,
            ..manifest.clone()
        },
    )?;
    manifest.observations = match crate::observed::build(
        view.segments::<DailyMarket>(),
        view.segments::<DailyValuation>(),
        view.segments::<Calendar>(),
        view.instrument_ids().count(),
    )? {
        Some(batch) => {
            let file = publish.file_name("observations");
            publish.write_batch(&file, &batch)?;
            Some(SegmentFile {
                file,
                rows: batch.num_rows(),
            })
        }
        None => None,
    };
    manifest.observation_caps = manifest.observations.is_some();
    drop(view);
    sync_dir(&dir.join("files"))?;
    manifest.change_log_len = publish.append_log()?;
    let views = dir.join("views");
    fs::create_dir_all(&views)?;
    let manifest_json =
        serde_json::to_vec_pretty(&manifest).map_err(|error| Error::Corrupt(error.to_string()))?;
    write_atomically(
        &views.join(format!("{}.json", manifest.view)),
        &manifest_json,
    )?;
    write_atomically(
        &dir.join("CURRENT"),
        format!("{}\n", manifest.view).as_bytes(),
    )?;
    if collect_garbage {
        self::collect_garbage(plane, &manifest)?;
    }
    Ok(())
}

/// Removes files and manifests that neither the published view nor an older view that
/// is still open references. Readers that are still opening a view hold `read.lock`
/// shared, so this waits for them; an open view holds its `readers/<n>.lock` shared, so
/// its manifest and files are kept (a later collection removes them).
fn collect_garbage(plane: &DataPlane, manifest: &Manifest) -> Result<()> {
    let lock = plane.lock_file("read.lock")?;
    lock.lock()?;
    let dir = plane.dir();
    let readers = dir.join("readers");
    let current = format!("{}.json", manifest.view);
    let mut kept: Vec<Manifest> = Vec::new();
    for entry in fs::read_dir(dir.join("views"))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == current {
            continue;
        }
        let reader = name
            .strip_suffix(".json")
            .map(|number| readers.join(format!("{number}.lock")));
        let open = match &reader {
            Some(path) if path.exists() => {
                let file = File::options().write(true).open(path)?;
                match file.try_lock() {
                    Ok(()) => {
                        fs::remove_file(path)?;
                        false
                    }
                    Err(fs::TryLockError::WouldBlock) => true,
                    Err(fs::TryLockError::Error(error)) => return Err(error.into()),
                }
            }
            _ => false,
        };
        if open {
            let old: Manifest = serde_json::from_slice(&fs::read(entry.path())?)
                .map_err(|error| Error::Corrupt(format!("manifest {name}: {error}")))?;
            kept.push(old);
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    let mut referenced: HashSet<&str> = HashSet::new();
    for kept in std::iter::once(manifest).chain(&kept) {
        referenced.extend(kept.relations.values().flatten().map(|m| m.file.as_str()));
        if let Some(instruments) = &kept.instruments {
            referenced.insert(&instruments.file);
        }
        if let Some(index) = &kept.observations {
            referenced.insert(&index.file);
        }
    }
    for entry in fs::read_dir(dir.join("files"))? {
        let entry = entry?;
        if !referenced.contains(entry.file_name().to_string_lossy().as_ref()) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Drops change-log entries of a publish that did not reach CURRENT (`committed` is the
/// current view's length).
fn trim_change_log(plane: &DataPlane, committed: u64) -> Result<()> {
    let log_path = plane.change_log_path();
    if let Ok(metadata) = fs::metadata(&log_path) {
        if metadata.len() < committed {
            return Err(Error::Corrupt(
                "change log is shorter than committed".into(),
            ));
        }
        if metadata.len() > committed {
            let log = File::options().write(true).open(&log_path)?;
            log.set_len(committed)?;
            log.sync_all()?;
        }
    }
    Ok(())
}

/// The J-Quants `fins/summary` and `fins/earnings-date` answers of calendar days, read as
/// they are received, for [`Ingest::rebuild_fins`]. Only what the `fins` rows are built
/// from is kept of an answer.
#[derive(Default)]
pub struct FinsAnswers {
    disclosures: Vec<jquants::Disclosure>,
    days: BTreeSet<i32>,
    summaries: usize,
    schedules: usize,
}

impl FinsAnswers {
    pub fn new() -> Self {
        FinsAnswers::default()
    }

    /// Reads the two answers of `day`. Nothing is added when either is rejected.
    pub fn add(&mut self, day: Date, summary: &[u8], schedule: &[u8]) -> Result<()> {
        let summaries = jquants::fins_summary(summary)?;
        let schedules = jquants::earnings_dates(schedule)?;
        self.summaries += summaries.len();
        self.schedules += schedules.len();
        self.disclosures.extend(summaries);
        self.disclosures.extend(schedules);
        self.days.insert(day.0);
        Ok(())
    }

    /// The days answered so far.
    pub fn days(&self) -> usize {
        self.days.len()
    }
}

/// What [`Ingest::rebuild_fins`] staged.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct FinsRebuild {
    /// The sessions built again, and those left as published (the first session of the
    /// calendar, and each session with a day from its previous session on not answered).
    pub sessions: usize,
    pub sessions_left: usize,
    /// The disclosures and the announced dates of results the answers held.
    pub disclosures: usize,
    pub schedules: usize,
    /// The rows staged, and the published rows staged for removal (a session that no
    /// disclosure takes effect at any more).
    pub rows: usize,
    pub removed: usize,
    /// Disclosures of instruments the Data Plane does not know; they are not stored.
    pub ignored: usize,
}

/// The first format whose `fins` is complete: [`upgrade`] asks the sources only for a view
/// of an earlier format.
pub(crate) const FINS_COMPLETE_FORMAT: u32 = 6;

/// What [`DataPlane::upgrade`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Upgrade {
    /// There is no view, or it already has the current format.
    Unchanged,
    Upgraded {
        view: u64,
        /// Format 2 to 3; `None` when the view was of format 3.
        margin: Option<MarginUpgrade>,
        /// Format 3 to 4 (`fins`), 4 to 5 (its columns of the financial position and
        /// dividends) and 5 to 6: the relation is built again from all the answers. `None`
        /// when the view was of format 6 or later: nothing was asked (its `fins` files are
        /// written again with the cash flow and statement columns unknown).
        fins: Option<FinsUpgrade>,
    },
}

/// Format 2 to 3 of [`DataPlane::upgrade`]: `classification.margin_code`.
#[derive(Debug, PartialEq, Eq)]
pub struct MarginUpgrade {
    /// The days of `classification`: one `equities/master` answer each.
    pub days: usize,
    /// Of `days`, those the source no longer serves (before the subscription's window);
    /// their rows stay NULL.
    pub unanswered: usize,
    /// The `classification` rows, and how many of them the answers gave a `margin_code`
    /// (the others stay NULL).
    pub rows: usize,
    pub with_margin: usize,
    /// Rows of the answers that `classification` does not hold; they are not added.
    pub ignored: usize,
}

/// Format 3 to 4 and 4 to 5 of [`DataPlane::upgrade`]: the `fins` relation.
#[derive(Debug, PartialEq, Eq)]
pub struct FinsUpgrade {
    /// The calendar days through the last session of `calendar`: one `fins/summary` answer
    /// each.
    pub days: usize,
    /// Of `days`, those the source does not serve; they hold no disclosure.
    pub unanswered: usize,
    /// The disclosures answered, and the `fins` rows built from them.
    pub disclosures: usize,
    /// The `fins/earnings-date` rows answered (one per announced date of a quarter), and the
    /// days the source does not serve them (they hold none).
    pub schedules: usize,
    pub schedules_unanswered: usize,
    pub rows: usize,
    /// Disclosures of instruments the Data Plane does not know; they are not stored.
    pub ignored: usize,
    /// Rows of a view of format 4 kept as they are, because the source no longer serves the
    /// days they come from (counted in `rows`).
    pub kept: usize,
}

/// [`DataPlane::upgrade`]: format 2 to 3 adds `classification.margin_code`
/// ([`upgrade_margin`]), and 3 to 4 adds `fins` and 4 to 5 and 5 to 6 build it again with the
/// columns of the financial position and dividends and the dates of the results
/// ([`upgrade_fins`]); a view of format 2 to 5 goes through all in one publish. Every other
/// file, the change log and the instrument dictionary stay as they are. No value that a view
/// of an earlier format held changes, so the publish rewrites no day (stored state stays
/// valid). Nothing is published until every segment is written; a failure leaves the view as
/// it was. `master` and `summary` answer `None` for a day the source does not serve.
///
/// Format 6 to 7 adds the relation `fx_bar_m1`, which a view of format 6 has no row of:
/// nothing is asked of a source and no relation file is written again; the new view lists
/// the same files under the new format. The view of format 6 and its files are kept until
/// the next publish, so until then writing its number back to `CURRENT` restores it
/// (docs/spec/data.md §3).
///
/// Format 7 to 9 (and its sealed layout, 8 to 10) adds the relations `margin_interest` and
/// `short_ratio` the same way: nothing is asked, no file is written again, and the view
/// before is kept until the next publish (user permission 2026-12-06).
///
/// Format 9 to 11 (and its sealed layout, 10 to 12) adds `fins.cfo`, `cfi`, `cff` and
/// `cash_eq` (user permission 2026-12-13): a view of format 6 to 10 has its `fins` segments
/// written again with those columns unknown ([`widen_fins`]), nothing is asked, and the view
/// before and its files are kept until the next publish. `quantsdig refetch-fins` then fills
/// the columns from the source (docs/spec/data.md §4.10).
///
/// Format 11 to 13 (and its sealed layout, 12 to 14) adds `fins.accounting_standard`,
/// `consolidated`, `restated` and `statement_no` the same way (user permission 2026-12-22,
/// "おすすめで"): the `fins` segments are written again with those columns unknown, nothing is
/// asked, and `quantsdig refetch-fins` fills them.
pub(crate) fn upgrade<E: From<Error>>(
    plane: &DataPlane,
    master: impl FnMut(Date) -> std::result::Result<Option<Vec<u8>>, E>,
    summary: impl FnMut(Date) -> std::result::Result<Option<Vec<u8>>, E>,
    earnings: impl FnMut(Date) -> std::result::Result<Option<Vec<u8>>, E>,
) -> std::result::Result<Upgrade, E> {
    let write_lock = plane.lock_file("write.lock")?;
    write_lock.lock().map_err(Error::from)?;
    let Some(mut manifest) = plane.current_manifest()? else {
        return Ok(Upgrade::Unchanged);
    };
    if manifest.format == FORMAT || manifest.format == SEALED_FORMAT {
        return Ok(Upgrade::Unchanged);
    }
    if !(OLDEST_UPGRADABLE_FORMAT..FORMAT).contains(&manifest.format) {
        return Err(Error::Outdated.into());
    }
    trim_change_log(plane, manifest.change_log_len)?;
    let files = plane.dir().join("files");
    let instruments: Vec<String> = match &manifest.instruments {
        Some(file) => map_batch(&files.join(&file.file), &instruments_schema())?
            .column(0)
            .as_string::<i32>()
            .iter()
            .map(|id| id.unwrap_or_default().to_owned())
            .collect(),
        None => Vec::new(),
    };
    let index: HashMap<&str, u32> = (0..)
        .zip(&instruments)
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let mut publish = Publish {
        plane,
        view: manifest.view + 1,
        instruments: &instruments,
        log: String::new(),
        sequence: 0,
        earliest_change: None,
        key: crate::sealed::plane_key(plane.dir())?,
    };
    let margin = if manifest.format < 3 {
        Some(upgrade_margin(&mut publish, &mut manifest, &index, master)?)
    } else {
        None
    };
    let relations_rewritten = manifest.format < FINS_COMPLETE_FORMAT;
    let fins = if relations_rewritten {
        Some(upgrade_fins(
            &mut publish,
            &mut manifest,
            &index,
            summary,
            earnings,
        )?)
    } else {
        widen_fins(&mut publish, &mut manifest)?;
        None
    };
    manifest.view = publish.view;
    manifest.format = FORMAT;
    manifest.record_publish(None);
    commit(plane, &mut publish, manifest, relations_rewritten)?;
    Ok(Upgrade::Upgraded {
        view: publish.view,
        margin,
        fins,
    })
}

/// Format 6 to 12: each `fins` segment is written again in the layout of [`FORMAT`], its rows
/// and their order as they are and the columns it lacks (the cash flows of format 6 to 10, the
/// statement's own columns of every format before 13) unknown.
fn widen_fins(publish: &mut Publish<'_>, manifest: &mut Manifest) -> Result<()> {
    let Some(metas) = manifest.relations.get(Fins::NAME) else {
        return Ok(());
    };
    let files = publish.plane.dir().join("files");
    let mut segments = Vec::with_capacity(metas.len());
    for meta in metas {
        let batch = map_batch(
            &files.join(&meta.file),
            &Fins::legacy_schema(manifest.format),
        )?;
        let rows = Fins::legacy_rows(&batch, manifest.format);
        segments.push(publish.write_segment::<Fins>(&Fins::to_batch(&rows)?)?);
    }
    manifest.relations.insert(Fins::NAME.to_owned(), segments);
    Ok(())
}

/// Format 2 to 3: each `classification` segment (a month) is written again with
/// `margin_code` filled from the `equities/master` answers of its days, keyed by instrument
/// and `effective_from`. `master` answers `None` for a day the source no longer serves: its
/// rows stay NULL.
fn upgrade_margin<E: From<Error>>(
    publish: &mut Publish<'_>,
    manifest: &mut Manifest,
    index: &HashMap<&str, u32>,
    mut master: impl FnMut(Date) -> std::result::Result<Option<Vec<u8>>, E>,
) -> std::result::Result<MarginUpgrade, E> {
    let files = publish.plane.dir().join("files");
    let (mut days, mut unanswered, mut rows, mut with_margin, mut ignored) = (0, 0, 0, 0, 0);
    let metas = manifest
        .relations
        .get(Classification::NAME)
        .cloned()
        .unwrap_or_default();
    let mut upgraded = Vec::with_capacity(metas.len());
    for meta in &metas {
        let before = map_batch(
            &files.join(&meta.file),
            &Classification::schema_before_margin(),
        )?;
        if before.num_rows() != meta.rows {
            return Err(Error::Corrupt(format!("{} row count", meta.file)).into());
        }
        let keys = Classification::segment_keys(&before);
        let dates: BTreeSet<i32> = keys.iter().map(|(_, date)| *date).collect();
        let mut margins: HashMap<(u32, i32), Option<String>> = HashMap::new();
        for date in dates {
            days += 1;
            let Some(body) = master(Date(date))? else {
                unanswered += 1;
                continue;
            };
            for record in jquants::master(&body).map_err(Error::from)? {
                match index.get(record.instrument_id.as_str()) {
                    Some(&i) => {
                        margins.insert((i, record.effective_from.0), record.margin_code);
                    }
                    None => ignored += 1,
                }
            }
        }
        let mut matched = 0;
        let segment = Classification::with_margin(&before, |key| {
            let code = margins.get(&key)?;
            matched += 1;
            with_margin += usize::from(code.is_some());
            code.clone()
        })?;
        rows += keys.len();
        ignored += margins.len() - matched;
        drop(before);
        upgraded.push(publish.write_segment::<Classification>(&segment)?);
    }
    if !upgraded.is_empty() {
        manifest
            .relations
            .insert(Classification::NAME.to_owned(), upgraded);
    }
    Ok(MarginUpgrade {
        days,
        unanswered,
        rows,
        with_margin,
        ignored,
    })
}

/// Format 3 to 4 and 4 to 5: the `fins` rows of every session of `calendar`, built as the daily fetch
/// builds them ([`Ingest::add_fins`]) from the `fins/summary` answer of every calendar day
/// from the first day of `calendar` through its last session, and written one segment per
/// month. `summary` answers `None` for a day the source does not serve.
fn upgrade_fins<E: From<Error>>(
    publish: &mut Publish<'_>,
    manifest: &mut Manifest,
    index: &HashMap<&str, u32>,
    mut summary: impl FnMut(Date) -> std::result::Result<Option<Vec<u8>>, E>,
    mut earnings: impl FnMut(Date) -> std::result::Result<Option<Vec<u8>>, E>,
) -> std::result::Result<FinsUpgrade, E> {
    let files = publish.plane.dir().join("files");
    let mut calendar: Vec<(i32, u8)> = Vec::new();
    for meta in manifest.relations.get(Calendar::NAME).into_iter().flatten() {
        calendar.extend(Calendar::rows(&map_batch(
            &files.join(&meta.file),
            &Calendar::schema(),
        )?));
    }
    calendar.sort_unstable();
    let sessions: Vec<i32> = calendar
        .iter()
        .filter(|(_, division)| crate::observed::is_session(*division))
        .map(|(date, _)| *date)
        .collect();
    let mut report = FinsUpgrade {
        days: 0,
        unanswered: 0,
        disclosures: 0,
        schedules: 0,
        schedules_unanswered: 0,
        rows: 0,
        ignored: 0,
        kept: 0,
    };
    let (Some(&(first, _)), Some(&last)) = (calendar.first(), sessions.last()) else {
        return Ok(report);
    };
    let mut disclosures = Vec::new();
    let mut served_from = None;
    for day in first..=last {
        report.days += 1;
        let Some(body) = summary(Date(day))? else {
            report.unanswered += 1;
            continue;
        };
        served_from.get_or_insert(day);
        disclosures.extend(jquants::fins_summary(&body).map_err(Error::from)?);
    }
    report.disclosures = disclosures.len();
    // The announced dates of the quarters' results, published on each of the same days.
    for day in first..=last {
        let Some(body) = earnings(Date(day))? else {
            report.schedules_unanswered += 1;
            continue;
        };
        let schedules = jquants::earnings_dates(&body).map_err(Error::from)?;
        report.schedules += schedules.len();
        disclosures.extend(schedules);
    }
    fins::sort(&mut disclosures);
    let lookup = |id: &str| index.get(id).copied();
    let mut builder = fins::Builder::new(None);
    let mut months: BTreeMap<i32, Rows<Fins>> = BTreeMap::new();
    // A view of format 4 or 5 already holds `fins` rows. The days before the source's first served
    // day cannot be asked again (the subscription's window moves forward every day), so the
    // rows through the first session on or after that day, which hold what those days'
    // disclosures told, are kept as they are (the columns of the later formats unknown); the later
    // sessions are built from the answers, starting from the kept rows. Without a served
    // day all the rows are kept.
    let mut kept_through = None;
    if manifest.format >= 4 && served_from != Some(first) {
        let through = served_from
            .and_then(|from| sessions.iter().copied().find(|s| *s >= from))
            .unwrap_or(last);
        let mut seed: HashMap<u32, Vec<(i32, crate::FinsRow)>> = HashMap::new();
        for meta in manifest.relations.get(Fins::NAME).into_iter().flatten() {
            let batch = map_batch(
                &files.join(&meta.file),
                &Fins::legacy_schema(manifest.format),
            )?;
            for ((instrument, session), row) in Fins::legacy_rows(&batch, manifest.format) {
                if session > through {
                    continue;
                }
                seed.entry(instrument)
                    .or_default()
                    .push((session, row.clone()));
                months
                    .entry(Date(session).month())
                    .or_default()
                    .push(((instrument, session), row));
                report.kept += 1;
            }
        }
        for rows in seed.values_mut() {
            rows.sort_unstable_by_key(|(session, _)| *session);
        }
        builder.seed(seed);
        kept_through = Some(through);
    }
    let mut previous = None;
    for &session in &sessions {
        if kept_through.is_some_and(|through| session <= through) {
            previous = Some(session);
            continue;
        }
        for (key, row) in builder.session(session, previous, &disclosures, &lookup) {
            let row = row.expect("no earlier rows to remove");
            months
                .entry(Date(session).month())
                .or_default()
                .push((key, row));
        }
        previous = Some(session);
    }
    report.ignored = builder.ignored;
    drop(builder);
    drop(disclosures);
    let mut segments = Vec::with_capacity(months.len());
    for (_, mut rows) in months {
        rows.sort_unstable_by_key(|(key, _)| *key);
        report.rows += rows.len();
        segments.push(publish.write_segment::<Fins>(&Fins::to_batch(&rows)?)?);
    }
    // The segments of the earlier formats are not format 6 files: whatever is not built again is gone.
    if segments.is_empty() {
        manifest.relations.remove(Fins::NAME);
    } else {
        manifest.relations.insert(Fins::NAME.to_owned(), segments);
    }
    Ok(report)
}

struct Publish<'a> {
    plane: &'a DataPlane,
    view: u64,
    instruments: &'a [String],
    log: String,
    sequence: usize,
    /// The earliest date of a row this publish changed in a relation that an evaluation
    /// reads ([`Publication::Published::rewritten_from`]).
    earliest_change: Option<i32>,
    /// The Data Plane's key when its paid relations are sealed (docs/spec/data.md §4.14):
    /// their segments are then written sealed, and the view is of [`SEALED_FORMAT`].
    key: Option<crate::sealed::Key>,
}

impl Publish<'_> {
    fn changed<R: Relation>(&mut self, key: R::Key) {
        // Not read by an evaluation: the roles and the derived store do not depend on them.
        // (`fx_bar_m1` and `crypto_bar_m1` are read by no evaluation of the equities, and
        // their days are UTC days, not sessions.)
        if R::NAME == FxBarM1::NAME
            || R::NAME == FxInstrumentRegistry::NAME
            || R::NAME == CryptoBarM1::NAME
            || R::NAME == DelistingNotices::NAME
            || R::NAME == DelistingFetches::NAME
            || R::NAME == SupervisionEvents::NAME
        {
            return;
        }
        let day = R::key_date(key);
        self.earliest_change = Some(self.earliest_change.map_or(day, |d| d.min(day)));
    }

    fn file_name(&mut self, relation: &str) -> String {
        self.sequence += 1;
        format!("{:08}-{relation}-{}.arrow", self.view, self.sequence)
    }

    fn write_batch(&self, file: &str, batch: &RecordBatch) -> Result<()> {
        let files = self.plane.dir().join("files");
        fs::create_dir_all(&files)?;
        let mut writer = FileWriter::try_new(
            BufWriter::new(File::create(files.join(file))?),
            &batch.schema(),
        )?;
        writer.write(batch)?;
        writer.finish()?;
        let file = writer
            .into_inner()?
            .into_inner()
            .map_err(|error| error.into_error())?;
        file.sync_all()?;
        Ok(())
    }

    fn note(&mut self, entry: Value) {
        self.log.push_str(&entry.to_string());
        self.log.push('\n');
    }

    /// Appends this publish's entries and returns the committed log length.
    fn append_log(&mut self) -> Result<u64> {
        let path = self.plane.change_log_path();
        let mut log = File::options().create(true).append(true).open(&path)?;
        log.write_all(self.log.as_bytes())?;
        log.sync_all()?;
        Ok(log.metadata()?.len())
    }

    fn log_replaced<R: Relation>(&mut self, key: R::Key, old: &R::Row, new: Option<&R::Row>) {
        let old = R::row_json(old);
        let new = new.map(R::row_json);
        let changed: Vec<&String> = old
            .iter()
            .filter(|(column, value)| {
                new.as_ref()
                    .is_none_or(|new| new.get(*column) != Some(*value))
            })
            .map(|(column, _)| column)
            .collect();
        let entry = json!({
            "view": self.view,
            "kind": "replaced",
            "relation": R::NAME,
            "key": R::key_json(key, self.instruments),
            "old": old,
            "new": new,
            "changed": changed,
        });
        self.note(entry);
    }

    fn log_stored<R: Relation>(&mut self, key: R::Key, row: &R::Row) {
        if let Some(kind) = R::stored_note(row) {
            let entry = json!({
                "view": self.view,
                "kind": kind,
                "relation": R::NAME,
                "key": R::key_json(key, self.instruments),
            });
            self.note(entry);
        }
    }

    /// Merges staged rows into the relation's segments. A relation bucketed by month
    /// ([`Relation::MONTHLY`]) goes to [`Publish::merge_monthly`]. Otherwise new rows after
    /// the last segment become a new segment; rows inside existing segments rewrite those
    /// segments. When the relation would exceed [`COMPACTION_THRESHOLD`] segments, all of
    /// them are merged: the segments the staged rows do not touch are joined column by
    /// column in key order ([`sorted_union`]), so their rows are never decoded into Rust rows.
    fn merge<R: Relation>(
        &mut self,
        base: &View,
        mut staged: Staged<R>,
        relations: &mut BTreeMap<String, Vec<SegmentMeta>>,
    ) -> Result<bool> {
        if staged.is_empty() {
            return Ok(false);
        }
        // Stable sort keeps the staging order among equal keys; the last staged state wins.
        staged.sort_by_key(|(key, _)| *key);
        let mut latest: Staged<R> = Vec::with_capacity(staged.len());
        for entry in staged {
            match latest.last_mut() {
                Some(last) if last.0 == entry.0 => *last = entry,
                _ => latest.push(entry),
            }
        }
        if R::MONTHLY {
            return self.merge_monthly::<R>(base, latest, relations);
        }
        let (lo, hi) = date_range::<R>(&latest);
        let metas = base.metas::<R>();
        let start = metas.partition_point(|m| m.max_date.0 < lo);
        let end = metas.partition_point(|m| m.min_date.0 <= hi);
        let compact = metas.len() - (end - start) + 1 > COMPACTION_THRESHOLD;
        let batches = base.segments::<R>();
        let mut existing: Vec<(R::Key, R::Row)> = (start..end)
            .flat_map(|i| R::rows(batches[i].batch()))
            .collect();
        existing.sort_unstable_by_key(|(key, _)| *key);
        let (merged, changed) = self.combine::<R>(existing, latest);
        if !changed {
            return Ok(false);
        }
        let (run, segment) = if compact {
            let mut parts: Vec<RecordBatch> = (0..start)
                .chain(end..metas.len())
                .map(|i| batches[i].batch().clone())
                .collect();
            if !merged.is_empty() {
                parts.push(R::to_batch(&merged)?);
            }
            drop(merged);
            (0..metas.len(), sorted_union::<R>(&parts)?)
        } else if merged.is_empty() {
            (start..end, None)
        } else {
            (start..end, Some(R::to_batch(&merged)?))
        };
        let mut replacement = Vec::new();
        if let Some(segment) = segment {
            replacement.push(self.write_segment::<R>(&segment)?);
        }
        relations
            .entry(R::NAME.to_owned())
            .or_default()
            .splice(run, replacement);
        Ok(true)
    }

    /// Merges staged rows (deduplicated, in key order) into a month-bucketed relation, which
    /// keeps one segment per calendar month of the date column. The rewritten run is the
    /// segments that overlap the staged dates plus the single-month segments of the run's
    /// first and last month next to them; each month of the run becomes one segment again.
    /// A segment that spans months (written before month buckets) is left alone unless the
    /// staged dates fall inside its range; then it is split by month. A month the staged
    /// rows do not change keeps its segment when it is one whole segment already.
    fn merge_monthly<R: Relation>(
        &mut self,
        base: &View,
        latest: Staged<R>,
        relations: &mut BTreeMap<String, Vec<SegmentMeta>>,
    ) -> Result<bool> {
        let (lo, hi) = date_range::<R>(&latest);
        let metas = base.metas::<R>();
        let batches = base.segments::<R>();
        let single_month_of = |meta: &SegmentMeta, month: i32| {
            meta.min_date.month() == month && meta.max_date.month() == month
        };
        let mut start = metas.partition_point(|m| m.max_date.0 < lo);
        let mut end = metas.partition_point(|m| m.min_date.0 <= hi);
        // The run's first and last month, also when a segment spanning months reaches past
        // the staged dates; that month's single-month neighbours join the run.
        let (mut first, mut last) = (Date(lo).month(), Date(hi).month());
        if start < end {
            first = first.min(metas[start].min_date.month());
            last = last.max(metas[end - 1].max_date.month());
        }
        while start > 0 && single_month_of(&metas[start - 1], first) {
            start -= 1;
        }
        while end < metas.len() && single_month_of(&metas[end], last) {
            end += 1;
        }
        let mut staged: BTreeMap<i32, Staged<R>> = BTreeMap::new();
        for entry in latest {
            staged
                .entry(Date(R::key_date(entry.0)).month())
                .or_default()
                .push(entry);
        }
        let months = Months::new::<R>(&metas[start..end], &batches[start..end]);
        let mut merged = BTreeMap::new();
        let mut changed = false;
        for (month, rows) in staged {
            let mut existing: Vec<(R::Key, R::Row)> =
                months.take(month)?.iter().flat_map(R::rows).collect();
            existing.sort_unstable_by_key(|(key, _)| *key);
            let (rows, month_changed) = self.combine::<R>(existing, rows);
            changed |= month_changed;
            merged.insert(month, (rows, month_changed));
        }
        if !changed {
            return Ok(false);
        }
        let replacement = self.write_months::<R>(&months, merged)?;
        relations
            .entry(R::NAME.to_owned())
            .or_default()
            .splice(start..end, replacement);
        Ok(true)
    }

    /// Lays a month-bucketed relation out as one segment per calendar month; `false` when it
    /// already is.
    fn relayout<R: Relation>(
        &mut self,
        base: &View,
        relations: &mut BTreeMap<String, Vec<SegmentMeta>>,
    ) -> Result<bool> {
        debug_assert!(R::MONTHLY);
        let months = Months::new::<R>(base.metas::<R>(), base.segments::<R>());
        if months
            .parts
            .keys()
            .all(|&month| months.whole(month).is_some())
        {
            return Ok(false);
        }
        let replacement = self.write_months::<R>(&months, BTreeMap::new())?;
        relations.insert(R::NAME.to_owned(), replacement);
        Ok(true)
    }

    /// Writes again the segments of `R` that are not sealed as `on` says; whether any was.
    fn reseal<R: Relation>(
        &mut self,
        base: &View,
        relations: &mut BTreeMap<String, Vec<SegmentMeta>>,
        on: bool,
    ) -> Result<bool> {
        let mut changed = false;
        let mut replacement = Vec::new();
        for (meta, segment) in base.metas::<R>().iter().zip(base.segments::<R>()) {
            if matches!(segment, Segment::Sealed(_)) == on {
                replacement.push(meta.clone());
            } else {
                let own = base.segment_alone(&meta.file, &R::schema())?;
                replacement.push(self.write_segment::<R>(own.batch())?);
                changed = true;
            }
        }
        if changed {
            relations.insert(R::NAME.to_owned(), replacement);
        }
        Ok(changed)
    }

    /// One segment per month of `months` and of `merged` (the merged rows of the staged
    /// months and whether the staged rows changed them), in month order. A month that is one
    /// whole segment and unchanged keeps that segment; a month with no rows has none.
    fn write_months<R: Relation>(
        &mut self,
        months: &Months<'_>,
        mut merged: BTreeMap<i32, (Rows<R>, bool)>,
    ) -> Result<Vec<SegmentMeta>> {
        let all: BTreeSet<i32> = months.parts.keys().chain(merged.keys()).copied().collect();
        let mut out = Vec::with_capacity(all.len());
        for month in all {
            let segment = match (merged.remove(&month), months.whole(month)) {
                (Some((_, false)) | None, Some(whole)) => {
                    out.push(whole.clone());
                    continue;
                }
                (Some((rows, _)), _) if rows.is_empty() => None,
                (Some((rows, _)), _) => Some(R::to_batch(&rows)?),
                (None, None) => sorted_union::<R>(&months.take(month)?)?,
            };
            if let Some(segment) = segment {
                out.push(self.write_segment::<R>(&segment)?);
            }
        }
        Ok(out)
    }

    /// Merges the staged states into `existing` (both in key order) and logs every change;
    /// returns the merged rows and whether anything changed.
    fn combine<R: Relation>(&mut self, existing: Rows<R>, latest: Staged<R>) -> (Rows<R>, bool) {
        let mut changed = false;
        let mut merged = Vec::with_capacity(existing.len() + latest.len());
        let mut old = existing.into_iter().peekable();
        for (key, new) in latest {
            while let Some(entry) = old.next_if(|(k, _)| *k < key) {
                merged.push(entry);
            }
            let previous = old.next_if(|(k, _)| *k == key).map(|(_, row)| row);
            match (previous, new) {
                (Some(previous), Some(new)) if previous == new => merged.push((key, previous)),
                (Some(previous), Some(new)) => {
                    self.changed::<R>(key);
                    self.log_replaced::<R>(key, &previous, Some(&new));
                    self.log_stored::<R>(key, &new);
                    merged.push((key, new));
                    changed = true;
                }
                (Some(previous), None) => {
                    self.changed::<R>(key);
                    self.log_replaced::<R>(key, &previous, None);
                    changed = true;
                }
                (None, Some(new)) => {
                    self.changed::<R>(key);
                    self.log_stored::<R>(key, &new);
                    merged.push((key, new));
                    changed = true;
                }
                (None, None) => {}
            }
        }
        merged.extend(old);
        (merged, changed)
    }

    /// Writes one segment as a new file, sealed with `key` when there is one, and returns
    /// the file's name.
    fn write_file(
        &mut self,
        relation: &str,
        segment: &RecordBatch,
        key: Option<crate::sealed::Key>,
    ) -> Result<String> {
        let file = self.file_name(relation);
        match key {
            Some(key) => {
                let files = self.plane.dir().join("files");
                fs::create_dir_all(&files)?;
                let mut out = File::create(files.join(&file))?;
                out.write_all(&crate::sealed::seal(segment, &key)?)?;
                out.sync_all()?;
            }
            None => self.write_batch(&file, segment)?,
        }
        Ok(file)
    }

    /// Adds staged rows (already known to differ from what is stored) to a relation a
    /// provider declared: each calendar month the rows fall in is written again as one
    /// segment, the others keep theirs. A declaration that differs from the stored one
    /// (fields added, or the sealing) writes every month again under it. The declaration is
    /// kept as a file of its own that the manifest names beside the relation.
    fn merge_declared(
        &mut self,
        base: &View,
        name: &str,
        declaration: &Declaration,
        rows: Vec<DeclaredRow>,
        relations: &mut BTreeMap<String, Vec<SegmentMeta>>,
    ) -> Result<bool> {
        let stored = base.declared(name);
        let redeclared = stored.is_some_and(|stored| stored.declaration() != declaration);
        if rows.is_empty() && !redeclared {
            return Ok(false);
        }
        let key = match (declaration.sealed, self.key) {
            (true, None) => return Err(Rejection::DeclaredSealingOff.into()),
            (true, key) => key,
            (false, _) => None,
        };
        let added = rows.len();
        let mut staged: BTreeMap<i32, Vec<DeclaredRow>> = BTreeMap::new();
        for row in rows {
            staged.entry(row.month()).or_default().push(row);
        }
        let mut existing: BTreeMap<i32, usize> = BTreeMap::new();
        for (s, meta) in stored
            .iter()
            .flat_map(|stored| stored.segments.metas.iter().enumerate())
        {
            let month = meta.min_date.month();
            if meta.max_date.month() != month || existing.insert(month, s).is_some() {
                return Err(Error::Corrupt(format!(
                    "{name}: {} is not one month",
                    meta.file
                )));
            }
        }
        let months: BTreeSet<i32> = existing.keys().chain(staged.keys()).copied().collect();
        let width = declaration.fields.len();
        let mut metas = Vec::with_capacity(months.len());
        for month in months {
            let new = staged.remove(&month);
            let kept = stored.zip(existing.get(&month).copied());
            let mut rows = match (kept, &new) {
                (Some((stored, s)), None) if !redeclared => {
                    metas.push(stored.segments.metas[s].clone());
                    continue;
                }
                (Some((stored, s)), _) => stored.segment_rows(s, width),
                (None, _) => Vec::new(),
            };
            rows.extend(new.unwrap_or_default());
            crate::declared::sort(&mut rows);
            let (min_date, max_date) = crate::declared::days(&rows).expect("rows");
            let segment = crate::declared::to_batch(declaration, &rows)?;
            metas.push(SegmentMeta {
                file: self.write_file(name, &segment, key)?,
                rows: rows.len(),
                min_date,
                max_date,
            });
        }
        relations.insert(name.to_owned(), metas);
        if stored.is_none() || redeclared {
            self.sequence += 1;
            let file = format!("{:08}-{name}-declaration-{}.json", self.view, self.sequence);
            let files = self.plane.dir().join("files");
            fs::create_dir_all(&files)?;
            let bytes = serde_json::to_vec_pretty(declaration)
                .map_err(|error| Error::Corrupt(error.to_string()))?;
            write_atomically(&files.join(&file), &bytes)?;
            relations.insert(
                format!("{name}{DECLARATION_SUFFIX}"),
                vec![SegmentMeta {
                    file,
                    rows: 0,
                    min_date: Date(0),
                    max_date: Date(0),
                }],
            );
        }
        self.note(json!({
            "view": self.view,
            "kind": "declared",
            "relation": name,
            "rows": added,
        }));
        Ok(true)
    }

    /// Writes again the segments of the declared relations that ask for sealed files and
    /// are not sealed as `on` says; whether any was.
    fn reseal_declared(
        &mut self,
        base: &View,
        relations: &mut BTreeMap<String, Vec<SegmentMeta>>,
        on: bool,
    ) -> Result<bool> {
        let mut changed = false;
        for declared in base.declared_relations() {
            let declaration = declared.declaration();
            if !declaration.sealed {
                continue;
            }
            let name = declaration.relation();
            let mut rewritten = false;
            let mut replacement = Vec::new();
            for (meta, segment) in declared
                .segments
                .metas
                .iter()
                .zip(&declared.segments.batches)
            {
                if matches!(segment, Segment::Sealed(_)) == on {
                    replacement.push(meta.clone());
                } else {
                    let key = self.key.filter(|_| on);
                    let own = base.segment_alone(&meta.file, &declaration.schema())?;
                    replacement.push(SegmentMeta {
                        file: self.write_file(&name, own.batch(), key)?,
                        ..meta.clone()
                    });
                    rewritten = true;
                }
            }
            if rewritten {
                relations.insert(name, replacement);
                changed = true;
            }
        }
        Ok(changed)
    }

    /// Writes one non-empty segment as a new file and returns its manifest entry.
    fn write_segment<R: Relation>(&mut self, segment: &RecordBatch) -> Result<SegmentMeta> {
        let key = self
            .key
            .filter(|_| crate::sealed::SEALED_RELATIONS.contains(&R::NAME));
        let file = self.write_file(R::NAME, segment, key)?;
        let dates = R::segment_dates(segment);
        Ok(SegmentMeta {
            file,
            rows: segment.num_rows(),
            min_date: Date(*dates.iter().min().expect("rows")),
            max_date: Date(*dates.iter().max().expect("rows")),
        })
    }
}

/// The first and last date of non-empty staged rows.
fn date_range<R: Relation>(latest: &Staged<R>) -> (i32, i32) {
    let dates = latest.iter().map(|(key, _)| R::key_date(*key));
    let lo = dates.clone().min().expect("staged");
    let hi = dates.max().expect("staged");
    (lo, hi)
}

/// The first day of a month numbered as by [`Date::month`].
fn month_start(month: i32) -> i32 {
    let (year, month) = (month.div_euclid(12), month.rem_euclid(12) as u32 + 1);
    Date::from_ymd(year, month, 1).expect("valid month").0
}

/// The rows of a run of segments grouped by calendar month. A segment inside one month is a
/// whole part; a segment that spans months is split into parts by row indices, which keep
/// its key order. Rows are copied only when a part is taken.
struct Months<'a> {
    metas: &'a [SegmentMeta],
    batches: &'a [Segment],
    /// Per month: (segment, `None` for the whole segment or the indices of its rows).
    parts: BTreeMap<i32, Vec<(usize, Option<UInt32Array>)>>,
}

impl<'a> Months<'a> {
    fn new<R: Relation>(metas: &'a [SegmentMeta], batches: &'a [Segment]) -> Self {
        let mut parts: BTreeMap<i32, Vec<(usize, Option<UInt32Array>)>> = BTreeMap::new();
        for (segment, meta) in metas.iter().enumerate() {
            let (first, last) = (meta.min_date.month(), meta.max_date.month());
            if first == last {
                parts.entry(first).or_default().push((segment, None));
                continue;
            }
            // Month starts after the first month; a row's bucket is how many it has reached.
            let starts: Vec<i32> = (first + 1..=last).map(month_start).collect();
            let mut rows = vec![Vec::new(); starts.len() + 1];
            for (row, &day) in R::segment_dates(batches[segment].batch())
                .iter()
                .enumerate()
            {
                rows[starts.partition_point(|&start| start <= day)].push(row as u32);
            }
            for (month, rows) in (first..=last).zip(rows) {
                if !rows.is_empty() {
                    let indices = Some(UInt32Array::from(rows));
                    parts.entry(month).or_default().push((segment, indices));
                }
            }
        }
        Months {
            metas,
            batches,
            parts,
        }
    }

    /// The segment that holds exactly the month's rows, when there is one.
    fn whole(&self, month: i32) -> Option<&'a SegmentMeta> {
        match self.parts.get(&month).map(Vec::as_slice) {
            Some([(segment, None)]) => Some(&self.metas[*segment]),
            _ => None,
        }
    }

    /// The month's parts as batches, each in key order (empty for a month with no rows).
    fn take(&self, month: i32) -> Result<Vec<RecordBatch>> {
        let parts = self.parts.get(&month).map_or(&[][..], Vec::as_slice);
        parts
            .iter()
            .map(|(segment, indices)| match indices {
                None => Ok(self.batches[*segment].batch().clone()),
                Some(indices) => Ok(take_record_batch(self.batches[*segment].batch(), indices)?),
            })
            .collect()
    }
}

/// The rows of `parts`, whose keys are disjoint and each in key order, as one batch in key
/// order; `None` when they hold no rows. Only the key columns are read to order the rows;
/// every column is then gathered from the parts as Arrow arrays.
fn sorted_union<R: Relation>(parts: &[RecordBatch]) -> Result<Option<RecordBatch>> {
    if let [part] = parts {
        return Ok((part.num_rows() > 0).then(|| part.clone()));
    }
    let mut order: Vec<(R::Key, usize, usize)> = Vec::new();
    for (part, batch) in parts.iter().enumerate() {
        order.extend(
            R::keys(batch)
                .into_iter()
                .enumerate()
                .map(|(row, key)| (key, part, row)),
        );
    }
    if order.is_empty() {
        return Ok(None);
    }
    order.sort_unstable_by_key(|(key, _, _)| *key);
    let indices: Vec<(usize, usize)> = order.into_iter().map(|(_, p, r)| (p, r)).collect();
    let schema = R::schema();
    let mut columns = Vec::with_capacity(schema.fields().len());
    for column in 0..schema.fields().len() {
        let arrays: Vec<&dyn Array> = parts.iter().map(|p| p.column(column).as_ref()).collect();
        columns.push(interleave(&arrays, &indices)?);
    }
    Ok(Some(RecordBatch::try_new(schema, columns)?))
}

#[cfg(test)]
impl Ingest<'_> {
    /// Joins every segment of each month-bucketed relation into one and publishes that, as
    /// compaction did before month buckets; builds the legacy layout for tests.
    fn compact_across_months(self) -> Result<Publication> {
        fn join<R: Relation>(
            publish: &mut Publish<'_>,
            base: &View,
            relations: &mut BTreeMap<String, Vec<SegmentMeta>>,
        ) -> Result<()> {
            if let Some(segment) = sorted_union::<R>(&base.batches::<R>())? {
                let meta = publish.write_segment::<R>(&segment)?;
                relations.insert(R::NAME.to_owned(), vec![meta]);
            }
            Ok(())
        }
        let mut publish = Publish {
            plane: self.plane,
            view: self.base.manifest.view + 1,
            instruments: &self.instruments,
            log: String::new(),
            sequence: 0,
            earliest_change: None,
            key: crate::sealed::plane_key(self.plane.dir())?,
        };
        let mut manifest = self.base.manifest.clone();
        manifest.view = publish.view;
        manifest.record_publish(None);
        let (base, relations) = (&self.base, &mut manifest.relations);
        join::<DailyMarket>(&mut publish, base, relations)?;
        join::<DailyAdjustment>(&mut publish, base, relations)?;
        join::<SourceNullOhlc>(&mut publish, base, relations)?;
        join::<Classification>(&mut publish, base, relations)?;
        join::<DailyValuation>(&mut publish, base, relations)?;
        commit(self.plane, &mut publish, manifest, false)?;
        Ok(Publication::Published {
            view: publish.view,
            rewritten_from: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::*;

    const CODES: [&str; 3] = ["13010", "72030", "67580"];
    const IDS: [&str; 3] = ["JP_1301", "JP_7203", "JP_6758"];
    const MARGINS: [Option<&str>; 3] = [Some("1"), Some("2"), None];

    fn weekdays(from: &str, to: &str) -> Vec<Date> {
        let (from, to) = (Date::parse(from).unwrap(), Date::parse(to).unwrap());
        (from.0..=to.0)
            .map(Date)
            .filter(|d| (d.0 + 3).rem_euclid(7) < 5)
            .collect()
    }

    /// Daily bars, master and valuation rows of every instrument for `days`, with one
    /// all-NULL OHLC row now and then and a close that depends on `version`.
    fn stage(ingest: &mut Ingest<'_>, days: &[Date], version: f64) {
        let mut bars = Vec::new();
        let mut master = Vec::new();
        let mut valuation = Vec::new();
        for (k, day) in days.iter().enumerate() {
            let date = day.to_string();
            for (i, code) in CODES.iter().enumerate() {
                let close = 100.0 + f64::from(day.0 % 50) + i as f64 + version;
                let price = |x: f64| (!(day.0 as usize + i).is_multiple_of(7)).then_some(x);
                bars.push(json!({
                    "Date": date, "Code": code, "O": price(close), "H": price(close),
                    "L": price(close), "C": price(close), "Vo": price(1000.0), "Va": null,
                    "AdjFactor": if k % 9 == 4 { 0.5 } else { 1.0 },
                }));
                master.push(json!({
                    "Date": date, "Code": code, "CoName": "x", "S33": format!("{:04}", 50 + i),
                    "S33Nm": "x", "Mkt": "0111", "ProdCat": "011", "Mrgn": MARGINS[i],
                }));
                valuation.push(json!({ "Date": date, "Code": code, "MktCap": close * 10.0 }));
            }
        }
        let body = |rows: Vec<Value>| json!({ "data": rows }).to_string().into_bytes();
        ingest.add_daily_bars(&body(bars)).unwrap();
        ingest.add_master(&body(master)).unwrap();
        ingest.add_valuation(&body(valuation)).unwrap();
    }

    fn publish(plane: &DataPlane, days: &[Date], version: f64) {
        let mut ingest = plane.ingest().unwrap();
        stage(&mut ingest, days, version);
        assert!(matches!(
            ingest.publish().unwrap(),
            Publication::Published { .. }
        ));
    }

    const MONTHLY: [&str; 5] = [
        DailyMarket::NAME,
        DailyAdjustment::NAME,
        SourceNullOhlc::NAME,
        Classification::NAME,
        DailyValuation::NAME,
    ];

    /// The months of each month-bucketed relation's segments, asserting that none spans
    /// months and that each month has one segment.
    fn segment_months(plane: &DataPlane) -> BTreeMap<&'static str, Vec<i32>> {
        let view = plane.open_view().unwrap();
        MONTHLY
            .iter()
            .map(|name| {
                let metas = &view.manifest.relations[*name];
                let months: Vec<i32> = metas
                    .iter()
                    .map(|meta| {
                        assert_eq!(meta.min_date.month(), meta.max_date.month(), "{meta:?}");
                        meta.min_date.month()
                    })
                    .collect();
                assert!(months.windows(2).all(|w| w[0] < w[1]), "{name} {months:?}");
                (*name, months)
            })
            .collect()
    }

    /// Every month-bucketed relation's rows of every instrument over `from..=to`, as batches.
    fn read_all(plane: &DataPlane, from: &str, to: &str) -> Vec<Vec<RecordBatch>> {
        let view = plane.open_view().unwrap();
        let (from, to) = (Date::parse(from).unwrap(), Date::parse(to).unwrap());
        let batches = |selection: Vec<Vec<crate::Chunk<'_>>>| -> Vec<Vec<RecordBatch>> {
            selection
                .iter()
                .map(|chunks| chunks.iter().map(crate::Chunk::to_batch).collect())
                .collect()
        };
        [
            batches(view.daily_market(&IDS, from, to).to_vecs()),
            batches(view.daily_adjustment(&IDS, from, to).to_vecs()),
            batches(view.source_null_ohlc(&IDS, from, to).to_vecs()),
            batches(view.classification(&IDS, from, to).to_vecs()),
            batches(view.daily_valuation(&IDS, from, to).to_vecs()),
        ]
        .into_iter()
        .flatten()
        .map(|parts| {
            // Compare rows, not how they are cut into chunks.
            let schema = parts.first().map(RecordBatch::schema);
            schema
                .map(|s| vec![arrow_select::concat::concat_batches(&s, &parts).unwrap()])
                .unwrap_or_default()
        })
        .collect()
    }

    fn file_count(root: &Path) -> usize {
        fs::read_dir(root.join("data-plane/files")).unwrap().count()
    }

    #[test]
    fn a_plane_published_over_months_has_one_segment_per_month() {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        // One bulk publish across months, then daily publishes, then a re-received day in
        // an earlier month and an earlier month published afterwards.
        publish(&plane, &weekdays("2024-01-15", "2024-03-12"), 0.0);
        for day in weekdays("2024-03-13", "2024-05-08") {
            publish(&plane, &[day], 0.0);
        }
        publish(&plane, &weekdays("2024-02-07", "2024-02-07"), 1.0);
        publish(&plane, &weekdays("2023-11-20", "2023-12-29"), 0.0);
        for (name, months) in segment_months(&plane) {
            assert_eq!(months, months_of("2023-11-20", "2024-05-08"), "{name}");
        }
        // The re-received day holds its new values; the days around it are unchanged.
        let view = plane.open_view().unwrap();
        let (from, to) = (day("2024-02-06"), day("2024-02-08"));
        for (i, id) in IDS.iter().enumerate() {
            let closes: Vec<(i32, f64)> = view.daily_market(&[id], from, to).to_vecs()[0]
                .iter()
                .flat_map(|chunk| {
                    let bars = crate::BarColumns::new(chunk);
                    bars.session_dates.iter().copied().zip(bars.close.to_vec())
                })
                .collect();
            let expected: Vec<(i32, f64)> = (from.0..=to.0)
                .filter(|d| !(*d as usize + i).is_multiple_of(7))
                .map(|d| {
                    let version = if d == day("2024-02-07").0 { 1.0 } else { 0.0 };
                    (d, 100.0 + f64::from(d % 50) + i as f64 + version)
                })
                .collect();
            assert_eq!(closes, expected, "{id}");
        }
    }

    fn day(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    fn months_of(from: &str, to: &str) -> Vec<i32> {
        (day(from).month()..=day(to).month()).collect()
    }

    #[test]
    fn relayout_splits_a_multi_month_segment_and_keeps_every_value() {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        publish(&plane, &weekdays("2024-01-22", "2024-04-05"), 0.0);
        publish(&plane, &weekdays("2024-02-14", "2024-02-14"), 2.0);
        // The layout before month buckets: one segment over every month.
        assert!(matches!(
            plane.ingest().unwrap().compact_across_months().unwrap(),
            Publication::Published { .. }
        ));
        let legacy = plane.open_view().unwrap();
        for name in MONTHLY {
            assert_eq!(legacy.manifest.relations[name].len(), 1, "{name}");
        }
        let legacy_view = legacy.number();
        drop(legacy);
        let windows = [
            ("2024-01-01", "2024-12-31"),
            ("2024-01-29", "2024-02-02"),
            ("2024-02-26", "2024-03-04"),
            ("2024-03-29", "2024-04-01"),
        ];
        let before: Vec<_> = windows
            .iter()
            .map(|(f, t)| read_all(&plane, f, t))
            .collect();
        assert!(before[1].iter().all(|parts| !parts.is_empty()));

        let files = file_count(root.path());
        assert_eq!(
            plane.relayout().unwrap(),
            Publication::Published {
                view: legacy_view + 1,
                rewritten_from: None
            }
        );
        // Nothing is deleted: the legacy files and manifest stay next to the new ones.
        assert!(file_count(root.path()) > files);
        assert!(
            root.path()
                .join(format!("data-plane/views/{legacy_view}.json"))
                .exists()
        );
        for (name, months) in segment_months(&plane) {
            assert_eq!(months, months_of("2024-01-22", "2024-04-05"), "{name}");
        }
        let after: Vec<_> = windows
            .iter()
            .map(|(f, t)| read_all(&plane, f, t))
            .collect();
        assert_eq!(before, after);
        // A second relayout has nothing to do.
        assert_eq!(plane.relayout().unwrap(), Publication::Unchanged);
    }

    #[test]
    fn a_legacy_segment_is_kept_on_append_and_split_when_a_day_inside_it_changes() {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        publish(&plane, &weekdays("2024-01-22", "2024-03-13"), 0.0);
        plane.ingest().unwrap().compact_across_months().unwrap();
        // Appending after it leaves the legacy segment as it is; the new days get a segment
        // of their own month, and March's next day joins it.
        publish(&plane, &weekdays("2024-03-14", "2024-03-14"), 0.0);
        publish(&plane, &weekdays("2024-03-15", "2024-03-15"), 0.0);
        publish(&plane, &weekdays("2024-04-01", "2024-04-01"), 0.0);
        let view = plane.open_view().unwrap();
        let metas = &view.manifest.relations[DailyMarket::NAME];
        let ranges: Vec<String> = metas
            .iter()
            .map(|m| format!("{}..{}", m.min_date, m.max_date))
            .collect();
        assert_eq!(
            ranges,
            [
                "2024-01-22..2024-03-13",
                "2024-03-14..2024-03-15",
                "2024-04-01..2024-04-01"
            ]
        );
        drop(view);
        let before = read_all(&plane, "2024-01-01", "2024-12-31");
        // A changed day inside the legacy segment splits it by month.
        publish(&plane, &weekdays("2024-02-07", "2024-02-07"), 3.0);
        let view = plane.open_view().unwrap();
        let ranges: Vec<String> = view.manifest.relations[DailyMarket::NAME]
            .iter()
            .map(|m| format!("{}..{}", m.min_date, m.max_date))
            .collect();
        assert_eq!(
            ranges,
            [
                "2024-01-22..2024-01-31",
                "2024-02-01..2024-02-29",
                "2024-03-01..2024-03-15",
                "2024-04-01..2024-04-01"
            ]
        );
        drop(view);
        assert_ne!(before, read_all(&plane, "2024-01-01", "2024-12-31"));
        // Receiving the old values again gives back every value read before the split.
        publish(&plane, &weekdays("2024-02-07", "2024-02-07"), 0.0);
        assert_eq!(before, read_all(&plane, "2024-01-01", "2024-12-31"));
    }

    /// The `equities/master` answer of `day` as [`stage`] gives it, with a row of an
    /// instrument that the Data Plane does not hold.
    fn master_answer(day: Date) -> Vec<u8> {
        let date = day.to_string();
        let mut rows: Vec<Value> = CODES
            .iter()
            .enumerate()
            .map(|(i, code)| {
                json!({
                    "Date": date, "Code": code, "CoName": "x", "S33": format!("{:04}", 50 + i),
                    "S33Nm": "x", "Mkt": "0111", "ProdCat": "011", "Mrgn": MARGINS[i],
                })
            })
            .collect();
        rows.push(json!({"Date": date, "Code": "99840", "Mrgn": "2"}));
        json!({ "data": rows }).to_string().into_bytes()
    }

    /// Rewrites the current view as the previous format wrote it: `classification` without
    /// `margin_code`, and the manifest's format.
    fn downgrade(plane: &DataPlane) {
        let mut manifest = plane.current_manifest().unwrap().unwrap();
        let files = plane.dir().join("files");
        for meta in manifest.relations.get_mut(Classification::NAME).unwrap() {
            let batch = map_batch(&files.join(&meta.file), &Classification::schema()).unwrap();
            let columns = batch.columns()[..batch.num_columns() - 1].to_vec();
            let before =
                RecordBatch::try_new(Classification::schema_before_margin(), columns).unwrap();
            meta.file = format!("v2-{}", meta.file);
            let mut writer = FileWriter::try_new(
                File::create(files.join(&meta.file)).unwrap(),
                &before.schema(),
            )
            .unwrap();
            writer.write(&before).unwrap();
            writer.finish().unwrap();
        }
        manifest.format = 2;
        manifest.relations.remove(Fins::NAME);
        let path = plane.dir().join(format!("views/{}.json", manifest.view));
        fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    }

    #[test]
    fn an_upgrade_adds_the_margin_code_and_keeps_every_other_file() {
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        let days = weekdays("2024-01-29", "2024-03-05");
        publish(&plane, &days[..10], 0.0);
        publish(&plane, &days[10..], 0.0);
        let expected = read_all(&plane, "2024-01-01", "2024-03-31");
        let before = plane.current_manifest().unwrap().unwrap();
        downgrade(&plane);
        assert!(matches!(plane.open_view(), Err(Error::Outdated)));

        let mut asked = Vec::new();
        let report = plane
            .upgrade(
                |day| {
                    asked.push(day);
                    Ok::<_, Error>(Some(master_answer(day)))
                },
                |_| Ok(None),
                |_| Ok(None),
            )
            .unwrap();
        assert_eq!(
            asked, days,
            "one answer per day of classification, in order"
        );
        assert_eq!(
            report,
            Upgrade::Upgraded {
                view: before.view + 1,
                margin: Some(MarginUpgrade {
                    days: days.len(),
                    unanswered: 0,
                    rows: 3 * days.len(),
                    with_margin: 2 * days.len(),
                    ignored: days.len(),
                }),
                // No calendar: no day to ask.
                fins: Some(FinsUpgrade {
                    days: 0,
                    unanswered: 0,
                    disclosures: 0,
                    schedules: 0,
                    schedules_unanswered: 0,
                    rows: 0,
                    ignored: 0,
                    kept: 0,
                }),
            }
        );
        // The rows are those that were fetched with the column; nothing else was rewritten.
        assert_eq!(read_all(&plane, "2024-01-01", "2024-03-31"), expected);
        let after = plane.current_manifest().unwrap().unwrap();
        assert_eq!(after.format, FORMAT);
        for (name, metas) in &before.relations {
            if name != Classification::NAME {
                assert_eq!(&after.relations[name], metas, "{name}");
            }
        }
        assert_eq!(
            after.relations[Classification::NAME].len(),
            before.relations[Classification::NAME].len()
        );
        assert_eq!(after.change_log_len, before.change_log_len);
        assert_eq!(after.lineage, before.lineage);
        assert_eq!(after.rewrites, before.rewrites);
        assert!(
            !fs::read_dir(dir.path().join("data-plane/files"))
                .unwrap()
                .any(|entry| entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("v2-"))
        );

        // Once upgraded, nothing more is asked; the next fetch appends as usual.
        let none = plane
            .upgrade(
                |_| -> Result<Option<Vec<u8>>> { unreachable!() },
                |_| -> Result<Option<Vec<u8>>> { unreachable!() },
                |_| -> Result<Option<Vec<u8>>> { unreachable!() },
            )
            .unwrap();
        assert_eq!(none, Upgrade::Unchanged);
        publish(&plane, &weekdays("2024-03-06", "2024-03-06"), 0.0);

        // A failed answer publishes nothing.
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        publish(&plane, &days, 0.0);
        downgrade(&plane);
        let failed = plane.upgrade(
            |day| {
                if day == days[20] {
                    Err(Error::Corrupt("HTTP_500".into()))
                } else {
                    Ok(Some(master_answer(day)))
                }
            },
            |_| Ok(None),
            |_| Ok(None),
        );
        assert!(matches!(failed, Err(Error::Corrupt(_))));
        assert_eq!(plane.current_manifest().unwrap().unwrap().format, 2);
        // Days the source no longer serves are not answered: their rows stay NULL.
        let report = plane
            .upgrade(
                |day| Ok::<_, Error>((day >= days[5]).then(|| master_answer(day))),
                |_| Ok(None),
                |_| Ok(None),
            )
            .unwrap();
        let Upgrade::Upgraded {
            margin:
                Some(MarginUpgrade {
                    days: asked,
                    unanswered,
                    rows,
                    with_margin,
                    ..
                }),
            ..
        } = report
        else {
            panic!("{report:?}");
        };
        assert_eq!((asked, unanswered), (days.len(), 5));
        assert_eq!((rows, with_margin), (3 * days.len(), 2 * (days.len() - 5)));
        assert_eq!(plane.current_manifest().unwrap().unwrap().format, FORMAT);
    }

    /// `fins/summary` rows with the first and last run (session of the daily fetch) that
    /// sees each: one disclosed at 10:00 that J-Quants serves only from the next day's
    /// run, and one that a later answer no longer has.
    fn summaries() -> Vec<(Value, Date, Date)> {
        let always = (Date(i32::MIN), Date(i32::MAX));
        let fy = "FYFinancialStatements_Consolidated_JP";
        let q1 = "1QFinancialStatements_Consolidated_JP";
        let revision = "EarnForecastRevision";
        [
            (
                json!({"Code": "13010", "DiscDate": "2024-04-26", "DiscTime": "14:30", "DiscNo": "1",
                    "DocType": fy, "CurPerType": "FY", "CurFYEn": "2024-03-31",
                    "NxtFYEn": "2025-03-31", "Sales": "1000", "OP": "100", "NP": "50",
                    "EPS": "5", "NxFSales": "1100", "NxFOP": "120", "NxFNp": "60",
                    "NxFEPS": "6", "ShEq": "500", "TA": "1000", "BPS": "80", "DivAnn": "5",
                    "FDivAnn": "", "NxFDivAnn": "6", "CFO": "70", "CFI": "-30", "CFF": "",
                    "CashEq": "150"}),
                always,
            ),
            (
                json!({"Code": "13010", "DiscDate": "2024-05-11", "DiscTime": "", "DiscNo": "2",
                    "DocType": revision, "CurFYEn": "2025-03-31", "FSales": "1100",
                    "FOP": "150", "FNP": "66", "FEPS": "6.6"}),
                always,
            ),
            (
                json!({"Code": "72030", "DiscDate": "2024-04-29", "DiscTime": "11:00", "DiscNo": "3",
                    "DocType": revision, "CurFYEn": "2024-03-31", "FOP": "200", "FNP": "100"}),
                always,
            ),
            (
                json!({"Code": "72030", "DiscDate": "2024-05-08", "DiscTime": "15:30", "DiscNo": "4",
                    "DocType": fy, "CurPerType": "FY", "CurFYEn": "2024-03-31",
                    "NxtFYEn": "2025-03-31", "Sales": "3000", "OP": "220", "NP": "90",
                    "EPS": "9", "NxFOP": "250", "NxFNp": "110", "ShEq": "900", "TA": "", "BPS": "",
                    "DivAnn": "", "NxFDivAnn": ""}),
                always,
            ),
            (
                json!({"Code": "72030", "DiscDate": "2024-06-03", "DiscTime": "10:00", "DiscNo": "5",
                    "DocType": q1, "CurPerType": "1Q", "CurFYEn": "2025-03-31", "Sales": "800",
                    "OP": "70", "NP": "30", "EPS": "3", "FOP": "250", "FNP": "121"}),
                (day("2024-06-04"), Date(i32::MAX)),
            ),
            (
                json!({"Code": "67580", "DiscDate": "2024-06-14", "DiscTime": "14:30", "DiscNo": "6",
                    "DocType": q1, "CurPerType": "1Q", "CurFYEn": "2025-03-31", "Sales": "500",
                    "OP": "40", "NP": "20", "EPS": "2", "FOP": "160", "FNP": "80"}),
                always,
            ),
            (
                json!({"Code": "67580", "DiscDate": "2024-06-14", "DiscTime": "14:30", "DiscNo": "7",
                    "DocType": revision, "CurFYEn": "2025-03-31", "FOP": "200", "FNP": "100"}),
                always,
            ),
            (
                json!({"Code": "99840", "DiscDate": "2024-05-15", "DiscTime": "14:30", "DiscNo": "8",
                    "DocType": revision, "CurFYEn": "2025-03-31", "FOP": "1"}),
                always,
            ),
            (
                json!({"Code": "13010", "DiscDate": "2024-06-20", "DiscTime": "10:00", "DiscNo": "9",
                    "DocType": revision, "CurFYEn": "2025-03-31", "FOP": "10"}),
                (day("2024-06-20"), day("2024-06-20")),
            ),
        ]
        .into_iter()
        .map(|(row, (first, last))| (row, first, last))
        .collect()
    }

    /// `fins/earnings-date` rows with the first and last run that sees each: the dates of
    /// the results of a quarter as published on `PubDate`. The one of 7203 on 2024-06-03 is
    /// served only from the next day's run.
    fn schedules() -> Vec<(Value, Date, Date)> {
        let always = (Date(i32::MIN), Date(i32::MAX));
        [
            (
                json!({"Code": "13010", "PubDate": "2024-04-10", "SchDate": "2024-04-26",
                    "FQName": "FY", "FYE": "0331"}),
                always,
            ),
            (
                json!({"Code": "13010", "PubDate": "2024-04-26", "SchDate": "2024-08-02",
                    "FQName": "1Q", "FYE": "0331"}),
                always,
            ),
            (
                json!({"Code": "13010", "PubDate": "2024-05-17", "SchDate": "",
                    "FQName": "1Q", "FYE": "0331"}),
                always,
            ),
            (
                json!({"Code": "72030", "PubDate": "2024-05-04", "SchDate": "2024-08-01",
                    "FQName": "1Q", "FYE": "0331"}),
                always,
            ),
            (
                json!({"Code": "72030", "PubDate": "2024-06-03", "SchDate": "2024-11-08",
                    "FQName": "2Q", "FYE": "0331"}),
                (day("2024-06-04"), Date(i32::MAX)),
            ),
        ]
        .into_iter()
        .map(|(row, (first, last))| (row, first, last))
        .collect()
    }

    /// The `fins/earnings-date` answer for rows published on `on` as the run `run` sees it.
    fn schedule_answer(on: Date, run: Date) -> Vec<u8> {
        let rows: Vec<Value> = schedules()
            .into_iter()
            .filter(|(row, first, last)| {
                row["PubDate"] == on.to_string() && (*first..=*last).contains(&run)
            })
            .map(|(row, _, _)| row)
            .collect();
        json!({ "data": rows }).to_string().into_bytes()
    }

    /// The `fins/summary` answer for disclosures on `on` as the run of session `run` sees it.
    fn summary_answer(on: Date, run: Date) -> Vec<u8> {
        let rows: Vec<Value> = summaries()
            .into_iter()
            .filter(|(row, first, last)| {
                row["DiscDate"] == on.to_string() && (*first..=*last).contains(&run)
            })
            .map(|(row, _, _)| row)
            .collect();
        json!({ "data": rows }).to_string().into_bytes()
    }

    /// Every day of `from..=to`: weekdays are sessions but for `holidays`.
    fn calendar_answer(from: Date, to: Date, holidays: &[Date]) -> Vec<u8> {
        let rows: Vec<Value> = (from.0..=to.0)
            .map(Date)
            .map(|d| {
                let session = (d.0 + 3).rem_euclid(7) < 5 && !holidays.contains(&d);
                json!({"Date": d.to_string(), "HolDiv": if session { "1" } else { "0" }})
            })
            .collect();
        json!({ "data": rows }).to_string().into_bytes()
    }

    fn fins_rows(plane: &DataPlane) -> Vec<Vec<(i32, crate::FinsRow)>> {
        let view = plane.open_view().unwrap();
        let selection = view.fins(&IDS, Date(i32::MIN + 1), Date(i32::MAX));
        (0..IDS.len())
            .map(|i| {
                selection
                    .chunks(i)
                    .flat_map(|chunk| {
                        let columns = crate::FinsColumns::new(&chunk);
                        (0..chunk.len())
                            .map(|k| (columns.session_dates[k], columns.row(k)))
                            .collect::<Vec<_>>()
                    })
                    .collect()
            })
            .collect()
    }

    /// The answers of every day of `from..=to` for [`Ingest::rebuild_fins`]; with `wrongly`,
    /// as a build that did not take the next year's operating profit forecast read them.
    fn fins_answers(from: Date, to: Date, wrongly: bool) -> FinsAnswers {
        let mut answers = FinsAnswers::new();
        for on in (from.0..=to.0).map(Date) {
            let mut summary: Value =
                serde_json::from_slice(&summary_answer(on, Date(i32::MAX))).unwrap();
            if wrongly {
                for row in summary["data"].as_array_mut().unwrap() {
                    row.as_object_mut().unwrap().remove("NxFOP");
                }
            }
            let schedule = schedule_answer(on, Date(i32::MAX));
            answers
                .add(on, summary.to_string().as_bytes(), &schedule)
                .unwrap();
        }
        answers
    }

    /// `fins` built again from the answers of every day equals what an upgrade builds from
    /// them, whatever the rows were before; the publish tells the first day that changed,
    /// and the same answers again publish nothing. With the answers of the later days only,
    /// the sessions before them keep their rows.
    #[test]
    fn fins_built_again_from_the_answers_replaces_the_rows_that_differ() {
        let (from, to) = (day("2024-04-01"), day("2024-06-28"));
        let holidays = [day("2024-04-29"), day("2024-05-03")];
        let calendar = calendar_answer(from, to, &holidays);
        let sessions: Vec<Date> = weekdays("2024-04-01", "2024-06-28")
            .into_iter()
            .filter(|d| !holidays.contains(d))
            .collect();
        let begin = |dir: &std::path::Path| {
            let plane = DataPlane::new(dir);
            let mut ingest = plane.ingest().unwrap();
            ingest.add_calendar(&calendar, from, to).unwrap();
            stage(&mut ingest, &sessions, 0.0);
            ingest.publish().unwrap();
            plane
        };

        // What an upgrade builds from the answers.
        let upgraded = tempfile::tempdir().unwrap();
        let plane = begin(upgraded.path());
        let mut manifest = plane.current_manifest().unwrap().unwrap();
        manifest.format = 3;
        let path = plane.dir().join(format!("views/{}.json", manifest.view));
        fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        plane
            .upgrade(
                |_| -> Result<Option<Vec<u8>>> { unreachable!("format 3 has margin_code") },
                |on| Ok(Some(summary_answer(on, Date(i32::MAX)))),
                |on| Ok(Some(schedule_answer(on, Date(i32::MAX)))),
            )
            .unwrap();
        let expected = fins_rows(&plane);

        // Rows as a build that read the answers wrongly left them.
        let dir = tempfile::tempdir().unwrap();
        let plane = begin(dir.path());
        let mut ingest = plane.ingest().unwrap();
        let report = ingest.rebuild_fins(fins_answers(from, to, true));
        assert_eq!(
            report,
            FinsRebuild {
                sessions: sessions.len() - 1,
                sessions_left: 1,
                disclosures: 8,
                schedules: 5,
                rows: 9,
                removed: 0,
                ignored: 1,
            }
        );
        ingest.publish().unwrap();
        let wrong = fins_rows(&plane);
        assert_ne!(wrong, expected);
        // 1301's full-year report of 04-26 and 7203's of 05-08 (in effect from 05-09).
        assert_eq!(wrong[0][1].1.numbers[10], None);
        assert_eq!(expected[0][1].1.numbers[10], Some(120.0));

        // The answers of the later days only: the sessions before them keep their rows.
        let mut ingest = plane.ingest().unwrap();
        let report = ingest.rebuild_fins(fins_answers(day("2024-05-07"), to, false));
        let left = sessions.iter().filter(|s| **s <= day("2024-05-07")).count();
        assert_eq!(
            (report.sessions, report.sessions_left),
            (sessions.len() - left, left)
        );
        let Publication::Published { rewritten_from, .. } = ingest.publish().unwrap() else {
            panic!("nothing published");
        };
        assert_eq!(rewritten_from, Some(day("2024-05-09")));
        let partly = fins_rows(&plane);
        assert_eq!(partly[0][..2], wrong[0][..2]);
        assert_eq!(partly[1], expected[1]);

        // The answers of every day: the rows an upgrade builds.
        let mut ingest = plane.ingest().unwrap();
        ingest.rebuild_fins(fins_answers(from, to, false));
        let Publication::Published { rewritten_from, .. } = ingest.publish().unwrap() else {
            panic!("nothing published");
        };
        assert_eq!(rewritten_from, Some(day("2024-04-26")));
        assert_eq!(fins_rows(&plane), expected);

        // The same answers again: nothing to publish.
        let mut ingest = plane.ingest().unwrap();
        ingest.rebuild_fins(fins_answers(from, to, false));
        assert_eq!(ingest.publish().unwrap(), Publication::Unchanged);
    }

    #[test]
    fn fins_rows_fetched_day_by_day_equal_those_of_an_upgrade() {
        let (from, to) = (day("2024-04-01"), day("2024-06-28"));
        let holidays = [day("2024-04-29"), day("2024-05-03")];
        let calendar = calendar_answer(from, to, &holidays);
        let sessions: Vec<Date> = weekdays("2024-04-01", "2024-06-28")
            .into_iter()
            .filter(|d| !holidays.contains(d))
            .collect();

        // Day by day, as the daily fetch does: each run builds its session and the one
        // before again, from the answers of every day since the session before that.
        let daily = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(daily.path());
        let mut ingest = plane.ingest().unwrap();
        ingest.add_calendar(&calendar, from, to).unwrap();
        ingest.publish().unwrap();
        for (k, &session) in sessions.iter().enumerate() {
            let previous = k.checked_sub(1).map(|j| sessions[j]);
            let before_previous = k.checked_sub(2).map(|j| sessions[j]);
            let mut steps = Vec::new();
            if let (Some(previous), Some(before_previous)) = (previous, before_previous) {
                steps.push((previous, Some(before_previous)));
            }
            steps.push((session, previous));
            let first = before_previous.or(previous).unwrap_or(from);
            let bodies: Vec<Vec<u8>> = (first.0..=session.0)
                .map(|d| summary_answer(Date(d), session))
                .collect();
            let bodies: Vec<&[u8]> = bodies.iter().map(Vec::as_slice).collect();
            let announced: Vec<Vec<u8>> = (first.0..=session.0)
                .map(|d| schedule_answer(Date(d), session))
                .collect();
            let announced: Vec<&[u8]> = announced.iter().map(Vec::as_slice).collect();
            let mut ingest = plane.ingest().unwrap();
            stage(&mut ingest, &[session], 0.0);
            let ignored = ingest.add_fins(&bodies, &announced, &steps).unwrap();
            // The unknown instrument's disclosure, in the runs that build its session.
            let unknown = [day("2024-05-15"), day("2024-05-16")].contains(&session);
            assert_eq!(ignored, usize::from(unknown), "{session}");
            let Publication::Published { rewritten_from, .. } = ingest.publish().unwrap() else {
                panic!("{session}");
            };
            // The disclosure served late, and the one withdrawn, rewrite the day before.
            let late = [day("2024-06-04"), day("2024-06-21")].contains(&session);
            assert_eq!(rewritten_from, late.then(|| previous.unwrap()), "{session}");
        }
        let fetched = fins_rows(&plane);

        // All at once by the upgrade of a view of format 3, from the final answers.
        let upgraded = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(upgraded.path());
        let mut ingest = plane.ingest().unwrap();
        ingest.add_calendar(&calendar, from, to).unwrap();
        stage(&mut ingest, &sessions, 0.0);
        ingest.publish().unwrap();
        let mut manifest = plane.current_manifest().unwrap().unwrap();
        manifest.format = 3;
        let path = plane.dir().join(format!("views/{}.json", manifest.view));
        fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let mut asked = Vec::new();
        let report = plane
            .upgrade(
                |_| -> Result<Option<Vec<u8>>> { unreachable!("format 3 has margin_code") },
                |on| {
                    asked.push(on);
                    Ok(Some(summary_answer(on, Date(i32::MAX))))
                },
                |on| Ok(Some(schedule_answer(on, Date(i32::MAX)))),
            )
            .unwrap();
        let days = (from.0..=day("2024-06-28").0).map(Date).collect::<Vec<_>>();
        assert_eq!(asked, days);
        let Upgrade::Upgraded {
            margin: None,
            fins: Some(fins),
            ..
        } = report
        else {
            panic!("{report:?}");
        };
        assert_eq!(
            fins,
            FinsUpgrade {
                days: days.len(),
                unanswered: 0,
                disclosures: 8,
                schedules: 5,
                schedules_unanswered: 0,
                rows: 9,
                ignored: 1,
                kept: 0,
            }
        );
        assert_eq!(plane.current_manifest().unwrap().unwrap().format, FORMAT);
        let built = fins_rows(&plane);
        assert_eq!(fetched, built);

        let dates = |i: usize| -> Vec<String> {
            built[i].iter().map(|(d, _)| Date(*d).to_string()).collect()
        };
        // A schedule published on a session is known that day (10:05); 14:30 the same day (the
        // close was 15:00 then); no time, on a Saturday: the next session; a schedule alone
        // makes a row.
        assert_eq!(
            dates(0),
            ["2024-04-10", "2024-04-26", "2024-05-13", "2024-05-17"]
        );
        // On a holiday: the next session; a schedule on a Saturday: the next session (05-06);
        // at 15:30: the next session; at 10:00: that day.
        assert_eq!(
            dates(1),
            ["2024-04-30", "2024-05-06", "2024-05-09", "2024-06-03"]
        );
        assert_eq!(dates(2), ["2024-06-14"]);
        let near = |a: Option<f64>, b: f64| a.is_some_and(|a| (a - b).abs() < 1e-12);
        // The full-year results over the forecast revised on the holiday.
        let fy = &built[1][2].1;
        assert!(
            near(fy.numbers[7], 0.1) && near(fy.numbers[8], -0.1),
            "{fy:?}"
        );
        // The 1Q report's forecast for the same year, revised up.
        let q1 = &built[1][3].1;
        assert_eq!(q1.period.as_deref(), Some("1Q"));
        assert!(near(q1.numbers[14], 0.1), "{q1:?}");
        // Two disclosures taking effect together: the results of the first, the forecast of
        // the second; a revision is measured against the forecast in effect before the
        // session (none here).
        let both = &built[2][0].1;
        assert_eq!(both.numbers[2], Some(20.0));
        assert_eq!(both.numbers[11], Some(100.0));
        assert_eq!(both.numbers[14], None, "{both:?}");
        // The financial position, the full year's ROE and the dividends of the full-year
        // results, and the dividend forecast (the next year's, as the earnings forecast).
        let first = &built[0][1].1;
        assert_eq!(
            first.numbers[15..21],
            [
                Some(500.0),
                Some(1000.0),
                Some(80.0),
                Some(0.1),
                Some(5.0),
                Some(6.0)
            ]
        );
        // Another full year with equity only: the pair of equity and total assets is
        // replaced, and the ROE is this year's; nothing else is stated, nothing else changes.
        let other = &built[1][2].1;
        assert_eq!(
            other.numbers[15..21],
            [Some(900.0), None, None, Some(0.1), None, None]
        );
        // A quarter states none: all stay.
        assert_eq!(built[1][3].1.numbers[15..21], other.numbers[15..21]);

        // The announced dates (1Q, 2Q, 3Q, FY) and whether a disclosure is in the row.
        let schedule = |row: &crate::FinsRow| -> ([Option<i32>; 4], f64) {
            (
                std::array::from_fn(|k| {
                    row.numbers[crate::FINS_SCHEDULE + k].map(|d| {
                        assert_eq!(d.fract(), 0.0);
                        d as i32
                    })
                }),
                row.numbers[crate::FINS_DISCLOSURE].unwrap(),
            )
        };
        let (apr26, aug2) = (day("2024-04-26").0, day("2024-08-02").0);
        // 1301: the full year's date, alone; with the disclosure of that day, a 1Q date; the
        // revision on the Monday after changes neither; the 1Q date withdrawn (undecided).
        assert_eq!(
            schedule(&built[0][0].1),
            ([None, None, None, Some(apr26)], 0.0)
        );
        assert_eq!(
            schedule(&built[0][1].1),
            ([Some(aug2), None, None, Some(apr26)], 1.0)
        );
        assert_eq!(
            schedule(&built[0][2].1),
            ([Some(aug2), None, None, Some(apr26)], 1.0)
        );
        assert_eq!(
            schedule(&built[0][3].1),
            ([None, None, None, Some(apr26)], 0.0)
        );
        // 7203: the date published on the Saturday takes effect on the Monday; it stays
        // through the disclosures after it; the 2Q date, served late, is in the row of its day.
        let (aug1, nov8) = (day("2024-08-01").0, day("2024-11-08").0);
        assert_eq!(schedule(&built[1][0].1), ([None; 4], 1.0));
        assert_eq!(
            schedule(&built[1][1].1),
            ([Some(aug1), None, None, None], 0.0)
        );
        assert_eq!(
            schedule(&built[1][2].1),
            ([Some(aug1), None, None, None], 1.0)
        );
        assert_eq!(
            schedule(&built[1][3].1),
            ([Some(aug1), Some(nov8), None, None], 1.0)
        );
        // An instrument without a schedule has none.
        assert_eq!(schedule(&built[2][0].1), ([None; 4], 1.0));
    }

    /// Rewrites the current view as format 4 wrote `fins`: without the six columns of the
    /// financial position and dividends.
    fn downgrade_fins_to_v4(plane: &DataPlane) {
        downgrade_fins(plane, 4);
    }

    /// Rewrites the current view as format `format` wrote `fins`: 4 without the six columns
    /// of the financial position and dividends, 4 and 5 without the five of the announced
    /// dates, 4 to 10 without the four of the cash flows, and all (4 to 12) without the four of
    /// the statement's own.
    fn downgrade_fins(plane: &DataPlane, format: u32) {
        let mut manifest = plane.current_manifest().unwrap().unwrap();
        let files = plane.dir().join("files");
        for meta in manifest.relations.get_mut(Fins::NAME).unwrap() {
            let batch = map_batch(&files.join(&meta.file), &Fins::schema()).unwrap();
            let dropped = match format {
                4 => 19,
                5 => 13,
                6..=10 => 8,
                _ => 4,
            };
            let columns = batch.columns()[..batch.num_columns() - dropped].to_vec();
            let before = RecordBatch::try_new(Fins::legacy_schema(format), columns).unwrap();
            meta.file = format!("v{format}-{}", meta.file);
            // A sealed Data Plane holds them sealed (formats 8 and 10).
            if let Some(key) = crate::sealed::plane_key(plane.dir()).unwrap() {
                let sealed = crate::sealed::seal(&before, &key).unwrap();
                fs::write(files.join(&meta.file), sealed).unwrap();
                continue;
            }
            let mut writer = FileWriter::try_new(
                File::create(files.join(&meta.file)).unwrap(),
                &before.schema(),
            )
            .unwrap();
            writer.write(&before).unwrap();
            writer.finish().unwrap();
        }
        manifest.format = format;
        let path = plane.dir().join(format!("views/{}.json", manifest.view));
        fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    }

    /// A view of format 4 whose `fins` rows are all built again, to none: the source serves
    /// every day from the first, and no answer holds a disclosure. The `fins` segments of
    /// format 4 must not stay in the view, which could not be opened as format 5 with them.
    #[test]
    fn an_upgrade_of_format_4_that_builds_no_fins_row_drops_the_old_segments() {
        let (from, to) = (day("2024-04-01"), day("2024-06-28"));
        let holidays = [day("2024-04-29"), day("2024-05-03")];
        let calendar = calendar_answer(from, to, &holidays);
        let sessions: Vec<Date> = weekdays("2024-04-01", "2024-06-28")
            .into_iter()
            .filter(|d| !holidays.contains(d))
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        let mut ingest = plane.ingest().unwrap();
        ingest.add_calendar(&calendar, from, to).unwrap();
        stage(&mut ingest, &sessions, 0.0);
        ingest.publish().unwrap();
        let mut manifest = plane.current_manifest().unwrap().unwrap();
        manifest.format = 3;
        let path = plane.dir().join(format!("views/{}.json", manifest.view));
        fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let unreachable =
            |_| -> Result<Option<Vec<u8>>> { unreachable!("format 3 has margin_code") };
        plane
            .upgrade(
                unreachable,
                |on| Ok(Some(summary_answer(on, Date(i32::MAX)))),
                |_| Ok(None),
            )
            .unwrap();
        assert!(fins_rows(&plane).iter().any(|rows| !rows.is_empty()));

        downgrade_fins_to_v4(&plane);
        let report = plane
            .upgrade(
                unreachable,
                |_| Ok(Some(br#"{"data": []}"#.to_vec())),
                |_| Ok(None),
            )
            .unwrap();
        let Upgrade::Upgraded {
            fins: Some(fins), ..
        } = report
        else {
            panic!("{report:?}");
        };
        assert_eq!((fins.rows, fins.kept), (0, 0));
        let manifest = plane.current_manifest().unwrap().unwrap();
        assert_eq!(manifest.format, FORMAT);
        assert!(!manifest.relations.contains_key(Fins::NAME));
        assert!(fins_rows(&plane).iter().all(Vec::is_empty));
    }

    /// A view of format 9 (and of 6 and 7, which hold `fins` the same way, 11, and of their
    /// sealed layouts 10, 8 and 12) is brought to the current format without a source: every
    /// `fins` row stays as it was, with the columns the format lacks unknown, and the view
    /// before can still be read back.
    #[test]
    fn an_upgrade_of_format_9_writes_fins_again_with_the_cash_flows_unknown() {
        let (from, to) = (day("2024-04-01"), day("2024-06-28"));
        let holidays = [day("2024-04-29"), day("2024-05-03")];
        let calendar = calendar_answer(from, to, &holidays);
        let sessions: Vec<Date> = weekdays("2024-04-01", "2024-06-28")
            .into_iter()
            .filter(|d| !holidays.contains(d))
            .collect();
        let keys = tempfile::tempdir().unwrap();
        // The key store is the process's: held to this test, and put back when it ends.
        let _scope = crate::sealed::scoped(Some(std::sync::Arc::new(
            crate::sealed::FileKeys::new(keys.path()),
        )));
        for format in [6, 7, 9, 8, 10, 11, 12] {
            let sealed = format % 2 == 0 && format > 6;
            let dir = tempfile::tempdir().unwrap();
            let plane = DataPlane::new(dir.path());
            if sealed {
                plane.seal(true).unwrap();
            }
            let mut ingest = plane.ingest().unwrap();
            ingest.add_calendar(&calendar, from, to).unwrap();
            stage(&mut ingest, &sessions, 0.0);
            ingest.publish().unwrap();
            let mut manifest = plane.current_manifest().unwrap().unwrap();
            manifest.format = 3;
            let path = plane.dir().join(format!("views/{}.json", manifest.view));
            fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
            let unreachable = |_| -> Result<Option<Vec<u8>>> { unreachable!("asks no source") };
            plane
                .upgrade(
                    unreachable,
                    |on| Ok(Some(summary_answer(on, Date(i32::MAX)))),
                    |_| Ok(None),
                )
                .unwrap();
            let before = fins_rows(&plane);
            let stated = [Some(70.0), Some(-30.0), None, Some(150.0)];
            assert!(before.iter().flatten().any(|(_, row)| row.numbers
                [crate::FINS_CASH_FLOWS..crate::FINS_STATEMENT]
                == stated));
            downgrade_fins(&plane, format);
            assert!(matches!(plane.open_view(), Err(Error::Outdated)));
            let number = plane.current_manifest().unwrap().unwrap().view;

            let report = plane
                .upgrade(unreachable, unreachable, unreachable)
                .unwrap();
            assert_eq!(
                report,
                Upgrade::Upgraded {
                    view: number + 1,
                    margin: None,
                    fins: None
                }
            );
            let manifest = plane.current_manifest().unwrap().unwrap();
            assert_eq!(manifest.format, if sealed { SEALED_FORMAT } else { FORMAT });
            for meta in &manifest.relations[Fins::NAME] {
                let file = File::open(plane.dir().join("files").join(&meta.file)).unwrap();
                assert_eq!(crate::sealed::is_sealed(&file).unwrap(), sealed);
            }
            let after = fins_rows(&plane);
            assert_eq!(after.len(), before.len());
            for (after, before) in after.iter().flatten().zip(before.iter().flatten()) {
                let mut expected = before.clone();
                // What the format lacks is unknown: the statement's columns of every format
                // before 13, and the cash flows too before 11.
                let lacks = if format >= 11 {
                    crate::FINS_STATEMENT
                } else {
                    crate::FINS_CASH_FLOWS
                };
                expected.1.numbers[lacks..].fill(None);
                assert_eq!(after, &expected, "format {format}");
            }
            // The view before is still there with its files until the next publish.
            assert!(plane.dir().join(format!("views/{number}.json")).is_file());
            assert_eq!(
                plane
                    .upgrade(unreachable, unreachable, unreachable)
                    .unwrap(),
                Upgrade::Unchanged
            );
        }
    }

    #[test]
    fn an_upgrade_of_format_4_keeps_the_fins_rows_of_days_the_source_no_longer_serves() {
        let (from, to) = (day("2024-04-01"), day("2024-06-28"));
        let holidays = [day("2024-04-29"), day("2024-05-03")];
        let calendar = calendar_answer(from, to, &holidays);
        let sessions: Vec<Date> = weekdays("2024-04-01", "2024-06-28")
            .into_iter()
            .filter(|d| !holidays.contains(d))
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        let mut ingest = plane.ingest().unwrap();
        ingest.add_calendar(&calendar, from, to).unwrap();
        stage(&mut ingest, &sessions, 0.0);
        ingest.publish().unwrap();
        let mut manifest = plane.current_manifest().unwrap().unwrap();
        manifest.format = 3;
        let path = plane.dir().join(format!("views/{}.json", manifest.view));
        fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let unreachable =
            |_| -> Result<Option<Vec<u8>>> { unreachable!("format 3 has margin_code") };
        plane
            .upgrade(
                unreachable,
                |on| Ok(Some(summary_answer(on, Date(i32::MAX)))),
                |_| Ok(None),
            )
            .unwrap();
        let full = fins_rows(&plane);

        // The source serves only the days from 2024-05-01 (a Wednesday, a session).
        downgrade_fins_to_v4(&plane);
        let served_from = day("2024-05-01");
        let mut asked = Vec::new();
        let report = plane
            .upgrade(
                unreachable,
                |on| {
                    asked.push(on);
                    Ok((on >= served_from).then(|| summary_answer(on, Date(i32::MAX))))
                },
                |_| Ok(None),
            )
            .unwrap();
        let Upgrade::Upgraded {
            fins: Some(fins), ..
        } = report
        else {
            panic!("{report:?}");
        };
        let head = (served_from.0 - from.0) as usize;
        assert_eq!(fins.unanswered, head);
        // The rows through the first session on 2024-05-01 or after are kept.
        let kept = full
            .iter()
            .flatten()
            .filter(|(session, _)| *session <= served_from.0)
            .count();
        assert_eq!(fins.kept, kept);
        assert!(kept > 0);
        let built = fins_rows(&plane);
        assert_eq!(built.len(), full.len());
        for (built, full) in built.iter().zip(&full) {
            assert_eq!(
                built.iter().map(|(session, _)| session).collect::<Vec<_>>(),
                full.iter().map(|(session, _)| session).collect::<Vec<_>>()
            );
            for ((session, built), (_, full)) in built.iter().zip(full) {
                // What format 4 held stays, in the kept rows and the ones built after them.
                assert_eq!(built.period, full.period, "{session}");
                assert_eq!(built.numbers[..15], full.numbers[..15], "{session}");
                if *session <= served_from.0 {
                    // The disclosures of the unserved days cannot tell the new columns.
                    assert_eq!(built.numbers[15..21], [None; 6], "{session}");
                }
                // No announced date, and every row is a disclosure's.
                assert_eq!(built.numbers[21..25], [None; 4], "{session}");
                assert_eq!(built.numbers[25], Some(1.0), "{session}");
            }
        }
        // A full-year statement served after the head states its position.
        let after = &built[1]
            .iter()
            .find(|(s, _)| *s == day("2024-05-09").0)
            .unwrap()
            .1;
        assert_eq!(after.numbers[15], Some(900.0));
    }

    /// A view of format 5 is upgraded with the announced dates of its days: what format 5
    /// held stays, the rows built after the kept ones carry the dates, and the days the
    /// source no longer serves hold none.
    #[test]
    fn an_upgrade_of_format_5_adds_the_announced_dates_to_the_fins_rows() {
        let (from, to) = (day("2024-04-01"), day("2024-06-28"));
        let holidays = [day("2024-04-29"), day("2024-05-03")];
        let calendar = calendar_answer(from, to, &holidays);
        let sessions: Vec<Date> = weekdays("2024-04-01", "2024-06-28")
            .into_iter()
            .filter(|d| !holidays.contains(d))
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        let mut ingest = plane.ingest().unwrap();
        ingest.add_calendar(&calendar, from, to).unwrap();
        stage(&mut ingest, &sessions, 0.0);
        ingest.publish().unwrap();
        let mut manifest = plane.current_manifest().unwrap().unwrap();
        manifest.format = 3;
        let path = plane.dir().join(format!("views/{}.json", manifest.view));
        fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let unreachable =
            |_| -> Result<Option<Vec<u8>>> { unreachable!("format 3 has margin_code") };
        let summary = |on| Ok(Some(summary_answer(on, Date(i32::MAX))));
        plane.upgrade(unreachable, summary, |_| Ok(None)).unwrap();
        let without = fins_rows(&plane);

        downgrade_fins(&plane, 5);
        // The summaries are served from 2024-05-01 and the schedules from 2024-04-20 (all of
        // the fixtures that are published after it).
        let served_from = day("2024-05-01");
        let report = plane
            .upgrade(
                unreachable,
                |on| Ok((on >= served_from).then(|| summary_answer(on, Date(i32::MAX)))),
                |on| Ok((on >= day("2024-04-20")).then(|| schedule_answer(on, Date(i32::MAX)))),
            )
            .unwrap();
        let Upgrade::Upgraded {
            fins: Some(fins), ..
        } = report
        else {
            panic!("{report:?}");
        };
        assert_eq!(fins.schedules, 4);
        assert_eq!(plane.current_manifest().unwrap().unwrap().format, FORMAT);
        let built = fins_rows(&plane);
        // What format 5 held stays in every row (the dates add rows for the days of their own).
        for (built, without) in built.iter().zip(&without) {
            for (session, row) in without {
                let now = built.iter().find(|(s, _)| s == session).unwrap();
                assert_eq!(now.1.numbers[..21], row.numbers[..21], "{session}");
            }
        }
        // A kept row has no date; the one of the Saturday is in the Monday's row of 7203.
        let monday = built[1].iter().find(|(s, _)| *s == day("2024-05-06").0);
        assert_eq!(
            monday.unwrap().1.numbers[crate::FINS_SCHEDULE],
            Some(day("2024-08-01").0 as f64)
        );
        let kept = built[0]
            .iter()
            .find(|(s, _)| *s == day("2024-04-26").0)
            .unwrap();
        assert_eq!(
            kept.1.numbers[crate::FINS_SCHEDULE..crate::FINS_DISCLOSURE],
            [None; 4]
        );
    }
    const USD_JPY: &str = crate::FX_PAIRS[0];

    fn minute(text: &str, minute_of_day: i64) -> i64 {
        (i64::from(day(text).0) * 1440 + minute_of_day) * FX_MINUTE_MICROS
    }

    fn fx_bar(open_time: i64, level: f64) -> FxBar {
        FxBar {
            open_time,
            bid: [level, level + 0.02, level - 0.02, level + 0.01],
            ask: [level + 0.002, level + 0.022, level - 0.018, level + 0.012],
        }
    }

    fn fx_rows(view: &View, from: i64, to: i64) -> Vec<FxBar> {
        let mut rows = Vec::new();
        for chunk in view.fx_bars_m1(USD_JPY, from, to) {
            let columns = crate::FxBarColumns::new(&chunk);
            for (i, open_time) in columns.open_times.iter().enumerate() {
                rows.push(FxBar {
                    open_time: *open_time,
                    bid: columns.bid.map(|column| column[i]),
                    ask: columns.ask.map(|column| column[i]),
                });
            }
        }
        rows
    }

    /// The level at an instant is the mid of the open of the bar beginning there, or of the
    /// close of the last bar beginning in the minutes before it, whichever file holds it.
    #[test]
    fn fx_levels_are_the_mid_at_an_instant_or_just_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        publish(&plane, &weekdays("2024-01-29", "2024-02-05"), 0.0);
        // 23:57 of January's last day (its file), then 00:02 and 00:03 of February's first.
        let bars = [
            fx_bar(minute("2024-01-31", 23 * 60 + 57), 146.0),
            fx_bar(minute("2024-02-01", 2), 147.0),
            fx_bar(minute("2024-02-01", 3), 148.0),
        ];
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars(USD_JPY, &bars).unwrap();
        ingest.publish().unwrap();
        let view = plane.open(true).unwrap();
        let at = |m: i64| minute("2024-02-01", m);
        let within = 5 * crate::FX_MINUTE_MICROS;
        let mid = |bar: &FxBar, value: usize| (bar.bid[value] + bar.ask[value]) / 2.0;
        assert_eq!(
            view.fx_levels(
                USD_JPY,
                &[at(-4), at(0), at(2), at(3), at(8), at(9)],
                within
            ),
            [
                // Before the first bar; the close of January's bar, 3 minutes before.
                None,
                Some(mid(&bars[0], 3)),
                // January's bar is exactly 5 minutes before, and the bar at the instant wins.
                Some(mid(&bars[1], 0)),
                Some(mid(&bars[2], 0)),
                // The close of the 00:03 bar, 5 minutes before; nothing 6 minutes after it.
                Some(mid(&bars[2], 3)),
                None,
            ]
        );
        assert_eq!(view.fx_levels(USD_JPY, &[], within), []);
        assert_eq!(view.fx_levels("XXX_YYY", &[at(2)], within), [None]);
    }

    /// Minutes given as a tail count as if the view held them, for every frame: the bars are
    /// those of a view that holds them all. A tail minute the view holds, or one before a
    /// minute it holds, is not used.
    #[test]
    fn fx_bars_with_a_tail_are_the_bars_of_a_view_that_holds_the_tail() {
        use crate::FxFrame;
        let minutes: Vec<i64> = (0..7)
            .chain(10..12)
            .chain([20 * 60 + 59, 21 * 60])
            .collect();
        let bar_at = |m: i64| fx_bar(minute("2024-02-01", m), 146.0 + m as f64 * 0.01);
        let all: Vec<FxBar> = minutes.iter().map(|m| bar_at(*m)).collect();
        let view_of = |bars: &[FxBar]| {
            let dir = tempfile::tempdir().unwrap();
            let plane = DataPlane::new(dir.path());
            publish(&plane, &weekdays("2024-01-29", "2024-02-05"), 0.0);
            let mut ingest = plane.ingest().unwrap();
            ingest.add_fx_bars(USD_JPY, bars).unwrap();
            ingest.publish().unwrap();
            (plane.open(true).unwrap(), dir)
        };
        let (whole, _a) = view_of(&all);
        for held in [1, 5, 8, 10] {
            let (part, _b) = view_of(&all[..held]);
            // The tail overlaps the view by two minutes, with other values there.
            let mut tail: Vec<FxBar> = all[held.saturating_sub(2)..].to_vec();
            for wrong in tail.iter_mut().take(2.min(held)) {
                wrong.bid[1] += 9.0;
            }
            for frame in FxFrame::ALL {
                for day_start in [0, 21 * 60 * FX_MINUTE_MICROS] {
                    assert_eq!(
                        part.fx_bars_with_tail(
                            USD_JPY,
                            frame,
                            i64::MIN,
                            i64::MAX,
                            day_start,
                            &tail
                        ),
                        whole.fx_bars(USD_JPY, frame, i64::MIN, i64::MAX, day_start),
                        "{held} held, {}",
                        frame.name()
                    );
                }
            }
            // A period: only the bars that begin in it.
            let (from, to) = (minute("2024-02-01", 3), minute("2024-02-01", 11));
            assert_eq!(
                part.fx_bars_with_tail(USD_JPY, FxFrame::M5, from, to, 0, &tail),
                whole.fx_bars(USD_JPY, FxFrame::M5, from, to, 0)
            );
        }
        assert!(
            whole
                .fx_bars_with_tail("XXX_YYY", FxFrame::M1, i64::MIN, i64::MAX, 0, &all)
                .is_empty()
        );
    }

    /// The bars kept by segment file are the bars made of the rows one by one: over two
    /// months with a bar that lies in both, read twice, after a month is written again, cut
    /// by `until`, and with a tail.
    #[test]
    fn fx_bars_kept_by_segment_are_the_bars_made_of_the_rows_one_by_one() {
        use crate::{FxBars, FxFrame, FxTail};
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        publish(&plane, &weekdays("2024-01-29", "2024-02-05"), 0.0);
        let bar_at = |m: i64| fx_bar(minute("2024-02-01", m), 146.0 + (m * 7 % 5) as f64 * 0.01);
        let add = |minutes: std::ops::Range<i64>| {
            let bars: Vec<FxBar> = minutes.map(bar_at).collect();
            let mut ingest = plane.ingest().unwrap();
            ingest.add_fx_bars(USD_JPY, &bars).unwrap();
            ingest.publish().unwrap();
        };
        // Made of the rows alone, as the frame says, without the view's own bars.
        let plain = |rows: &[FxBar], frame: FxFrame, day_start: i64| {
            let mut bars = FxBars::default();
            for row in rows {
                let bar = frame.bar_of(row.open_time, day_start);
                if bars.open_times.last() == Some(&bar) {
                    let last = bars.len() - 1;
                    for (side, source) in [(&mut bars.bid, &row.bid), (&mut bars.ask, &row.ask)] {
                        side[1][last] = side[1][last].max(source[1]);
                        side[2][last] = side[2][last].min(source[2]);
                        side[3][last] = source[3];
                    }
                    bars.minutes[last] += 1;
                } else {
                    bars.open_times.push(bar);
                    for value in 0..4 {
                        bars.bid[value].push(row.bid[value]);
                        bars.ask[value].push(row.ask[value]);
                    }
                    bars.minutes.push(1);
                }
            }
            bars
        };
        let check = |tail: &[FxBar]| {
            let view = plane.open(true).unwrap();
            let held = fx_rows(&view, i64::MIN, i64::MAX);
            for frame in FxFrame::ALL {
                for day_start in [0, 2 * FX_MINUTE_MICROS, 21 * 60 * FX_MINUTE_MICROS] {
                    for until in [i64::MAX, minute("2024-02-01", 1), minute("2024-01-31", 0)] {
                        let rows: Vec<FxBar> = held
                            .iter()
                            .chain(tail)
                            .filter(|row| row.open_time < until)
                            .cloned()
                            .collect();
                        // Twice: made, then kept. And both ways of reading the files: from
                        // the view's mapping, and from a mapping of the read's own (a long
                        // read's way), with the bars made again.
                        let ways = [
                            (None, false),
                            (None, false),
                            (Some(0), true),
                            (Some(0), false),
                        ];
                        for (apart, again) in ways {
                            crate::fx_frame::APART_BYTES_HERE.set(apart);
                            if again {
                                crate::fx_frame::forget_kept();
                            }
                            assert_eq!(
                                view.fx_bars_with_tail_until(
                                    USD_JPY,
                                    frame,
                                    i64::MIN,
                                    i64::MAX,
                                    day_start,
                                    FxTail {
                                        minutes: tail,
                                        until
                                    }
                                ),
                                plain(&rows, frame, day_start),
                                "{} from {day_start} until {until}",
                                frame.name()
                            );
                        }
                        crate::fx_frame::APART_BYTES_HERE.set(None);
                    }
                }
            }
        };
        // The last minutes of January and the first of February: a 5-minute bar that begins
        // two minutes before the hour lies in both months' files.
        add(-8..4);
        check(&[]);
        check(&[bar_at(4), bar_at(5), bar_at(9)]);
        // February's file is written again with more minutes; January's is the same file.
        add(4..13);
        check(&[]);
        check(&[bar_at(13), bar_at(20)]);
    }

    /// The bars of the frames made ahead are in files beside the derived store once the
    /// 1-minute rows are published: a read takes them from there and gives what it gives
    /// without them, a read that finds no file that reads back makes its bars of the rows
    /// and writes nothing, the next publish makes such a file again, and the files of a
    /// month written again go with the month's old file.
    #[test]
    fn fx_bars_made_ahead_are_the_bars_a_read_makes() {
        use crate::{FxFrame, FxTail};
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        publish(&plane, &weekdays("2024-01-29", "2024-02-05"), 0.0);
        let bar_at = |m: i64| fx_bar(minute("2024-02-01", m), 146.0 + (m * 7 % 5) as f64 * 0.01);
        let add = |minutes: std::ops::Range<i64>| {
            let bars: Vec<FxBar> = minutes.map(bar_at).collect();
            let mut ingest = plane.ingest().unwrap();
            ingest.add_fx_bars(USD_JPY, &bars).unwrap();
            ingest
                .add_fx_bars("EUR_JPY", &bars[..bars.len() / 2])
                .unwrap();
            ingest.publish().unwrap();
        };
        let frames = dir.path().join("derived").join(crate::fx_frames::DIR);
        let files = || {
            let mut names: Vec<String> = fs::read_dir(&frames)
                .map(|entries| {
                    entries
                        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            names
        };
        let read = |view: &crate::View, pair: &str, frame: FxFrame, day_start: i64| {
            crate::fx_frame::forget_kept();
            view.fx_bars_with_tail_until(
                pair,
                frame,
                i64::MIN,
                i64::MAX,
                day_start,
                FxTail {
                    minutes: &[],
                    until: i64::MAX,
                },
            )
        };
        let same = || {
            let view = plane.open(true).unwrap();
            let mut without = plane.open(true).unwrap();
            without.set_derived_root(None);
            for pair in [USD_JPY, "EUR_JPY", "GBP_JPY"] {
                for frame in FxFrame::ALL {
                    for day_start in [0, 2 * FX_MINUTE_MICROS, 21 * 60 * FX_MINUTE_MICROS] {
                        let plain = read(&without, pair, frame, day_start);
                        assert_eq!(
                            read(&view, pair, frame, day_start),
                            plain,
                            "{pair} {} from {day_start}",
                            frame.name()
                        );
                        assert_eq!(plain.is_empty(), pair == "GBP_JPY");
                        // Where the files hold them, the same bars file after file.
                        if let Some(runs) = view.fx_bars_made_ahead(pair, frame, day_start) {
                            let mut there = crate::FxBars::default();
                            for run in runs {
                                there.open_times.extend_from_slice(run.open_times);
                                there.minutes.extend_from_slice(run.minutes);
                                for value in 0..4 {
                                    there.bid[value].extend_from_slice(run.bid[value]);
                                    there.ask[value].extend_from_slice(run.ask[value]);
                                }
                            }
                            assert_eq!(there, plain, "{pair} {} in place", frame.name());
                        }
                    }
                }
            }
        };
        // Two months' files, three frames each.
        add(-130..70);
        let first = files();
        assert_eq!(first.len(), 6, "{first:?}");
        assert!(first.iter().all(|name| {
            [".m5", ".m15", ".h1"]
                .iter()
                .any(|frame| name.ends_with(frame))
        }));
        same();
        assert_eq!(files(), first);
        let whole = plane.open(true).unwrap();
        assert!(whole.fx_bars_made_ahead(USD_JPY, FxFrame::H1, 0).is_some());
        assert!(
            whole
                .fx_bars_made_ahead(USD_JPY, FxFrame::H1, FX_MINUTE_MICROS)
                .is_none()
        );
        assert!(whole.fx_bars_made_ahead(USD_JPY, FxFrame::H4, 0).is_none());
        drop(whole);
        // A file cut short, one of another Data Plane's and one gone: a read makes the
        // bars of the rows and leaves the files as they are.
        let bytes = fs::read(frames.join(&first[0])).unwrap();
        fs::write(frames.join(&first[0]), &bytes[..bytes.len() - 4]).unwrap();
        let mut other = fs::read(frames.join(&first[1])).unwrap();
        other[32] ^= 1;
        fs::write(frames.join(&first[1]), &other).unwrap();
        fs::remove_file(frames.join(&first[2])).unwrap();
        same();
        assert_eq!(files().len(), 5);
        assert_eq!(
            fs::read(frames.join(&first[0])).unwrap().len(),
            bytes.len() - 4
        );
        assert_eq!(fs::read(frames.join(&first[1])).unwrap(), other);
        let broken = plane.open(true).unwrap();
        assert!(
            FxFrame::ALL
                .into_iter()
                .filter(|frame| broken.fx_bars_made_ahead(USD_JPY, *frame, 0).is_some())
                .count()
                == 0
        );
        drop(broken);
        // February's file is written again with more minutes: its bars' files are new
        // ones, January's stay.
        add(70..200);
        let second = files();
        assert_eq!(second.len(), 6, "{second:?}");
        assert_eq!(
            second.iter().filter(|name| first.contains(name)).count(),
            3,
            "{first:?} {second:?}"
        );
        // The publish made again what did not read back of the month that stayed.
        if second.contains(&first[0]) {
            assert_eq!(fs::read(frames.join(&first[0])).unwrap(), bytes);
        }
        same();
    }

    /// A publish while a view holds the files of the bars made ahead mapped goes through,
    /// and the view reads on what it mapped: where a mapped file cannot be removed
    /// (Windows) the files of the month written again stay until a publish after the view
    /// is closed, and then they go.
    #[test]
    fn a_publish_goes_through_while_a_view_holds_the_bars_made_ahead() {
        use crate::FxFrame;
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        publish(&plane, &weekdays("2024-01-29", "2024-02-05"), 0.0);
        let add = |minutes: std::ops::Range<i64>| {
            let bars: Vec<FxBar> = minutes
                .map(|m| fx_bar(minute("2024-02-01", m), 146.0 + (m % 7) as f64 * 0.01))
                .collect();
            let mut ingest = plane.ingest().unwrap();
            ingest.add_fx_bars(USD_JPY, &bars).unwrap();
            ingest.publish().unwrap();
        };
        let frames = dir.path().join("derived").join(crate::fx_frames::DIR);
        let files = || fs::read_dir(&frames).unwrap().count();
        add(-130..70);
        assert_eq!(files(), 6);
        let view = plane.open(true).unwrap();
        let held = |view: &crate::View| -> Vec<i64> {
            view.fx_bars_made_ahead(USD_JPY, FxFrame::M5, 0)
                .unwrap()
                .iter()
                .flat_map(|run| run.open_times.to_vec())
                .collect()
        };
        let before = held(&view);
        assert_eq!(before.len(), 40);
        // February is written again while the view holds its files mapped.
        add(70..200);
        assert!((6..=9).contains(&files()), "{}", files());
        assert_eq!(held(&view), before);
        let after = plane.open(true).unwrap();
        assert_eq!(held(&after).len(), 66);
        drop(view);
        drop(after);
        // With no view open the next publish leaves only the files of the view's months.
        add(200..210);
        assert_eq!(files(), 6);
    }

    /// The bars of a longer frame are made of the minutes inside them when they are read: the
    /// first open, the highest high, the lowest low, the last close; a bar with no minute is
    /// not there, and a period gives the bars that begin in it, whole.
    #[test]
    fn fx_bars_of_a_longer_frame_are_made_of_the_minutes_inside_them() {
        use crate::FxFrame;
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        publish(&plane, &weekdays("2024-01-29", "2024-02-05"), 0.0);
        // Minutes 0..=6 and 10..=11 of 2024-02-01 (UTC), then minute 20:59 and 21:00.
        let minutes: Vec<i64> = (0..7)
            .chain(10..12)
            .chain([20 * 60 + 59, 21 * 60])
            .collect();
        let bars: Vec<FxBar> = minutes
            .iter()
            .map(|m| fx_bar(minute("2024-02-01", *m), 146.0 + *m as f64 * 0.01))
            .collect();
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars(USD_JPY, &bars).unwrap();
        ingest.publish().unwrap();
        let view = plane.open(true).unwrap();
        let at = |m: i64| minute("2024-02-01", m);

        let m1 = view.fx_bars(USD_JPY, FxFrame::M1, i64::MIN, i64::MAX, 0);
        assert_eq!(
            m1.open_times,
            minutes.iter().map(|m| at(*m)).collect::<Vec<_>>()
        );
        assert!(m1.minutes.iter().all(|n| *n == 1));
        assert_eq!(m1.bid[3][0], bars[0].bid[3]);

        let m5 = view.fx_bars(USD_JPY, FxFrame::M5, i64::MIN, i64::MAX, 0);
        // 00:00 (5 minutes), 00:05 (2), 00:10 (2), 20:55 (1), 21:00 (1): no bar at 00:15.
        assert_eq!(
            m5.open_times,
            [at(0), at(5), at(10), at(20 * 60 + 55), at(21 * 60)]
        );
        assert_eq!(m5.minutes, [5, 2, 2, 1, 1]);
        let level = |m: i64| 146.0 + m as f64 * 0.01;
        assert_eq!(m5.bid[0][0], level(0));
        assert_eq!(m5.bid[1][0], level(4) + 0.02);
        assert_eq!(m5.bid[2][0], level(0) - 0.02);
        assert_eq!(m5.bid[3][0], level(4) + 0.01);
        assert_eq!(m5.ask[0][1], level(5) + 0.002);
        assert_eq!(m5.ask[3][1], level(6) + 0.012);

        // A day beginning at 21:00 UTC: the minute 20:59 ends one day, 21:00 begins the next.
        let day_start = 21 * 60 * FX_MINUTE_MICROS;
        let d1 = view.fx_bars(USD_JPY, FxFrame::D1, i64::MIN, i64::MAX, day_start);
        assert_eq!(d1.open_times, [at(21 * 60) - 86_400_000_000, at(21 * 60)]);
        assert_eq!(d1.minutes, [10, 1]);
        assert_eq!(d1.bid[3][0], level(20 * 60 + 59) + 0.01);
        // With the day beginning at 00:00 UTC, they are one day.
        assert_eq!(
            view.fx_bars(USD_JPY, FxFrame::D1, i64::MIN, i64::MAX, 0)
                .minutes,
            [11]
        );

        // A period gives the bars that begin in it, each whole: 00:03..00:11 holds the bars
        // of 00:05 and 00:10 (not the one of 00:00), and 00:10 has both its minutes.
        let part = view.fx_bars(USD_JPY, FxFrame::M5, at(3), at(11), 0);
        assert_eq!(part.open_times, [at(5), at(10)]);
        assert_eq!(part.minutes, [2, 2]);
        assert!(
            view.fx_bars(USD_JPY, FxFrame::M5, at(11), at(11), 0)
                .is_empty()
        );
        assert!(
            view.fx_bars("XXX_YYY", FxFrame::M5, i64::MIN, i64::MAX, 0)
                .is_empty()
        );
    }

    /// 1-minute bars are published by UTC month, read back by pair and time, appended to
    /// without touching an earlier month's file, and a publish of them rewrites no session:
    /// the relations of the equities are the same files, and no change is recorded.
    #[test]
    fn fx_minute_bars_are_published_by_utc_month_and_leave_the_other_relations_as_they_are() {
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        let days = weekdays("2024-01-29", "2024-03-05");
        publish(&plane, &days, 0.0);
        let equities = read_all(&plane, "2024-01-01", "2024-03-31");
        let before = plane.current_manifest().unwrap().unwrap();

        // The last minutes of January and the first of February (UTC), out of order.
        let mut bars: Vec<FxBar> = (-3..4)
            .map(|i| fx_bar(minute("2024-02-01", i), 146.0 + i as f64 * 0.01))
            .collect();
        bars.reverse();
        let mut ingest = plane.ingest().unwrap();
        let staged = ingest.add_fx_bars(USD_JPY, &bars).unwrap();
        assert_eq!((staged.rows, staged.crossed), (7, 0));
        let published = ingest.publish().unwrap();
        // Days on or before the last session changed, and still no session is rewritten.
        assert!(matches!(
            published,
            Publication::Published {
                rewritten_from: None,
                ..
            }
        ));
        let after = plane.current_manifest().unwrap().unwrap();
        for (relation, metas) in &before.relations {
            assert_eq!(after.relations.get(relation), Some(metas), "{relation}");
        }
        assert_eq!(read_all(&plane, "2024-01-01", "2024-03-31"), equities);
        let segments = &after.relations[FxBarM1::NAME];
        assert_eq!(
            segments.iter().map(|m| m.rows).collect::<Vec<_>>(),
            vec![3, 4]
        );
        assert_eq!(segments[0].max_date, day("2024-01-31"));
        assert_eq!(segments[1].min_date, day("2024-02-01"));
        // A new row is not a change of a published value: the change log has nothing of it.
        assert_eq!(after.change_log_len, before.change_log_len);

        let view = plane.open(true).unwrap();
        bars.reverse();
        assert_eq!(fx_rows(&view, i64::MIN, i64::MAX), bars);
        // `from..to` is half open, and spans the two months' segments.
        assert_eq!(
            fx_rows(&view, bars[1].open_time, bars[5].open_time),
            bars[1..5]
        );
        assert!(view.fx_bars_m1("EUR_JPY", i64::MIN, i64::MAX).is_empty());
        assert_eq!(
            view.fx_bar_m1_coverage(),
            Some((7, day("2024-01-31"), day("2024-02-01")))
        );
        drop(view);

        // The same bars again publish nothing; later minutes of February keep January's file.
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars(USD_JPY, &bars).unwrap();
        assert_eq!(ingest.publish().unwrap(), Publication::Unchanged);
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_fx_bars(USD_JPY, &[fx_bar(minute("2024-02-01", 4), 146.2)])
            .unwrap();
        ingest.publish().unwrap();
        let appended = plane.current_manifest().unwrap().unwrap();
        let fx = &appended.relations[FxBarM1::NAME];
        assert_eq!(fx[0], segments[0]);
        assert_eq!(fx[1].rows, 5);

        // A minute stated again with another price replaces the row, and the log says so.
        let mut revised = fx_bar(minute("2024-02-01", 0), 146.0);
        revised.ask[3] = 146.5;
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars(USD_JPY, &[revised]).unwrap();
        assert!(matches!(
            ingest.publish().unwrap(),
            Publication::Published {
                rewritten_from: None,
                ..
            }
        ));
        let log = fs::read_to_string(plane.change_log_path()).unwrap();
        let entry: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
        assert_eq!(entry["relation"], "fx_bar_m1");
        assert_eq!(
            entry["key"],
            json!({"pair": "USD_JPY", "open_time": revised.open_time})
        );
        assert_eq!(entry["changed"], json!(["ask_close"]));
        let view = plane.open(true).unwrap();
        assert_eq!(
            fx_rows(&view, revised.open_time, revised.open_time + 1),
            [revised]
        );
        assert_eq!(read_all(&plane, "2024-01-01", "2024-03-31"), equities);
    }

    fn crypto_bar(open_time: i64, level: f64) -> CryptoBar {
        CryptoBar {
            open_time,
            prices: [level, level + 3.0, level - 2.0, level + 1.0],
            volume: 0.25,
        }
    }

    fn crypto_rows(view: &View, symbol: &str, from: i64, to: i64) -> Vec<CryptoBar> {
        let mut rows = Vec::new();
        for chunk in view.crypto_bars_m1(symbol, from, to) {
            let columns = crate::CryptoBarColumns::new(&chunk);
            for i in 0..columns.open_times.len() {
                rows.push(CryptoBar {
                    open_time: columns.open_times[i],
                    prices: columns.prices.map(|column| column[i]),
                    volume: columns.volume[i],
                });
            }
        }
        rows
    }

    /// The 1-minute bars of the crypto assets are published by UTC month and read back by
    /// symbol and time, beside the currency pairs' and the equities', which stay the files
    /// they were; a publish of them rewrites no session and records no change.
    #[test]
    fn crypto_minute_bars_are_published_by_utc_month_beside_the_other_relations() {
        const BTC: &str = crate::CRYPTO_SYMBOLS[0];
        const XRP: &str = crate::CRYPTO_SYMBOLS[2];
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        let days = weekdays("2024-01-29", "2024-03-05");
        publish(&plane, &days, 0.0);
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_fx_bars(USD_JPY, &[fx_bar(minute("2024-02-01", 0), 146.0)])
            .unwrap();
        ingest.publish().unwrap();
        let equities = read_all(&plane, "2024-01-01", "2024-03-31");
        let before = plane.current_manifest().unwrap().unwrap();

        // The last minutes of January and the first of February (UTC), out of order; a
        // Saturday's and a Sunday's minutes are minutes like the others.
        let mut bars: Vec<CryptoBar> = (-3..4)
            .map(|i| crypto_bar(minute("2024-02-01", i), 6_000_000.0 + i as f64))
            .collect();
        bars.reverse();
        let weekend = [
            crypto_bar(minute("2024-02-03", 600), 70.0),
            CryptoBar {
                volume: 0.0,
                ..crypto_bar(minute("2024-02-04", 600), 71.0)
            },
        ];
        let mut ingest = plane.ingest().unwrap();
        let staged = ingest.add_crypto_bars(BTC, &bars).unwrap();
        assert_eq!((staged.rows, staged.untraded), (7, 0));
        let staged = ingest.add_crypto_bars(XRP, &weekend).unwrap();
        assert_eq!((staged.rows, staged.untraded), (2, 1));
        assert!(matches!(
            ingest.publish().unwrap(),
            Publication::Published {
                rewritten_from: None,
                ..
            }
        ));
        let after = plane.current_manifest().unwrap().unwrap();
        for (relation, metas) in &before.relations {
            assert_eq!(after.relations.get(relation), Some(metas), "{relation}");
        }
        assert_eq!(read_all(&plane, "2024-01-01", "2024-03-31"), equities);
        let segments = &after.relations[CryptoBarM1::NAME];
        assert_eq!(
            segments.iter().map(|m| m.rows).collect::<Vec<_>>(),
            vec![3, 6]
        );
        assert_eq!(segments[0].max_date, day("2024-01-31"));
        assert_eq!(segments[1].min_date, day("2024-02-01"));
        assert_eq!(after.change_log_len, before.change_log_len);

        let view = plane.open(true).unwrap();
        bars.reverse();
        assert_eq!(crypto_rows(&view, BTC, i64::MIN, i64::MAX), bars);
        // `from..to` is half open, and spans the two months' segments.
        assert_eq!(
            crypto_rows(&view, BTC, bars[1].open_time, bars[5].open_time),
            bars[1..5]
        );
        assert_eq!(crypto_rows(&view, XRP, i64::MIN, i64::MAX), weekend);
        assert!(
            view.crypto_bars_m1("ETH_JPY", i64::MIN, i64::MAX)
                .is_empty()
        );
        assert!(view.crypto_bars_m1("BTC", i64::MIN, i64::MAX).is_empty());
        assert_eq!(
            view.crypto_bar_m1_coverage(),
            Some((9, day("2024-01-31"), day("2024-02-04")))
        );
        assert_eq!(fx_rows(&view, i64::MIN, i64::MAX).len(), 1);
        drop(view);

        // The same bars again publish nothing; a minute stated again with another value is
        // replaced, and that is a change the log records.
        let mut ingest = plane.ingest().unwrap();
        ingest.add_crypto_bars(BTC, &bars).unwrap();
        assert_eq!(ingest.publish().unwrap(), Publication::Unchanged);
        let revised = CryptoBar {
            volume: 0.5,
            ..bars[6]
        };
        let mut ingest = plane.ingest().unwrap();
        ingest.add_crypto_bars(BTC, &[revised]).unwrap();
        ingest.publish().unwrap();
        let replaced = plane.current_manifest().unwrap().unwrap();
        assert!(replaced.change_log_len > after.change_log_len);
        assert_eq!(
            replaced.relations[CryptoBarM1::NAME][0],
            after.relations[CryptoBarM1::NAME][0]
        );
        let view = plane.open(true).unwrap();
        assert_eq!(
            crypto_rows(&view, BTC, revised.open_time, revised.open_time + 1),
            [revised]
        );
        assert_eq!(read_all(&plane, "2024-01-01", "2024-03-31"), equities);
    }

    #[test]
    fn crypto_minute_bars_that_the_relation_does_not_hold_are_rejected_whole() {
        const BTC: &str = crate::CRYPTO_SYMBOLS[0];
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        let good = crypto_bar(minute("2024-02-01", 0), 6_000_000.0);
        let rejected = |bars: &[CryptoBar]| {
            let mut ingest = plane.ingest().unwrap();
            let error = ingest.add_crypto_bars(BTC, bars).unwrap_err();
            assert!(
                matches!(error, Error::Rejected(Rejection::CryptoInvalidBar)),
                "{error}"
            );
            // Nothing of the call is staged, also not the bars before the bad one.
            assert_eq!(ingest.publish().unwrap(), Publication::Unchanged);
        };
        let with = |change: &dyn Fn(&mut CryptoBar)| {
            let mut bar = crypto_bar(minute("2024-02-01", 1), 6_000_000.0);
            change(&mut bar);
            [good, bar]
        };
        rejected(&with(&|bar| bar.open_time += 1));
        rejected(&with(&|bar| bar.open_time = good.open_time));
        rejected(&with(&|bar| bar.prices[0] = 0.0));
        rejected(&with(&|bar| bar.prices[3] = -1.0));
        rejected(&with(&|bar| bar.prices[1] = f64::NAN));
        rejected(&with(&|bar| bar.prices[2] = f64::INFINITY));
        rejected(&with(&|bar| bar.prices[1] = bar.prices[2] - 1.0));
        rejected(&with(&|bar| bar.prices[0] = bar.prices[1] + 1.0));
        rejected(&with(&|bar| bar.prices[3] = bar.prices[2] - 1.0));
        rejected(&with(&|bar| bar.volume = -0.1));
        rejected(&with(&|bar| bar.volume = f64::NAN));
        let mut ingest = plane.ingest().unwrap();
        // The spot asset and a pair of currencies are not symbols of the relation.
        for unknown in ["BTC", "USD_JPY", "btc_jpy"] {
            assert!(matches!(
                ingest.add_crypto_bars(unknown, &[good]),
                Err(Error::Rejected(Rejection::CryptoUnknownSymbol))
            ));
        }
    }

    #[test]
    fn fx_minute_bars_that_the_relation_does_not_hold_are_rejected_whole() {
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        let good = fx_bar(minute("2024-02-01", 0), 146.0);
        let rejected = |bars: &[FxBar]| {
            let mut ingest = plane.ingest().unwrap();
            let error = ingest.add_fx_bars(USD_JPY, bars).unwrap_err();
            assert!(
                matches!(error, Error::Rejected(Rejection::FxInvalidBar)),
                "{error}"
            );
            // Nothing of the call is staged, also not the bars before the bad one.
            assert_eq!(ingest.publish().unwrap(), Publication::Unchanged);
        };
        let with = |change: &dyn Fn(&mut FxBar)| {
            let mut bar = fx_bar(minute("2024-02-01", 1), 146.0);
            change(&mut bar);
            [good, bar]
        };
        rejected(&with(&|bar| bar.open_time += 1));
        rejected(&with(&|bar| bar.open_time = good.open_time));
        rejected(&with(&|bar| bar.bid[0] = 0.0));
        rejected(&with(&|bar| bar.ask[3] = -1.0));
        rejected(&with(&|bar| bar.ask[1] = f64::NAN));
        rejected(&with(&|bar| bar.bid[2] = f64::INFINITY));
        rejected(&with(&|bar| bar.bid[1] = bar.bid[2] - 0.01));
        let mut ingest = plane.ingest().unwrap();
        assert!(matches!(
            ingest.add_fx_bars("USDJPY", &[good]),
            Err(Error::Rejected(Rejection::FxUnknownPair))
        ));
        // An ASK below the BID at the close is what the source states: stored and counted.
        let mut crossed = fx_bar(minute("2024-02-01", 1), 146.0);
        crossed.ask[3] = crossed.bid[3] - 0.001;
        let staged = ingest.add_fx_bars(USD_JPY, &[good, crossed]).unwrap();
        assert_eq!((staged.rows, staged.crossed), (2, 1));
        ingest.publish().unwrap();
        let view = plane.open(true).unwrap();
        assert_eq!(fx_rows(&view, i64::MIN, i64::MAX), [good, crossed]);
    }

    /// Format 6 to 7 asks no source and writes no relation file again, and the view of
    /// format 6 stays in place until the next publish: writing its number back to `CURRENT`
    /// is the way back.
    #[test]
    fn an_upgrade_of_format_6_asks_nothing_and_keeps_the_earlier_view_until_the_next_publish() {
        an_upgrade_asks_nothing_from(6);
    }

    /// Format 7 to 9 (the relations `margin_interest` and `short_ratio`) is the same.
    #[test]
    fn an_upgrade_of_format_7_asks_nothing_and_keeps_the_earlier_view_until_the_next_publish() {
        an_upgrade_asks_nothing_from(7);
    }

    fn an_upgrade_asks_nothing_from(earlier_format: u32) {
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        let days = weekdays("2024-01-29", "2024-03-05");
        publish(&plane, &days[..10], 0.0);
        publish(&plane, &days[10..], 0.0);
        let expected = read_all(&plane, "2024-01-01", "2024-03-31");
        let mut before = plane.current_manifest().unwrap().unwrap();
        before.format = earlier_format;
        let earlier = plane.dir().join(format!("views/{}.json", before.view));
        fs::write(&earlier, serde_json::to_vec(&before).unwrap()).unwrap();
        assert!(matches!(plane.open(true), Err(Error::Outdated)));
        assert!(!plane.upgrade_asks_sources().unwrap());
        let earlier_bytes = fs::read(&earlier).unwrap();

        fn unreachable(_: Date) -> Result<Option<Vec<u8>>> {
            panic!("a view of format 6 or later asks no source")
        }
        let report = plane
            .upgrade(unreachable, unreachable, unreachable)
            .unwrap();
        assert_eq!(
            report,
            Upgrade::Upgraded {
                view: before.view + 1,
                margin: None,
                fins: None,
            }
        );
        let after = plane.current_manifest().unwrap().unwrap();
        assert_eq!(after.format, FORMAT);
        assert_eq!(after.relations, before.relations);
        assert_eq!(after.change_log_len, before.change_log_len);
        assert_eq!(
            after.instruments.as_ref().map(|f| &f.file),
            before.instruments.as_ref().map(|f| &f.file)
        );
        assert_eq!(read_all(&plane, "2024-01-01", "2024-03-31"), expected);
        assert_eq!(
            plane
                .upgrade(unreachable, unreachable, unreachable)
                .unwrap(),
            Upgrade::Unchanged
        );

        // The way back: the earlier manifest and every file it names are still there.
        assert_eq!(fs::read(&earlier).unwrap(), earlier_bytes);
        let files = plane.dir().join("files");
        let named = before
            .relations
            .values()
            .flatten()
            .map(|meta| &meta.file)
            .chain(before.instruments.as_ref().map(|f| &f.file))
            .chain(before.observations.as_ref().map(|f| &f.file));
        for file in named {
            assert!(files.join(file).exists(), "{file}");
        }
        fs::write(plane.dir().join("CURRENT"), format!("{}\n", before.view)).unwrap();
        let restored = plane.current_manifest().unwrap().unwrap();
        assert_eq!(
            (restored.view, restored.format),
            (before.view, earlier_format)
        );
        // And forward again from there.
        assert!(matches!(
            plane
                .upgrade(unreachable, unreachable, unreachable)
                .unwrap(),
            Upgrade::Upgraded { fins: None, .. }
        ));
        assert_eq!(read_all(&plane, "2024-01-01", "2024-03-31"), expected);
    }
}
