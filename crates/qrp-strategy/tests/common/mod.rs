//! Small Data Planes built through `qrp-data` ingestion, and Preview helpers.

#![allow(dead_code)]

pub mod exprgen;

use qrp_data::{
    DataPlane, Date, Declaration, DeclaredRow, Delisted, Designation, Supervision, View,
};
use qrp_dsl::Settings;
use qrp_engine::{Costs, Decimal};
use qrp_strategy::{
    Definition, PreviewArea, PreviewError, PreviewRequest, Summary, Threshold, preview,
};
use serde_json::{Value, json};
use tempfile::TempDir;

pub const A: &str = "13010";
pub const B: &str = "13020";

pub fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

/// A Data Plane under construction: a weekday calendar and rows to ingest.
pub struct World {
    pub sessions: Vec<Date>,
    calendar: Vec<(Date, u8)>,
    bars: Vec<Value>,
    master: Vec<Value>,
    /// The rows of the JPX pages fetched on the calendar's last day.
    listed: Vec<Delisted>,
    decided: Vec<Supervision>,
    declared: Vec<(Declaration, Vec<DeclaredRow>)>,
}

impl World {
    /// Calendar `first..=last` with weekdays as observed market days.
    pub fn new(first: &str, last: &str) -> World {
        let mut calendar = Vec::new();
        let mut d = day(first);
        while d <= day(last) {
            // 1970-01-01 was a Thursday.
            calendar.push((d, u8::from((d.0 + 3).rem_euclid(7) < 5)));
            d = d.next();
        }
        let sessions = calendar
            .iter()
            .filter(|(_, div)| *div == 1)
            .map(|(d, _)| *d)
            .collect();
        World {
            sessions,
            calendar,
            bars: Vec::new(),
            master: Vec::new(),
            listed: Vec::new(),
            decided: Vec::new(),
            declared: Vec::new(),
        }
    }

    /// The JPX decided on `announced` that `code` (four digits) delists on `delisting` (a
    /// 整理銘柄指定の行 and the list's row): usable from the session after `announced`.
    pub fn delisting_decided(&mut self, code: &str, announced: Date, delisting: Date) {
        self.decided.push(Supervision {
            date: announced,
            name: "x".into(),
            code: code.into(),
            market: "プライム".into(),
            released: None,
            designation: Designation::DelistingDecided,
            note: String::new(),
        });
        self.delisting_listed(code, delisting);
    }

    /// The JPX designated `code` (four digits) as 監理銘柄（確認中）on `designated`, released on
    /// `released` (`None`: still in force): usable from the session after each day.
    pub fn supervised(&mut self, code: &str, designated: Date, released: Option<Date>) {
        self.decided.push(Supervision {
            date: designated,
            name: "x".into(),
            code: code.into(),
            market: "プライム".into(),
            released,
            designation: Designation::SupervisionConfirming,
            note: String::new(),
        });
    }

    /// The JPX list has `code` delisted on `delisting`, no decision day (usable from the
    /// delisting day when that is past the calendar's last day's fetch).
    pub fn delisting_listed(&mut self, code: &str, delisting: Date) {
        self.listed.push(Delisted {
            date: delisting,
            name: "x".into(),
            code: code.into(),
            market: "プライム".into(),
            reason: "他社による買収".into(),
        });
    }

    /// One priced daily row on session `k` with a factor (`None` is a NULL factor).
    pub fn row(
        &mut self,
        code: &str,
        k: usize,
        open: f64,
        close: f64,
        volume: Option<f64>,
        factor: Option<f64>,
    ) {
        self.bars.push(json!({
            "Date": self.sessions[k].to_string(), "Code": code,
            "O": open, "H": open.max(close), "L": open.min(close), "C": close,
            "Vo": volume, "AdjFactor": factor,
        }));
    }

    /// A row of no prices on session `k` that carries a factor: the form the production data
    /// has for a split on a day with no price row.
    pub fn factor_only(&mut self, code: &str, k: usize, factor: f64) {
        self.bars.push(json!({
            "Date": self.sessions[k].to_string(), "Code": code,
            "O": null, "H": null, "L": null, "C": null, "Vo": null, "AdjFactor": factor,
        }));
    }

    /// One priced daily row with its own high and low (volume 1000, factor 1).
    pub fn ohlc(&mut self, code: &str, k: usize, o: f64, h: f64, l: f64, c: f64) {
        self.ohlcv(code, k, (o, h, l, c), 1000.0);
    }

    /// `ohlc` with a volume.
    pub fn ohlcv(&mut self, code: &str, k: usize, (o, h, l, c): (f64, f64, f64, f64), v: f64) {
        self.bars.push(json!({
            "Date": self.sessions[k].to_string(), "Code": code,
            "O": o, "H": h, "L": l, "C": c, "Vo": v, "AdjFactor": 1.0,
        }));
    }

    /// A priced row with volume 1000 and factor 1.
    pub fn bar(&mut self, code: &str, k: usize, open: f64, close: f64) {
        self.row(code, k, open, close, Some(1000.0), Some(1.0));
    }

    /// A master row on session `k`.
    pub fn master(&mut self, code: &str, k: usize) {
        self.master.push(json!({
            "Date": self.sessions[k].to_string(), "Code": code, "CoName": "x",
            "S33": "0050", "S33Nm": "x", "Mkt": "0111", "ProdCat": "011",
        }));
    }

    /// A master row on every session, in the market division `market` (`0111`, `0112`, ...).
    pub fn classify_in(&mut self, code: &str, market: &str) {
        for k in 0..self.sessions.len() {
            self.master.push(json!({
                "Date": self.sessions[k].to_string(), "Code": code, "CoName": "x",
                "S33": "0050", "S33Nm": "x", "Mkt": market, "ProdCat": "011",
            }));
        }
    }

    /// A master row on every session of the product category `product` (`014` is an ETF;
    /// an ordinary stock is `011`), in the Prime division.
    pub fn classify_as(&mut self, code: &str, product: &str) {
        for k in 0..self.sessions.len() {
            self.master.push(json!({
                "Date": self.sessions[k].to_string(), "Code": code, "CoName": "x",
                "S33": "9999", "S33Nm": "x", "Mkt": "0109", "ProdCat": product,
            }));
        }
    }

    /// A master row on every session.
    pub fn classify(&mut self, code: &str) {
        for k in 0..self.sessions.len() {
            self.master(code, k);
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
        let (first, last) = (self.calendar[0].0, self.calendar[self.calendar.len() - 1].0);
        ingest
            .add_calendar(
                json!({ "data": calendar }).to_string().as_bytes(),
                first,
                last,
            )
            .unwrap();
        ingest
            .add_daily_bars(json!({ "data": self.bars }).to_string().as_bytes())
            .unwrap();
        ingest
            .add_master(json!({ "data": self.master }).to_string().as_bytes())
            .unwrap();
        if !self.listed.is_empty() || !self.decided.is_empty() {
            let sessions = self.sessions.clone();
            let next = move |d: Date| {
                sessions
                    .iter()
                    .copied()
                    .find(|s| *s > d)
                    .unwrap_or(Date(d.0 + 1))
            };
            ingest
                .add_delisting(last, Some(&self.listed), Some(&self.decided), &next)
                .unwrap();
        }
        for (declaration, rows) in self.declared {
            ingest.add_declared(&declaration, rows).unwrap();
        }
        ingest.publish().unwrap();
        let view = plane.open_view().unwrap();
        (root, view)
    }
}

pub const IMPORT: &str = "import primary jquants.equity.daily as s";

pub fn definition(entry: &str, exit: &str, threshold: f64) -> Definition {
    // The terms of `exit` that read the position are the held-only column.
    qrp_strategy::script::split_held(&Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: IMPORT.to_owned(),
        filter: None,
        entry: entry.to_owned(),
        exit: exit.to_owned(),
        exit1: None,
        entry_threshold: Threshold::Value(threshold),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    })
}

pub fn request(from: Date, to: Date, cash: &str) -> PreviewRequest {
    PreviewRequest {
        holding: Default::default(),
        from,
        to,
        initial_cash: cash.parse::<Decimal>().unwrap(),
        costs: Costs {
            commission_rate: 0.0,
            slippage_bps: 0.0,
            withholding_tax: false,
        },
        settings: Settings {
            target_gross_budget_jpy: 10_000_000,
            minimum_purchasable_lots: 1,
        },
        sizing: qrp_engine::Sizing::AtOpen,
        provider: qrp_strategy::providers::Provider::Rate,
        record_volume: false,
    }
}

/// A finished Preview and its area.
pub struct Run {
    pub area: TempDir,
    pub summary: Summary,
    pub days: Vec<(usize, usize, bool, usize)>,
}

impl Run {
    pub fn read(&self) -> PreviewArea {
        PreviewArea::open(self.area.path()).unwrap()
    }
}

/// [`run`] with the values of the Strategy's parameters.
pub fn run_with(
    view: &View,
    definition: &Definition,
    parameters: &[(&str, qrp_dsl::ParamValue)],
    request: &PreviewRequest,
) -> Run {
    try_run_with(view, definition, parameters, request).unwrap_or_else(|e| panic!("{e}"))
}

pub fn run(view: &View, definition: &Definition, request: &PreviewRequest) -> Run {
    try_run(view, definition, request).unwrap_or_else(|e| panic!("{e}"))
}

pub fn try_run(
    view: &View,
    definition: &Definition,
    request: &PreviewRequest,
) -> Result<Run, PreviewError> {
    try_run_with(view, definition, &[], request)
}

/// [`try_run`] with the values of the Strategy's parameters.
pub fn try_run_with(
    view: &View,
    definition: &Definition,
    parameters: &[(&str, qrp_dsl::ParamValue)],
    request: &PreviewRequest,
) -> Result<Run, PreviewError> {
    let area = tempfile::tempdir().unwrap();
    let mut days = Vec::new();
    let summary = preview(
        view,
        definition,
        parameters,
        request,
        area.path(),
        |event| {
            days.push((
                event.day_index,
                event.total_days,
                event.equity.is_some(),
                event.fills.len(),
            ));
            std::ops::ControlFlow::Continue(())
        },
    )?;
    Ok(Run {
        area,
        summary,
        days,
    })
}
