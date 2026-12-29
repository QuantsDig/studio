//! A chart of [`crate::charts`] drawn as SVG for the conversation's image (docs/spec/qql.md
//! §3.1): the same values, units and unknown values as the result page, on a fixed canvas.

use std::fmt::Write as _;

use serde_json::Value;

pub const WIDTH: f64 = 960.0;
pub const HEIGHT: f64 = 540.0;
const FONT: &str = "Hiragino Sans, Hiragino Kaku Gothic ProN, IPAGothic, Noto Sans CJK JP, \
    Yu Gothic, Meiryo, sans-serif";
const SERIES: [&str; 4] = ["#2563eb", "#ea580c", "#16a34a", "#9333ea"];
const TOP: f64 = 56.0;
const BOTTOM: f64 = 64.0;
const RIGHT: f64 = 24.0;

fn part_colour(part: &str) -> &'static str {
    match part {
        "learn" => "#2563eb",
        "test" => "#ea580c",
        _ => "#6b7280",
    }
}

/// A window's curve: light and opaque (overlaps stay one colour), by its part.
fn curve_colour(part: &str) -> &'static str {
    match part {
        "learn" => "#bcd0f7",
        "test" => "#f7cdb0",
        _ => "#cbd0d8",
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A value in the chart's unit: a percent with up to 1 decimal, a count, or 3 significant
/// digits (never "-0").
pub fn format(v: f64, unit: &str) -> String {
    match unit {
        "percent" => {
            let p = v * 100.0;
            let text = if p.abs() >= 10.0 {
                format!("{p:.0}")
            } else {
                format!("{p:.1}")
            };
            let text = text.trim_end_matches(".0");
            format!("{}%", if text == "-0" { "0" } else { text })
        }
        "count" => format!("{v:.0}"),
        _ if v == 0.0 || !v.is_finite() => "0".into(),
        _ => {
            let decimals = (2 - v.abs().log10().floor() as i32).max(0) as usize;
            let text = format!("{v:.decimals$}");
            let text = if text.contains('.') {
                text.trim_end_matches('0').trim_end_matches('.')
            } else {
                &text
            };
            if text == "-0" {
                "0".into()
            } else {
                text.to_owned()
            }
        }
    }
}

/// A few round ticks over [lo, hi].
fn ticks(lo: f64, hi: f64, count: usize) -> Vec<f64> {
    let raw = (hi - lo) / count as f64;
    let p = 10f64.powf(raw.max(1e-12).log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .iter()
        .map(|m| m * p)
        .find(|s| *s >= raw)
        .unwrap_or(raw);
    let mut out = Vec::new();
    let mut t = (lo / step).ceil() * step;
    while t <= hi + 1e-12 {
        out.push(if t.abs() < 1e-12 { 0.0 } else { t });
        t += step;
    }
    out
}

/// The least and the greatest finite value and `include`, padded by 6%.
fn extent(values: impl Iterator<Item = f64>, include: f64) -> (f64, f64) {
    let (mut lo, mut hi) = (include, include);
    for v in values.filter(|v| v.is_finite()) {
        lo = lo.min(v);
        hi = hi.max(v);
    }
    let pad = (hi - lo) * 0.06;
    let pad = if pad > 0.0 { pad } else { 0.01 };
    (lo - pad, hi + pad)
}

fn numbers(v: &Value) -> Vec<Option<f64>> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(Value::as_f64)
        .collect()
}

/// The chart as an SVG document.
pub fn svg(chart: &Value) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}" viewBox="0 0 {WIDTH} {HEIGHT}" font-family="{FONT}"><rect width="100%" height="100%" fill="#ffffff"/><text x="24" y="32" font-size="18" fill="#111827">{}</text>"##,
        escape(chart["title"].as_str().unwrap_or_default())
    );
    let unit = chart["unit"].as_str().unwrap_or("plain");
    match chart["kind"].as_str() {
        Some("bars") => bars(&mut out, chart, unit),
        Some("dist") => dist(&mut out, chart, unit),
        Some("band") => band(&mut out, chart, unit),
        Some("scatter") => scatter(&mut out, chart, unit),
        _ => {}
    }
    out.push_str("</svg>");
    out
}

fn y_axis(out: &mut String, left: f64, lo: f64, hi: f64, y: &dyn Fn(f64) -> f64, unit: &str) {
    for t in ticks(lo, hi, 5) {
        let colour = if t == 0.0 { "#6b7280" } else { "#e5e7eb" };
        let _ = write!(
            out,
            r##"<line x1="{left}" x2="{}" y1="{y:.1}" y2="{y:.1}" stroke="{colour}"/><text x="{}" y="{:.1}" font-size="12" text-anchor="end" fill="#374151">{}</text>"##,
            WIDTH - RIGHT,
            left - 6.0,
            y(t) + 4.0,
            format(t, unit),
            y = y(t)
        );
    }
}

fn legend(out: &mut String, names: &[String], colours: &[&str]) {
    let mut x = WIDTH - RIGHT;
    for (name, colour) in names.iter().zip(colours).rev() {
        let width = 18.0 + name.chars().count() as f64 * 13.0;
        x -= width + 12.0;
        let _ = write!(
            out,
            r##"<rect x="{x:.1}" y="{}" width="12" height="12" fill="{colour}"/><text x="{:.1}" y="{}" font-size="13" fill="#374151">{}</text>"##,
            TOP - 22.0,
            x + 16.0,
            TOP - 12.0,
            escape(name)
        );
    }
}

fn bars(out: &mut String, chart: &Value, unit: &str) {
    let categories: Vec<String> = chart["categories"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| c.as_str().map_or_else(|| c.to_string(), str::to_owned))
        .collect();
    let series: Vec<(String, Vec<Option<f64>>)> = chart["series"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            (
                s["name"].as_str().unwrap_or_default().to_owned(),
                numbers(&s["values"]),
            )
        })
        .collect();
    if categories.is_empty() || series.is_empty() {
        return;
    }
    let left = 72.0;
    let (lo, hi) = extent(
        series.iter().flat_map(|s| s.1.iter().flatten().copied()),
        0.0,
    );
    let y = |v: f64| TOP + (1.0 - (v - lo) / (hi - lo)) * (HEIGHT - TOP - BOTTOM);
    y_axis(out, left, lo, hi, &y, unit);
    if series.len() > 1 {
        legend(
            out,
            &series.iter().map(|s| s.0.clone()).collect::<Vec<_>>(),
            &SERIES,
        );
    }
    let slot = (WIDTH - left - RIGHT) / categories.len() as f64;
    let bar = (slot * 0.8 / series.len() as f64).min(48.0);
    let slanted = categories.len() > 12
        || categories
            .iter()
            .any(|c| c.chars().count() * 7 > slot as usize);
    for (c, category) in categories.iter().enumerate() {
        let centre = left + slot * (c as f64 + 0.5);
        for (s, (name, values)) in series.iter().enumerate() {
            let x = centre - bar * series.len() as f64 / 2.0 + bar * s as f64;
            match values.get(c).copied().flatten() {
                Some(v) => {
                    let (a, b) = (y(v.max(0.0)), y(v.min(0.0)));
                    let _ = write!(
                        out,
                        r##"<rect x="{x:.1}" y="{a:.1}" width="{:.1}" height="{:.1}" fill="{}"><title>{} {}: {}</title></rect>"##,
                        (bar - 2.0).max(1.0),
                        (b - a).max(0.5),
                        SERIES[s % SERIES.len()],
                        escape(category),
                        escape(name),
                        format(v, unit)
                    );
                    if categories.len() * series.len() <= 24 {
                        let ty = if v >= 0.0 { a - 4.0 } else { b + 13.0 };
                        let _ = write!(
                            out,
                            r##"<text x="{:.1}" y="{ty:.1}" font-size="11" text-anchor="middle" fill="#111827">{}</text>"##,
                            x + bar / 2.0 - 1.0,
                            format(v, unit)
                        );
                    }
                }
                None => {
                    let _ = write!(
                        out,
                        r##"<text x="{:.1}" y="{:.1}" font-size="11" text-anchor="middle" fill="#9ca3af">—</text>"##,
                        x + bar / 2.0 - 1.0,
                        y(0.0) - 4.0
                    );
                }
            }
        }
        let label_y = HEIGHT - BOTTOM + 18.0;
        if slanted {
            let _ = write!(
                out,
                r##"<text x="{centre:.1}" y="{label_y:.1}" font-size="11" text-anchor="end" fill="#374151" transform="rotate(-35 {centre:.1} {label_y:.1})">{}</text>"##,
                escape(&shorten(category, 28))
            );
        } else {
            let _ = write!(
                out,
                r##"<text x="{centre:.1}" y="{label_y:.1}" font-size="12" text-anchor="middle" fill="#374151">{}</text>"##,
                escape(category)
            );
        }
    }
}

fn shorten(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars {
        text.to_owned()
    } else {
        format!("{}…", text.chars().take(chars - 1).collect::<String>())
    }
}

fn dist(out: &mut String, chart: &Value, unit: &str) {
    let rows = chart["rows"].as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return;
    }
    let left = 220.0;
    let windows = chart["windows"].as_array().map_or(&[][..], Vec::as_slice);
    let values = rows.iter().flat_map(|r| {
        r["values"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
    });
    let (lo, hi) = extent(values, 0.0);
    let x = |v: f64| left + (v - lo) / (hi - lo) * (WIDTH - left - RIGHT);
    let height = (HEIGHT - TOP - BOTTOM) / rows.len() as f64;
    for t in ticks(lo, hi, 6) {
        let colour = if t == 0.0 { "#6b7280" } else { "#e5e7eb" };
        let _ = write!(
            out,
            r##"<line x1="{x:.1}" x2="{x:.1}" y1="{TOP}" y2="{}" stroke="{colour}"/><text x="{x:.1}" y="{}" font-size="12" text-anchor="middle" fill="#374151">{}</text>"##,
            HEIGHT - BOTTOM,
            HEIGHT - BOTTOM + 18.0,
            format(t, unit),
            x = x(t)
        );
    }
    let parts: Vec<&str> = ["learn", "test"]
        .into_iter()
        .filter(|p| windows.iter().any(|w| w["part"] == *p))
        .collect();
    if !parts.is_empty() {
        legend(
            out,
            &parts
                .iter()
                .map(|p| {
                    if *p == "learn" {
                        "学びの部".to_owned()
                    } else {
                        "評価の部".to_owned()
                    }
                })
                .collect::<Vec<_>>(),
            &parts.iter().map(|p| part_colour(p)).collect::<Vec<_>>(),
        );
    }
    for (i, row) in rows.iter().enumerate() {
        let cy = TOP + height * (i as f64 + 0.5);
        let _ = write!(
            out,
            r##"<text x="{}" y="{:.1}" font-size="13" text-anchor="end" fill="#111827">{}</text>"##,
            left - 10.0,
            cy + 4.0,
            escape(&shorten(row["label"].as_str().unwrap_or_default(), 16))
        );
        let values = row["values"].as_array().map_or(&[][..], Vec::as_slice);
        for (k, v) in values.iter().enumerate() {
            let Some(v) = v.as_f64() else { continue };
            // A fixed spread by the window's place, so the image is the same every time.
            let jitter = ((k * 37) % 17) as f64 / 16.0 - 0.5;
            let _ = write!(
                out,
                r##"<circle cx="{:.1}" cy="{:.1}" r="2.6" fill="{}" fill-opacity="0.55"/>"##,
                x(v),
                cy + jitter * (height * 0.5).min(22.0),
                part_colour(
                    windows
                        .get(k)
                        .and_then(|w| w["part"].as_str())
                        .unwrap_or("none")
                )
            );
        }
        if let (Some(a), Some(b)) = (row["p05"].as_f64(), row["p95"].as_f64()) {
            let _ = write!(
                out,
                r##"<line x1="{:.1}" x2="{:.1}" y1="{cy:.1}" y2="{cy:.1}" stroke="#111827" stroke-width="1.5"/>"##,
                x(a),
                x(b)
            );
        }
        if let (Some(a), Some(b)) = (row["p25"].as_f64(), row["p75"].as_f64()) {
            let _ = write!(
                out,
                r##"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="14" fill="none" stroke="#111827" stroke-width="1.5"/>"##,
                x(a),
                cy - 7.0,
                (x(b) - x(a)).max(1.0)
            );
        }
        if let Some(m) = row["median"].as_f64() {
            let _ = write!(
                out,
                r##"<line x1="{x:.1}" x2="{x:.1}" y1="{:.1}" y2="{:.1}" stroke="#dc2626" stroke-width="3"/><text x="{x:.1}" y="{:.1}" font-size="11" text-anchor="middle" fill="#dc2626">{}</text>"##,
                cy - 10.0,
                cy + 10.0,
                cy - 13.0,
                format(m, unit),
                x = x(m)
            );
        }
    }
    let _ = write!(
        out,
        r##"<text x="24" y="{}" font-size="12" fill="#6b7280">点は窓、箱は25〜75%点、線は5〜95%点、赤は中央値</text>"##,
        HEIGHT - 16.0
    );
}

fn scatter(out: &mut String, chart: &Value, unit: &str) {
    let points = chart["points"].as_array().cloned().unwrap_or_default();
    let x_unit = chart["x_unit"].as_str().unwrap_or("plain");
    let left = 72.0;
    let (x_lo, x_hi) = extent(points.iter().filter_map(|p| p["x"].as_f64()), 0.0);
    let (lo, hi) = extent(points.iter().filter_map(|p| p["y"].as_f64()), 0.0);
    let x = |v: f64| left + (v - x_lo) / (x_hi - x_lo) * (WIDTH - left - RIGHT);
    let y = |v: f64| TOP + (1.0 - (v - lo) / (hi - lo)) * (HEIGHT - TOP - BOTTOM);
    y_axis(out, left, lo, hi, &y, unit);
    for t in ticks(x_lo, x_hi, 6) {
        if x_unit == "count" && t.fract() != 0.0 {
            continue;
        }
        let _ = write!(
            out,
            r##"<text x="{:.1}" y="{}" font-size="12" text-anchor="middle" fill="#374151">{}</text>"##,
            x(t),
            HEIGHT - BOTTOM + 18.0,
            format(t, x_unit)
        );
    }
    let _ = write!(
        out,
        r##"<text x="{}" y="{}" font-size="12" text-anchor="end" fill="#6b7280">{}</text>"##,
        WIDTH - RIGHT,
        HEIGHT - BOTTOM + 36.0,
        escape(chart["x"].as_str().unwrap_or_default())
    );
    for p in &points {
        let (Some(px), Some(py)) = (p["x"].as_f64(), p["y"].as_f64()) else {
            continue;
        };
        let _ = write!(
            out,
            r##"<circle cx="{:.1}" cy="{:.1}" r="3.5" fill="{}" fill-opacity="0.6"/>"##,
            x(px),
            y(py),
            part_colour(p["part"].as_str().unwrap_or("none"))
        );
    }
}

fn band(out: &mut String, chart: &Value, unit: &str) {
    let at = numbers(&chart["at"]);
    let median = numbers(&chart["band"]["median"]);
    let (p05, p95) = (
        numbers(&chart["band"]["p05"]),
        numbers(&chart["band"]["p95"]),
    );
    let curves: Vec<(Vec<Option<f64>>, &str)> = chart["curves"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| (numbers(&c["values"]), c["part"].as_str().unwrap_or("none")))
        .collect();
    let sessions = chart["sessions"].as_f64().unwrap_or(1.0).max(1.0);
    if at.is_empty() {
        return;
    }
    let left = 72.0;
    let all = curves
        .iter()
        .flat_map(|(c, _)| c)
        .chain(&p05)
        .chain(&p95)
        .flatten()
        .copied();
    let (lo, hi) = extent(all, 0.0);
    let x = |t: f64| left + t / (sessions - 1.0).max(1.0) * (WIDTH - left - RIGHT);
    let y = |v: f64| TOP + (1.0 - (v - lo) / (hi - lo)) * (HEIGHT - TOP - BOTTOM);
    y_axis(out, left, lo, hi, &y, unit);
    for t in ticks(0.0, sessions - 1.0, 6) {
        let _ = write!(
            out,
            r##"<text x="{:.1}" y="{}" font-size="12" text-anchor="middle" fill="#374151">{t:.0}</text>"##,
            x(t),
            HEIGHT - BOTTOM + 18.0
        );
    }
    let _ = write!(
        out,
        r##"<text x="{}" y="{}" font-size="12" text-anchor="end" fill="#6b7280">窓の初日からの営業日</text>"##,
        WIDTH - RIGHT,
        HEIGHT - BOTTOM + 36.0
    );
    let path = |values: &[Option<f64>]| {
        let mut d = String::new();
        let mut open = false;
        for (t, v) in at.iter().zip(values) {
            match (t, v) {
                (Some(t), Some(v)) => {
                    let _ = write!(
                        d,
                        "{}{:.1},{:.1}",
                        if open { "L" } else { "M" },
                        x(*t),
                        y(*v)
                    );
                    open = true;
                }
                _ => open = false,
            }
        }
        d
    };
    // The windows first (opaque, so that overlaps compress), the band and the median over them.
    for (curve, part) in &curves {
        let _ = write!(
            out,
            r##"<path d="{}" fill="none" stroke="{}" stroke-width="1"/>"##,
            path(curve),
            curve_colour(part)
        );
    }
    // The band in runs of known days: a day without both percentiles breaks it, as it breaks
    // the median's line.
    let mut runs: Vec<Vec<(f64, f64, f64)>> = vec![Vec::new()];
    for (t, (a, b)) in at.iter().zip(p05.iter().zip(&p95)) {
        match (t, a, b) {
            (Some(t), Some(a), Some(b)) => runs.last_mut().expect("a run").push((*t, *a, *b)),
            _ if runs.last().is_some_and(|r| !r.is_empty()) => runs.push(Vec::new()),
            _ => {}
        }
    }
    for known in runs.iter().filter(|r| !r.is_empty()) {
        let mut d = String::new();
        for (k, (t, _, b)) in known.iter().enumerate() {
            let _ = write!(
                d,
                "{}{:.1},{:.1}",
                if k == 0 { "M" } else { "L" },
                x(*t),
                y(*b)
            );
        }
        for (t, a, _) in known.iter().rev() {
            let _ = write!(d, "L{:.1},{:.1}", x(*t), y(*a));
        }
        let _ = write!(
            out,
            r##"<path d="{d}Z" fill="#2563eb" fill-opacity="0.18"/>"##
        );
    }
    let _ = write!(
        out,
        r##"<line x1="{left}" x2="{}" y1="{y0:.1}" y2="{y0:.1}" stroke="#6b7280"/>"##,
        WIDTH - RIGHT,
        y0 = y(0.0)
    );
    let _ = write!(
        out,
        r##"<path d="{}" fill="none" stroke="#2563eb" stroke-width="2.5"/>"##,
        path(&median)
    );
    let _ = write!(
        out,
        r##"<text x="24" y="{}" font-size="12" fill="#6b7280">灰色は窓（最大100本）、青は日ごとの中央値、帯は5〜95%点（全部の窓から）</text>"##,
        HEIGHT - 16.0
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_are_written_in_their_unit() {
        assert_eq!(format(0.1234, "percent"), "12%");
        assert_eq!(format(0.01234, "percent"), "1.2%");
        assert_eq!(format(-0.0001, "percent"), "0%");
        assert_eq!(format(2777962.0, "count"), "2777962");
        assert_eq!(format(0.000615, "plain"), "0.000615");
        assert_eq!(format(-0.00208, "plain"), "-0.00208");
        assert_eq!(format(1234.6, "plain"), "1235");
        assert_eq!(format(0.0, "plain"), "0");
    }

    #[test]
    fn the_band_breaks_on_an_unknown_day() {
        let chart = json!({"kind": "band", "title": "t", "unit": "percent", "sessions": 4,
            "at": [0, 1, 2, 3],
            "band": {"median": [0.0, 0.1, 0.1, 0.2], "p05": [0.0, -0.1, null, -0.1], "p95": [0.0, 0.2, 0.3, 0.4]},
            "curves": []});
        let svg = svg(&chart);
        // Days 0–1 and day 3: two runs of the band.
        assert_eq!(svg.matches(r##"fill-opacity="0.18""##).count(), 2, "{svg}");
    }
}
