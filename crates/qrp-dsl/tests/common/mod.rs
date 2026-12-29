//! Small Data Planes built through `qrp-data` ingestion, and an evaluation helper.

#![allow(dead_code)]

use qrp_data::{DataPlane, Date, Declaration, DeclaredRow, FxBar, View};
use qrp_dsl::{Mode, Program, Request, Settings, Targets, evaluate};
use serde_json::{Value, json};
use tempfile::TempDir;

pub fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

/// 1970-01-01 was a Thursday.
pub fn is_weekday(d: Date) -> bool {
    (d.0 + 3).rem_euclid(7) < 5
}

/// A Data Plane under construction: a weekday calendar and rows to ingest.
pub struct World {
    pub calendar: Vec<(Date, u8)>,
    pub sessions: Vec<Date>,
    bars: Vec<Value>,
    master: Vec<Value>,
    valuation: Vec<Value>,
    usdjpy: Vec<(Date, Option<f64>)>,
    fx_bars: Vec<FxBar>,
    fins: Vec<Value>,
    schedules: Vec<Value>,
    margin: Vec<Value>,
    alerts: Vec<Value>,
    shorts: Vec<Value>,
    topix: Vec<Value>,
    indices: Vec<Value>,
    short_ratio: Vec<Value>,
    declared: Vec<(Declaration, Vec<DeclaredRow>)>,
}

impl World {
    /// Calendar `first..=last` with weekdays as observed market days.
    pub fn new(first: &str, last: &str) -> World {
        let mut calendar = Vec::new();
        let mut d = day(first);
        while d <= day(last) {
            calendar.push((d, u8::from(is_weekday(d))));
            d = d.next();
        }
        let sessions = calendar
            .iter()
            .filter(|(_, div)| *div == 1)
            .map(|(d, _)| *d)
            .collect();
        World {
            calendar,
            sessions,
            bars: Vec::new(),
            master: Vec::new(),
            valuation: Vec::new(),
            usdjpy: Vec::new(),
            fx_bars: Vec::new(),
            fins: Vec::new(),
            schedules: Vec::new(),
            margin: Vec::new(),
            alerts: Vec::new(),
            shorts: Vec::new(),
            topix: Vec::new(),
            indices: Vec::new(),
            short_ratio: Vec::new(),
            declared: Vec::new(),
        }
    }

    /// The 日本銀行 USD/JPY rate of `date` (`None`: the source's null, a holiday). The last
    /// day given must have a value (the ingest leaves out the nulls after the last value).
    pub fn usdjpy(&mut self, date: Date, rate: Option<f64>) {
        self.usdjpy.push((date, rate));
    }

    /// One 1-minute bar of USD/JPY beginning at `hour:minute` in Japan on `date`: the BID
    /// opens at `open` and closes at `close`, the ASK 0.004 above it.
    pub fn fx_minute(&mut self, date: Date, hour: i64, minute: i64, open: f64, close: f64) {
        let (high, low) = (open.max(close), open.min(close));
        self.fx_bars.push(FxBar {
            open_time: (i64::from(date.0) * 1440 + (hour - 9) * 60 + minute)
                * qrp_data::FX_MINUTE_MICROS,
            bid: [open, high, low, close],
            ask: [open + 0.004, high + 0.004, low + 0.004, close + 0.004],
        });
    }

    /// One J-Quants `fins/summary` row (a disclosure; its `fins` rows are built over every
    /// session when the Data Plane is opened).
    pub fn disclosure(&mut self, row: Value) {
        self.fins.push(row);
    }

    /// One J-Quants `fins/earnings-date` row (the date a company announced for the results of
    /// a quarter, as published on `PubDate`).
    pub fn schedule(&mut self, row: Value) {
        self.schedules.push(row);
    }

    /// One J-Quants `markets/margin-interest` row (the outstanding margin trades of a day;
    /// kept by the day it was published).
    pub fn margin(&mut self, row: Value) {
        self.margin.push(row);
    }

    /// One J-Quants `markets/margin-alert` row (the margin trades outstanding of an
    /// instrument the exchange publishes daily; kept by the day it was published).
    pub fn alert(&mut self, row: Value) {
        self.alerts.push(row);
    }

    /// One J-Quants `indices/bars/daily/topix` row (TOPIX's bar of a day).
    pub fn topix(&mut self, row: Value) {
        self.topix.push(row);
    }

    /// One J-Quants `indices/bars/daily` row (an index's bar of a day).
    pub fn index(&mut self, row: Value) {
        self.indices.push(row);
    }

    /// One J-Quants `markets/short-sale-report` row (a reporter's short position in an
    /// instrument; kept by the day it was published).
    pub fn short_position(&mut self, row: Value) {
        self.shorts.push(row);
    }

    /// One J-Quants `markets/short-ratio` row (the yen sold in a sector of the 33 on a day).
    pub fn short_ratio(&mut self, row: Value) {
        self.short_ratio.push(row);
    }

    /// One `equities/bars/daily` row; `close` of `None` writes all-NULL OHLC.
    pub fn bar(
        &mut self,
        code: &str,
        date: Date,
        close: Option<f64>,
        volume: Option<f64>,
        factor: Option<f64>,
    ) {
        self.bars.push(json!({
            "Date": date.to_string(), "Code": code,
            "O": close, "H": close, "L": close, "C": close,
            "Vo": volume, "AdjFactor": factor,
        }));
    }

    /// A bar with its own open, high, low and close (no adjustment).
    pub fn ohlc(&mut self, code: &str, date: Date, ohlc: [f64; 4], volume: f64) {
        self.bars.push(json!({
            "Date": date.to_string(), "Code": code,
            "O": ohlc[0], "H": ohlc[1], "L": ohlc[2], "C": ohlc[3],
            "Vo": volume, "AdjFactor": 1.0,
        }));
    }

    /// Closes from the first session on; `None` leaves the day without a row.
    pub fn closes(&mut self, code: &str, closes: &[Option<f64>]) {
        for (i, close) in closes.iter().enumerate() {
            if let Some(close) = close {
                self.bar(
                    code,
                    self.sessions[i],
                    Some(*close),
                    Some(1000.0),
                    Some(1.0),
                );
            }
        }
    }

    /// Sets `Va` (turnover, yen) of the bar row of `code` on `date`.
    pub fn turnover(&mut self, code: &str, date: Date, turnover: Option<f64>) {
        let date = date.to_string();
        let bar = self
            .bars
            .iter_mut()
            .find(|b| b["Code"] == code && b["Date"] == date.as_str())
            .expect("a bar row");
        bar["Va"] = json!(turnover);
    }

    /// One `equities/valuation` row; `MktCap` in millions of yen.
    pub fn market_cap(&mut self, code: &str, date: Date, millions: Option<f64>) {
        self.valuation.push(json!({
            "Date": date.to_string(), "Code": code, "MktCap": millions,
        }));
    }

    /// One `equities/master` row.
    pub fn master_row(
        &mut self,
        code: &str,
        date: Date,
        s33: Option<&str>,
        product_category: &str,
    ) {
        self.master.push(json!({
            "Date": date.to_string(), "Code": code, "CoName": "x",
            "S33": s33, "S33Nm": s33, "Mkt": "0111", "ProdCat": product_category,
        }));
    }

    /// A master row for `code` on each of the first sessions, with size category
    /// `scales[t]` (`ScaleCat`).
    pub fn classify_scaled(&mut self, code: &str, s33: Option<&str>, scales: &[Option<&str>]) {
        for (d, scale) in self.sessions.clone().into_iter().zip(scales) {
            self.scaled_row(code, d, s33, *scale);
        }
    }

    /// A common stock's master row with size category `scale` (`ScaleCat`).
    pub fn scaled_row(&mut self, code: &str, date: Date, s33: Option<&str>, scale: Option<&str>) {
        self.classified_row(code, date, s33, scale, None);
    }

    /// A common stock's master row with size category `scale` (`ScaleCat`) and margin
    /// classification `margin` (`Mrgn`).
    pub fn classified_row(
        &mut self,
        code: &str,
        date: Date,
        s33: Option<&str>,
        scale: Option<&str>,
        margin: Option<&str>,
    ) {
        self.master.push(json!({
            "Date": date.to_string(), "Code": code, "CoName": "x",
            "S33": s33, "S33Nm": s33, "Mkt": "0111", "ProdCat": "011", "ScaleCat": scale,
            "Mrgn": margin,
        }));
    }

    /// A master row for `code` on each of the first sessions, with margin classification
    /// `margins[t]` (`Mrgn`).
    pub fn classify_margin(&mut self, code: &str, margins: &[Option<&str>]) {
        for (d, margin) in self.sessions.clone().into_iter().zip(margins) {
            self.master.push(json!({
                "Date": d.to_string(), "Code": code, "CoName": "x",
                "S33": "0050", "S33Nm": "0050", "Mkt": "0111", "ProdCat": "011", "Mrgn": margin,
            }));
        }
    }

    /// A master row for `code` on each of the first sessions, with market division
    /// `markets[t]` (`Mkt`).
    pub fn classify_market(&mut self, code: &str, markets: &[Option<&str>]) {
        for (d, market) in self.sessions.clone().into_iter().zip(markets) {
            self.master.push(json!({
                "Date": d.to_string(), "Code": code, "CoName": "x",
                "S33": "0050", "S33Nm": "0050", "Mkt": market, "ProdCat": "011",
            }));
        }
    }

    /// A master row for `code` on every session (a qualifiable common stock).
    pub fn classify(&mut self, code: &str, s33: Option<&str>) {
        for d in self.sessions.clone() {
            self.master_row(code, d, s33, "011");
        }
    }

    /// The rows of a relation a provider declared (`import alt`), as one ingestion.
    pub fn declared(&mut self, declaration: Declaration, rows: Vec<DeclaredRow>) {
        self.declared.push((declaration, rows));
    }

    pub fn open(self) -> (TempDir, View) {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let mut ingest = plane.ingest().unwrap();
        let calendar: Vec<Value> = self
            .calendar
            .iter()
            .map(|(d, div)| json!({"Date": d.to_string(), "HolDiv": div.to_string()}))
            .collect();
        // Each contiguous run of days is one response, so a test can leave a gap.
        let mut start = 0;
        for end in 1..=self.calendar.len() {
            if end == self.calendar.len()
                || self.calendar[end].0.0 != self.calendar[end - 1].0.0 + 1
            {
                let body = json!({ "data": calendar[start..end] }).to_string();
                ingest
                    .add_calendar(
                        body.as_bytes(),
                        self.calendar[start].0,
                        self.calendar[end - 1].0,
                    )
                    .unwrap();
                start = end;
            }
        }
        if !self.bars.is_empty() {
            ingest
                .add_daily_bars(json!({ "data": self.bars }).to_string().as_bytes())
                .unwrap();
        }
        if !self.master.is_empty() {
            ingest
                .add_master(json!({ "data": self.master }).to_string().as_bytes())
                .unwrap();
        }
        if !self.valuation.is_empty() {
            ingest
                .add_valuation(json!({ "data": self.valuation }).to_string().as_bytes())
                .unwrap();
        }
        if !self.fins.is_empty() || !self.schedules.is_empty() {
            let sessions: Vec<(Date, Option<Date>)> = (0..self.sessions.len())
                .map(|k| (self.sessions[k], k.checked_sub(1).map(|j| self.sessions[j])))
                .collect();
            let body = json!({ "data": self.fins }).to_string();
            let announced = json!({ "data": self.schedules }).to_string();
            ingest
                .add_fins(&[body.as_bytes()], &[announced.as_bytes()], &sessions)
                .unwrap();
        }
        if !self.topix.is_empty() {
            ingest
                .add_topix(json!({ "data": self.topix }).to_string().as_bytes())
                .unwrap();
        }
        if !self.indices.is_empty() {
            ingest
                .add_index_bars(json!({ "data": self.indices }).to_string().as_bytes())
                .unwrap();
        }
        if !self.shorts.is_empty() {
            ingest
                .add_short_sale_report(json!({ "data": self.shorts }).to_string().as_bytes())
                .unwrap();
        }
        if !self.alerts.is_empty() {
            ingest
                .add_margin_alert(json!({ "data": self.alerts }).to_string().as_bytes())
                .unwrap();
        }
        if !self.margin.is_empty() {
            ingest
                .add_margin_interest(json!({ "data": self.margin }).to_string().as_bytes())
                .unwrap();
        }
        if !self.short_ratio.is_empty() {
            ingest
                .add_short_ratio(json!({ "data": self.short_ratio }).to_string().as_bytes())
                .unwrap();
        }
        if !self.usdjpy.is_empty() {
            let dates: Vec<u64> = self
                .usdjpy
                .iter()
                .map(|(d, _)| d.to_string().replace('-', "").parse().unwrap())
                .collect();
            let rates: Vec<Option<f64>> = self.usdjpy.iter().map(|(_, r)| *r).collect();
            let body = json!({"RESULTSET": [{"SERIES_CODE": "FXERD04",
                              "VALUES": {"SURVEY_DATES": dates, "VALUES": rates}}]});
            let first = self.usdjpy.iter().map(|(d, _)| *d).min().unwrap();
            let last = self.usdjpy.iter().map(|(d, _)| *d).max().unwrap();
            ingest
                .add_boj_usdjpy(body.to_string().as_bytes(), first, last)
                .unwrap();
        }
        if !self.fx_bars.is_empty() {
            let mut bars = self.fx_bars;
            bars.sort_by_key(|bar| bar.open_time);
            ingest.add_fx_bars("USD_JPY", &bars).unwrap();
        }
        for (declaration, rows) in self.declared {
            ingest.add_declared(&declaration, rows).unwrap();
        }
        ingest.publish().unwrap();
        let view = plane.open_view().unwrap();
        (root, view)
    }
}

pub fn settings() -> Settings {
    Settings {
        target_gross_budget_jpy: 10_000_000,
        minimum_purchasable_lots: 1,
    }
}

#[derive(Debug, PartialEq)]
pub struct Out {
    pub target: String,
    pub values: Vec<Option<f64>>,
    pub reasons: Vec<Option<&'static str>>,
    pub admitted: Option<Vec<u32>>,
    pub excluded: Option<Vec<u32>>,
}

pub fn compile(source: &str) -> Program {
    Program::compile(source, Mode::Feature, &[]).unwrap_or_else(|d| panic!("{source}: {d:?}"))
}

pub fn run_with(
    view: &View,
    program: &Program,
    from: Date,
    to: Date,
    targets: Targets,
) -> Result<Vec<Out>, qrp_dsl::EvalError> {
    let mut outs = Vec::new();
    let request = Request {
        from,
        to,
        targets,
        primary_admission: true,
    };
    // Each target's windows, joined in day order.
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    evaluate(program, view, &request, |lane| {
        let k = *index.entry(lane.target.to_owned()).or_insert_with(|| {
            outs.push(Out {
                target: lane.target.to_owned(),
                values: Vec::new(),
                reasons: Vec::new(),
                admitted: lane.admitted.map(|_| Vec::new()),
                excluded: lane.excluded.map(|_| Vec::new()),
            });
            outs.len() - 1
        });
        let out = &mut outs[k];
        assert_eq!(out.values.len(), lane.first_day, "windows in day order");
        out.values.extend(
            lane.values
                .iter()
                .zip(lane.reasons)
                .map(|(v, r)| r.is_none().then_some(*v)),
        );
        out.reasons
            .extend(lane.reasons.iter().map(|r| r.map(|r| r.code())));
        if let (Some(all), Some(window)) = (&mut out.admitted, lane.admitted) {
            all.extend_from_slice(window);
        }
        if let (Some(all), Some(window)) = (&mut out.excluded, lane.excluded) {
            all.extend_from_slice(window);
        }
    })?;
    Ok(outs)
}

/// Evaluates a Feature source for the given instruments.
pub fn run(view: &View, source: &str, from: Date, to: Date, ids: &[&str]) -> Vec<Out> {
    let targets = Targets::Instruments(ids.iter().map(|s| (*s).to_owned()).collect());
    run_with(view, &compile(source), from, to, targets).unwrap_or_else(|e| panic!("{source}: {e}"))
}

pub fn close_to(actual: Option<f64>, expected: f64) -> bool {
    actual.is_some_and(|a| (a - expected).abs() <= 1e-9 * expected.abs().max(1.0))
}

#[track_caller]
pub fn assert_values(out: &Out, expected: &[Result<f64, &str>]) {
    assert_eq!(out.values.len(), expected.len(), "{out:?}");
    for (t, e) in expected.iter().enumerate() {
        match e {
            Ok(v) => assert!(close_to(out.values[t], *v), "day {t}: {out:?} expected {v}"),
            Err(code) => assert_eq!(out.reasons[t], Some(*code), "day {t}: {out:?}"),
        }
    }
}
