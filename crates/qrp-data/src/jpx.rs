//! Validation of an already-received JPX page (日本取引所グループ) of the delisting facts:
//! 上場廃止銘柄一覧 (`listing/stocks/delisted/`, with the yearly `archives-NN.html`) and 監理・整理銘柄の
//! 指定履歴 (`listing/market-alerts/supervision/01.html`). Both are one HTML table whose header
//! is checked, so a page the site has changed is rejected, never read by guess.

use crate::date::Date;
use crate::error::Rejection;

/// One row of 上場廃止銘柄一覧: the day the instrument is delisted (a future day for a
/// delisting already decided) and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delisted {
    pub date: Date,
    pub name: String,
    /// The four-character security code (`Z001`, `130A`).
    pub code: String,
    pub market: String,
    pub reason: String,
}

/// What a row of 指定履歴 says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Designation {
    /// 監理銘柄（確認中）指定
    SupervisionConfirming,
    /// 監理銘柄（審査中）指定
    SupervisionReviewing,
    /// 上場廃止の決定・整理銘柄指定
    DelistingDecided,
}

/// One row of 指定履歴.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Supervision {
    /// 指定年月日 (the day of the decision for `DelistingDecided`; a day not yet come for a
    /// designation listed ahead).
    pub date: Date,
    pub name: String,
    pub code: String,
    pub market: String,
    /// 解除年月日.
    pub released: Option<Date>,
    pub designation: Designation,
    pub note: String,
}

const DELISTED_HEADER: [&str; 5] = ["上場廃止日", "銘柄名", "コード", "市場区分", "上場廃止理由"];
const SUPERVISION_HEADER: [&str; 7] = [
    "指定年月日",
    "銘柄名",
    "コード",
    "市場区分（注）",
    "解除年月日",
    "内容",
    "備考",
];

/// The rows of a 上場廃止銘柄一覧 page, in the page's order.
pub fn delisted(html: &[u8]) -> Result<Vec<Delisted>, Rejection> {
    table(html, &DELISTED_HEADER)?
        .into_iter()
        .map(|cells| {
            Ok(Delisted {
                date: day(&cells[0])?,
                name: cells[1].clone(),
                code: code(&cells[2])?,
                market: cells[3].clone(),
                reason: cells[4].clone(),
            })
        })
        .collect()
}

/// The rows of a 指定履歴 page, in the page's order.
pub fn supervision(html: &[u8]) -> Result<Vec<Supervision>, Rejection> {
    table(html, &SUPERVISION_HEADER)?
        .into_iter()
        .map(|cells| {
            Ok(Supervision {
                date: day(&cells[0])?,
                name: cells[1].clone(),
                code: code(&cells[2])?,
                market: cells[3].clone(),
                released: match cells[4].as_str() {
                    "-" | "" => None,
                    text => Some(day(text)?),
                },
                designation: match cells[5].as_str() {
                    "監理銘柄（確認中）指定" => Designation::SupervisionConfirming,
                    "監理銘柄（審査中）指定" => Designation::SupervisionReviewing,
                    "上場廃止の決定・整理銘柄指定" => Designation::DelistingDecided,
                    _ => return Err(Rejection::JpxInvalidPage),
                },
                note: cells[6].clone(),
            })
        })
        .collect()
}

fn day(text: &str) -> Result<Date, Rejection> {
    let invalid = || Rejection::JpxInvalidPage;
    let b = text.as_bytes();
    if b.len() != 10 || b[4] != b'/' || b[7] != b'/' {
        return Err(invalid());
    }
    Date::parse(&text.replace('/', "-")).ok_or_else(invalid)
}

fn code(text: &str) -> Result<String, Rejection> {
    let b = text.as_bytes();
    if b.len() == 4
        && b.iter()
            .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
    {
        Ok(text.to_owned())
    } else {
        Err(Rejection::JpxInvalidPage)
    }
}

/// The body rows of the page's one table as their cells' text, after checking that the header
/// is `header` and that every row has as many cells. A table without rows is rejected: an
/// emptied page is not a day without delistings.
fn table(html: &[u8], header: &[&str]) -> Result<Vec<Vec<String>>, Rejection> {
    let invalid = Rejection::JpxInvalidPage;
    let html = std::str::from_utf8(html).map_err(|_| invalid)?;
    let start = html
        .match_indices("<table")
        .find(|(at, _)| html[at + 6..].starts_with(['>', ' ']))
        .ok_or(invalid)?
        .0;
    let end = html[start..].find("</table>").ok_or(invalid)? + start;
    let table = &html[start..end];
    if html[end..]
        .match_indices("<table")
        .any(|(at, _)| html[end + at + 6..].starts_with(['>', ' ']))
    {
        return Err(invalid);
    }
    let head_end = table.find("</thead>").ok_or(invalid)?;
    let heads: Vec<String> = elements(&table[..head_end], "th");
    // `市場区分<sup>（注）</sup>` reads as `市場区分 （注）`: compare without whitespace.
    let squeezed = |text: &str| text.split_whitespace().collect::<String>();
    if heads
        .iter()
        .map(|h| squeezed(h))
        .ne(header.iter().map(|h| squeezed(h)))
    {
        return Err(invalid);
    }
    let body = &table[head_end..];
    let mut rows = Vec::new();
    for row in elements_raw(body, "tr") {
        let cells = elements(row, "td");
        if cells.len() != header.len() {
            return Err(invalid);
        }
        rows.push(cells);
    }
    if rows.is_empty() {
        return Err(invalid);
    }
    Ok(rows)
}

/// The inner HTML of each `<tag ...>...</tag>` of `html`.
fn elements_raw<'a>(html: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find(&open) {
        let after = &rest[at + open.len()..];
        // `<th` must not match `<thead`, `<tr` not `<track`.
        if !after.starts_with(['>', ' ']) {
            rest = after;
            continue;
        }
        let Some(gt) = after.find('>') else { break };
        let inner = &after[gt + 1..];
        let Some(end) = inner.find(&close) else { break };
        out.push(&inner[..end]);
        rest = &inner[end + close.len()..];
    }
    out
}

/// The text of each `<tag>` of `html`: tags dropped (`<br>` is a space), entities decoded,
/// whitespace collapsed.
fn elements(html: &str, tag: &str) -> Vec<String> {
    elements_raw(html, tag).into_iter().map(text).collect()
}

fn text(inner: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in inner.chars() {
        match c {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/tests/fixtures/jpx/{name}.html",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    #[test]
    fn the_archive_page_lists_delistings_with_their_reasons() {
        let rows = delisted(&fixture("delisted_archive_01")).unwrap();
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].date, Date::parse("2025-12-29").unwrap());
        assert_eq!(rows[0].name, "架空工業（株）");
        assert_eq!(rows[0].code, "Z001");
        assert_eq!(rows[0].market, "スタンダード");
        assert_eq!(rows[0].reason, "架空製作所の完全子会社化（株式交換）");
        // A name broken over lines is one line.
        assert_eq!(rows[1].name, "（株）架空ケア");
    }

    #[test]
    fn the_current_page_lists_days_not_yet_come() {
        let rows = delisted(&fixture("delisted_now")).unwrap();
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].date, Date::parse("2027-04-01").unwrap());
        assert_eq!(rows[0].reason, "架空基準への不適合");
    }

    #[test]
    fn the_history_page_gives_the_designation_and_its_release() {
        let rows = supervision(&fixture("supervision_01")).unwrap();
        assert_eq!(rows.len(), 12);
        assert_eq!(rows[0].designation, Designation::SupervisionConfirming);
        assert_eq!(rows[0].date, Date::parse("2026-11-01").unwrap());
        assert_eq!(rows[0].released, None);
        assert_eq!(rows[0].note, "架空計画開示会社 （2030年10月31日）");
        assert!(
            rows.iter()
                .any(|r| r.designation == Designation::DelistingDecided && r.note.is_empty())
        );
    }

    #[test]
    fn a_page_the_site_has_changed_is_rejected() {
        let page = String::from_utf8(fixture("delisted_now")).unwrap();
        for broken in [
            page.replace("上場廃止理由", "理由"),
            page.replace("2027/04/01", "2027-04-01"),
            page.replace("<td class=\"a-center\">Z011</td>", "<td>Z0110</td>"),
            page.replace("</table>", "</table><table></table>"),
            page.replace("<table", "<tablex"),
        ] {
            assert_eq!(
                delisted(broken.as_bytes()).unwrap_err(),
                Rejection::JpxInvalidPage
            );
        }
        // Not a page of the other kind, and not a page without rows.
        assert!(supervision(&fixture("delisted_now")).is_err());
        let head = &page[..page.find("<tbody>").unwrap()];
        assert!(delisted(format!("{head}<tbody></tbody></table>").as_bytes()).is_err());
        let mut cells = page.clone();
        cells = cells.replacen("<td class=\"a-left\">架空基準への不適合</td>", "", 1);
        assert!(delisted(cells.as_bytes()).is_err());
    }
}
