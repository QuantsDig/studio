//! The editor's completion and Help (docs/spec/dsl.md §1): the input interfaces and their
//! fields, and every function with a Japanese summary, its arguments and a short example.
//! Names and arguments come from the checker's function table; only the text is here.

use qrp_dsl::{BinaryOp, Function, PositionField, PositionTypes, Reason, SNAPSHOT, TRACK, WHEN};
use serde::Serialize;

use crate::help_en;

/// The language of the texts of the Help (`?lang=` of `GET /api/features/help`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Lang {
    #[default]
    Ja,
    En,
}

impl Lang {
    /// `ja` or `en`; `None` for anything else.
    pub fn parse(text: &str) -> Option<Lang> {
        match text {
            "ja" => Some(Lang::Ja),
            "en" => Some(Lang::En),
            _ => None,
        }
    }
}

#[derive(Serialize, Debug)]
pub struct Help {
    pub interfaces: Vec<InterfaceHelp>,
    /// The fields of the held `position` (a Strategy's Exit and exit1). A snapshot or track is
    /// `position.snap.<name>` / `position.track.<name>` by the Strategy's own declarations.
    pub position: Vec<FieldHelp>,
    /// The words the grammar reserves, and where each may be written.
    pub keywords: Vec<KeywordHelp>,
    pub functions: Vec<FunctionHelp>,
    /// The operators, from the one that binds loosest to the one that binds tightest.
    pub operators: Vec<OperatorHelp>,
    /// Why a value is unknown: every reason code, as the screen shows it.
    pub reasons: Vec<ReasonHelp>,
}

#[derive(Serialize, Debug)]
pub struct OperatorHelp {
    pub symbol: &'static str,
    /// `binary` (between two operands) or `unary` (before one).
    pub place: &'static str,
    pub detail: &'static str,
}

#[derive(Serialize, Debug)]
pub struct ReasonHelp {
    pub code: &'static str,
    pub detail: &'static str,
}

/// What an operator written with a symbol does.
fn operator_text(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Or => {
            "または。どちらかが成り立てば成り立つ（片方が分からなくても、もう片方が成り立てば成り立つ）"
        }
        BinaryOp::And => {
            "かつ。両方が成り立てば成り立つ（片方が分からなくても、もう片方が成り立たなければ成り立たない）"
        }
        BinaryOp::Lt => "より小さい",
        BinaryOp::Le => "以下",
        BinaryOp::Gt => "より大きい",
        BinaryOp::Ge => "以上",
        BinaryOp::Eq => "等しい",
        BinaryOp::Ne => "等しくない",
        BinaryOp::Add => "足す（同じ単位どうし）",
        BinaryOp::Sub => "引く（同じ単位どうし）",
        BinaryOp::Mul => {
            "掛ける（単位を合成する。条件と数を掛けると、成り立つ日はその数、成り立たない日は0）"
        }
        BinaryOp::Div => "割る（単位を合成する。0で割ると ZERO_DENOMINATOR）",
        // Calls, not symbols: they are in the function table.
        BinaryOp::Max | BinaryOp::Min => "",
    }
}

/// What a reason says, in the words of the screen.
fn reason_text(reason: Reason) -> &'static str {
    match reason {
        Reason::MissingRow => "その日の行がない",
        Reason::MissingValue => "行はあるが値がない",
        Reason::IncompleteWindow => "窓の日数にまだ足りない（上場直後など）",
        Reason::IncompletePrefix => "開始点より前、または再帰計算の最初の値がまだない",
        Reason::NoEvent => {
            "bars_since・value_when・min_since・max_since・mean_since で、条件が最初に成り立つ日がまだない"
        }
        Reason::NonFiniteResult => "計算の結果が有限の数にならなかった",
        Reason::ZeroDenominator => "0で割った",
        Reason::ZeroStandardDeviation => "標準偏差が0",
        Reason::DomainError => "定義域の外（log に0以下を渡したなど）",
        Reason::UnknownGroupKey => "業種が分からない",
        Reason::EmptyAverageMembership => "集計する銘柄が1つもない",
        Reason::OutsidePrimaryMembership => "その日の対象の銘柄の集まりに入っていない",
        Reason::FilteredOut => "出力の対象外",
        Reason::MissingFreshRow => {
            "提供元の系列の読む行が、import 行の max_age より古い（行が無いこととは別。`alias._age` で古さを読める）"
        }
    }
}

#[derive(Serialize, Debug)]
pub struct KeywordHelp {
    pub name: &'static str,
    /// `feature_declaration` / `strategy_declaration` (the start of a declaration line),
    /// `declaration_modifier` (after `input` / `import`), `import_alias` (after an `import`'s asset),
    /// `track_line` (after a `track` line's expression), `start` (after `start=`), `expression`.
    pub place: &'static str,
    pub detail: &'static str,
}

#[derive(Serialize, Debug)]
pub struct InterfaceHelp {
    pub interface_id: &'static str,
    /// The asset a Strategy `import` names for this interface.
    pub asset_id: &'static str,
    pub label: &'static str,
    pub fields: Vec<FieldHelp>,
}

#[derive(Serialize, Debug)]
pub struct FieldHelp {
    pub name: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
}

#[derive(Serialize, Debug)]
pub struct FunctionHelp {
    pub name: &'static str,
    pub params: Vec<ParamHelp>,
    pub summary: &'static str,
    pub example: &'static str,
}

#[derive(Serialize, Debug)]
pub struct ParamHelp {
    pub name: &'static str,
    /// The value used when the argument is omitted; `None` when it is required.
    pub default: Option<i64>,
}

fn field(name: &'static str, label: &'static str, unit: &'static str) -> FieldHelp {
    FieldHelp { name, label, unit }
}

/// The label and unit of a fixed field of `position`; none for a snapshot or track (named by the Strategy).
fn position_text(field: PositionField) -> Option<(&'static str, &'static str)> {
    Some(match field {
        PositionField::BarsHeld => ("最初の約定からの営業日数（約定日は0）", "Int"),
        PositionField::EntryPrice => ("平均約定価格（slippage込み・手数料なし）", "Price<JPY>"),
        PositionField::FirstEntryPrice => ("最初の約定の価格", "Price<JPY>"),
        PositionField::HighSinceEntry => {
            ("最初の約定から判断日までの日足の高値の最大", "Price<JPY>")
        }
        PositionField::LowSinceEntry => {
            ("最初の約定から判断日までの日足の安値の最小", "Price<JPY>")
        }
        PositionField::CloseHighSinceEntry => {
            ("最初の約定から判断日までの終値の最大", "Price<JPY>")
        }
        PositionField::Lots => ("保有単元数（株数÷売買単元、切り捨て）", "Int"),
        PositionField::Stage => ("2段Exitの1段目の約定前は0、後は1", "Int"),
        PositionField::Snapshot(_) | PositionField::Track(_) => return None,
    })
}

fn keyword(name: &'static str, place: &'static str, detail: &'static str) -> KeywordHelp {
    KeywordHelp {
        name,
        place,
        detail,
    }
}

/// [`help`], with the texts of `lang`: the Japanese is the source, and the English
/// ([`crate::help_en`]) replaces it text by text. A text with no English stays Japanese (a test
/// fails when there is one, so the fallback is for a build the test has not seen).
pub fn help_in(lang: Lang) -> Help {
    let mut help = help();
    if lang == Lang::Ja {
        return help;
    }
    for interface in &mut help.interfaces {
        if let Some(label) = help_en::interface_label(interface.interface_id) {
            interface.label = label;
        }
        for field in &mut interface.fields {
            if let Some(label) = help_en::field_label(interface.interface_id, field.name) {
                field.label = label;
            }
        }
    }
    for field in &mut help.position {
        let parsed = PositionField::parse(field.name, &PositionTypes::default())
            .expect("the fixed fields of the Help parse");
        if let Some(label) = help_en::position_label(parsed) {
            field.label = label;
        }
    }
    for keyword in &mut help.keywords {
        if let Some(detail) = help_en::keyword_detail(keyword.name) {
            keyword.detail = detail;
        }
    }
    // The functions' order is that of `Function::ALL`, minus the ones read only over bars.
    let english: std::collections::HashMap<&str, &str> = Function::ALL
        .into_iter()
        .map(|f| (f.name(), help_en::function_summary(f)))
        .collect();
    for function in &mut help.functions {
        if let Some(summary) = english.get(function.name) {
            function.summary = summary;
        }
    }
    let binary = BinaryOp::WRITTEN.len();
    for (n, operator) in help.operators.iter_mut().enumerate() {
        operator.detail = match (n < binary, operator.symbol) {
            (true, _) => help_en::operator_text(BinaryOp::WRITTEN[n]),
            (false, "-") => help_en::NEGATE,
            (false, "!") => help_en::NOT,
            _ => operator.detail,
        };
    }
    for (reason, row) in Reason::ALL.into_iter().zip(&mut help.reasons) {
        row.detail = help_en::reason_text(reason);
    }
    help
}

pub fn help() -> Help {
    Help {
        keywords: vec![
            keyword("input", "feature_declaration", "使うデータの宣言"),
            keyword("import", "strategy_declaration", "使うデータの宣言"),
            keyword(
                SNAPSHOT,
                "strategy_declaration",
                "買った日の判断時点の値を保有中ずっと残す",
            ),
            keyword(TRACK, "strategy_declaration", "保有中の最大・最小を残す"),
            keyword(WHEN, "track_line", "条件が真の日だけ更新する"),
            keyword(
                "primary",
                "declaration_modifier",
                "母集団を決める主なデータ（input / import の後ろ）",
            ),
            keyword("as", "import_alias", "importしたデータに別名を付ける"),
            keyword("first", "start", "データの先頭から（start=first）"),
            keyword("true", "expression", "真"),
            keyword("false", "expression", "偽"),
        ],
        position: PositionField::NAMES
            .into_iter()
            .map(|name| {
                let field = PositionField::parse(name, &PositionTypes::default())
                    .expect("PositionField::NAMES are the fixed fields");
                let (label, unit) = position_text(field).expect("a fixed field has a text");
                FieldHelp { name, label, unit }
            })
            .collect(),
        interfaces: vec![
            InterfaceHelp {
                interface_id: "equity_bar",
                asset_id: "jquants.equity.daily",
                label: "日本株の日足",
                fields: vec![
                    field("open", "始値", "Price<JPY>"),
                    field("high", "高値", "Price<JPY>"),
                    field("low", "安値", "Price<JPY>"),
                    field("close", "終値", "Price<JPY>"),
                    field("volume", "出来高", "Volume"),
                    field("adj_open", "分割調整した始値", "AdjustedPrice<JPY>"),
                    field("adj_high", "分割調整した高値", "AdjustedPrice<JPY>"),
                    field("adj_low", "分割調整した安値", "AdjustedPrice<JPY>"),
                    field("adj_close", "分割調整した終値", "AdjustedPrice<JPY>"),
                    field("adj_volume", "分割調整した出来高", "AdjustedVolume"),
                    field("turnover", "売買代金（円）", "Price<JPY>^1·Volume^1"),
                    field(
                        "market_cap",
                        "時価総額（円、自己株式を除く）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field("adjustment_factor", "分割係数", "Ratio"),
                    field(
                        "topix100",
                        "TOPIX100相当（規模区分が Core30 か Large70）",
                        "Condition",
                    ),
                    field(
                        "loanable",
                        "貸借銘柄（制度信用で売れる。貸借信用区分が貸借）",
                        "Condition",
                    ),
                    field(
                        "market_code",
                        "市場区分のコード（0111 プライムは 111、スタンダード 112、グロース 113。2022-04 の再編より前は旧区分のコード）",
                        "Ratio",
                    ),
                    field(
                        "disclosed",
                        "決算短信・予想修正が使えるようになった日（大引け以降・時刻なしの開示は翌営業日）",
                        "Condition",
                    ),
                    field(
                        "sales",
                        "直近決算の売上高（円、期首からの累計）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "op",
                        "直近決算の営業利益（円、累計）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "np",
                        "直近決算の当期純利益（円、累計）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field("eps", "直近決算のEPS（円、分割調整なし）", "Price<JPY>"),
                    field("sales_yoy", "売上高の前年同期比（0.1 = +10%）", "Ratio"),
                    field("op_yoy", "営業利益の前年同期比", "Ratio"),
                    field("np_yoy", "純利益の前年同期比", "Ratio"),
                    field(
                        "op_vs_forecast",
                        "本決算の営業利益の、直前の会社予想に対する差",
                        "Ratio",
                    ),
                    field(
                        "np_vs_forecast",
                        "本決算の純利益の、直前の会社予想に対する差",
                        "Ratio",
                    ),
                    field(
                        "f_sales",
                        "最新の会社予想の売上高（円、通期）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "f_op",
                        "最新の会社予想の営業利益（円、通期）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "f_np",
                        "最新の会社予想の純利益（円、通期）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field("f_eps", "最新の会社予想のEPS（円）", "Price<JPY>"),
                    field(
                        "f_op_rev",
                        "会社予想の営業利益の修正率（同じ期の前の予想に対して）",
                        "Ratio",
                    ),
                    field("f_np_rev", "会社予想の純利益の修正率", "Ratio"),
                    field(
                        "eq",
                        "直近の決算短信で公表された自己資本（円。J-Quants の ShEq で、純資産 Eq とは別。総資産と対で、自己資本か総資産のどちらかを書く最新の短信から取る。どちらも書かない短信は前のまま。総資産だけ書く短信では不明になる）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "ta",
                        "直近の決算短信の総資産（円。自己資本と同じ短信の値で、その短信が書かなければ不明）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "bps",
                        "直近に書かれた1株当たり純資産（円、分割調整なし。分割調整前の `close` と組む）",
                        "Price<JPY>",
                    ),
                    field(
                        "roe",
                        "直近の本決算のROE（純利益 ÷ 同じ短信の期末自己資本。期中平均ではない。0.1 = 10%。自己資本が極小の企業は外れ値になる）",
                        "Ratio",
                    ),
                    field(
                        "div",
                        "直近に書かれた実績の年間配当（円/株、分割調整なし。分割調整前の `close` と組む）",
                        "Price<JPY>",
                    ),
                    field(
                        "f_div",
                        "最新の会社予想の年間配当（円/株、分割調整なし。分割調整前の `close` と組む）",
                        "Price<JPY>",
                    ),
                    field(
                        "cfo",
                        "直近の本決算の営業活動によるキャッシュ・フロー（円、通期。四半期の短信では変わらない。短信が書いていなければ不明）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "cfi",
                        "直近の本決算の投資活動によるキャッシュ・フロー（円、通期。支出が多ければ負）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "cff",
                        "直近の本決算の財務活動によるキャッシュ・フロー（円、通期）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "cash_eq",
                        "直近の本決算の期末の現金及び現金同等物（円）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "accounting_standard",
                        "直近の決算短信の会計基準（1=JP、2=US、3=JMIS、4=IFRS、5=Foreign、6=REIT。書類の種類が言わなければ不明）",
                        "Ratio",
                    ),
                    field(
                        "consolidated",
                        "直近の決算短信が連結なら1、単体なら0（書類の種類が言わなければ不明）",
                        "Ratio",
                    ),
                    field(
                        "restated",
                        "直近の決算と同じ期間・同じ決算期末の決算短信が、最初の1通のあとに何通続いたか（0=最初のまま。訂正の通数）",
                        "Ratio",
                    ),
                    field(
                        "earnings_in",
                        "次の決算発表予定日までの日数（暦日。その日の判断時点で公表済みの予定のうち、今日以降で最も近いもの。今日が予定日なら0。予定が不明・未定なら不明）",
                        "Ratio",
                    ),
                    field(
                        "earnings_in_sessions",
                        "次の決算発表予定日までの営業日数（`earnings_in` と同じ予定日。今日が予定日なら0、予定日が休業日ならその次の営業日までの数。休日は土日・祝日・年末年始の規則で数える。予定が不明・未定なら不明）",
                        "Ratio",
                    ),
                    field(
                        "earnings_in_1q",
                        "1Q（第1四半期）の決算発表予定日までの日数（暦日。今日が予定日なら0。その四半期の予定が不明・未定・過ぎていれば不明）",
                        "Ratio",
                    ),
                    field(
                        "earnings_in_2q",
                        "2Q（第2四半期）の決算発表予定日までの日数（暦日。`earnings_in_1q` と同じ）",
                        "Ratio",
                    ),
                    field(
                        "earnings_in_3q",
                        "3Q（第3四半期）の決算発表予定日までの日数（暦日。`earnings_in_1q` と同じ）",
                        "Ratio",
                    ),
                    field(
                        "earnings_in_fy",
                        "本決算の発表予定日までの日数（暦日。`earnings_in_1q` と同じ）",
                        "Ratio",
                    ),
                    field(
                        "next_period",
                        "次の決算発表（`earnings_in` で数えている、今日以降で最も近い予定日）が何Qか。1・2・3は1Q〜3Q、4は本決算。同じ日に2つあれば早いほう。予定が不明なら不明",
                        "Ratio",
                    ),
                    field(
                        "last_period",
                        "直近に公表された決算が何Qか。1・2・3は1Q〜3Q、4は本決算。まだ決算がなければ不明",
                        "Ratio",
                    ),
                    field(
                        "margin_short",
                        "信用取引の売り残（合計、株、分割調整なし。前の営業日までに公表された最新の残高。J-Quants Standard 以上で取り込んだ分だけ。無ければ不明）",
                        "Volume",
                    ),
                    field(
                        "margin_long",
                        "信用取引の買い残（合計、株、分割調整なし。前の営業日までに公表された最新の残高。J-Quants Standard 以上で取り込んだ分だけ。無ければ不明）",
                        "Volume",
                    ),
                    field(
                        "margin_short_negotiable",
                        "信用取引の売り残（一般信用、株、分割調整なし。前の営業日までに公表された最新の残高。J-Quants Standard 以上で取り込んだ分だけ。無ければ不明）",
                        "Volume",
                    ),
                    field(
                        "margin_long_negotiable",
                        "信用取引の買い残（一般信用、株、分割調整なし。前の営業日までに公表された最新の残高。J-Quants Standard 以上で取り込んだ分だけ。無ければ不明）",
                        "Volume",
                    ),
                    field(
                        "margin_short_standardized",
                        "信用取引の売り残（制度信用、株、分割調整なし。前の営業日までに公表された最新の残高。J-Quants Standard 以上で取り込んだ分だけ。無ければ不明）",
                        "Volume",
                    ),
                    field(
                        "margin_long_standardized",
                        "信用取引の買い残（制度信用、株、分割調整なし。前の営業日までに公表された最新の残高。J-Quants Standard 以上で取り込んだ分だけ。無ければ不明）",
                        "Volume",
                    ),
                    field(
                        "margin_short_value",
                        "信用取引の売り残（合計、円。前の営業日までに公表された最新の残高。取得元が金額を出す日の分だけで、無ければ不明。J-Quants Standard 以上で取り込んだ分だけ。無ければ不明）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "margin_long_value",
                        "信用取引の買い残（合計、円。前の営業日までに公表された最新の残高。取得元が金額を出す日の分だけで、無ければ不明。J-Quants Standard 以上で取り込んだ分だけ。無ければ不明）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "margin_short_negotiable_value",
                        "信用取引の売り残（一般信用、円。前の営業日までに公表された最新の残高。取得元が金額を出す日の分だけで、無ければ不明。J-Quants Standard 以上で取り込んだ分だけ。無ければ不明）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "margin_long_negotiable_value",
                        "信用取引の買い残（一般信用、円。前の営業日までに公表された最新の残高。取得元が金額を出す日の分だけで、無ければ不明。J-Quants Standard 以上で取り込んだ分だけ。無ければ不明）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "margin_short_standardized_value",
                        "信用取引の売り残（制度信用、円。前の営業日までに公表された最新の残高。取得元が金額を出す日の分だけで、無ければ不明。J-Quants Standard 以上で取り込んだ分だけ。無ければ不明）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "margin_long_standardized_value",
                        "信用取引の買い残（制度信用、円。前の営業日までに公表された最新の残高。取得元が金額を出す日の分だけで、無ければ不明。J-Quants Standard 以上で取り込んだ分だけ。無ければ不明）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "margin_age",
                        "読んでいる信用残高が何日前のものか（残高の日〔申込日〕からその日までの暦日）",
                        "Ratio",
                    ),
                    field(
                        "alert_short",
                        "日々公表の売り残（合計、株、分割調整なし）。前の営業日までに公表された最新の行。公表が終わった後も最後の行を読み続けるので alert_age で古さを見る。J-Quants Standard 以上で取り込んだ分だけ。無ければ不明",
                        "Volume",
                    ),
                    field(
                        "alert_short_change",
                        "日々公表の売り残の前日比（株。前日に公表が無ければ不明）（読む行は alert_short と同じ）",
                        "Volume",
                    ),
                    field(
                        "alert_short_ratio",
                        "日々公表の売り残の、上場株数に対する比（%）（読む行は alert_short と同じ）",
                        "Ratio",
                    ),
                    field(
                        "alert_long",
                        "日々公表の買い残（合計、株、分割調整なし）（読む行は alert_short と同じ）",
                        "Volume",
                    ),
                    field(
                        "alert_long_change",
                        "日々公表の買い残の前日比（株。前日に公表が無ければ不明）（読む行は alert_short と同じ）",
                        "Volume",
                    ),
                    field(
                        "alert_long_ratio",
                        "日々公表の買い残の、上場株数に対する比（%）（読む行は alert_short と同じ）",
                        "Ratio",
                    ),
                    field(
                        "alert_short_long_ratio",
                        "日々公表の取組比率（%、取得元の値のまま）（読む行は alert_short と同じ）",
                        "Ratio",
                    ),
                    field(
                        "alert_short_negotiable",
                        "日々公表の売り残（一般信用、株）（読む行は alert_short と同じ）",
                        "Volume",
                    ),
                    field(
                        "alert_short_negotiable_change",
                        "日々公表の売り残（一般信用）の前日比（株）（読む行は alert_short と同じ）",
                        "Volume",
                    ),
                    field(
                        "alert_short_standardized",
                        "日々公表の売り残（制度信用、株）（読む行は alert_short と同じ）",
                        "Volume",
                    ),
                    field(
                        "alert_short_standardized_change",
                        "日々公表の売り残（制度信用）の前日比（株）（読む行は alert_short と同じ）",
                        "Volume",
                    ),
                    field(
                        "alert_long_negotiable",
                        "日々公表の買い残（一般信用、株）（読む行は alert_short と同じ）",
                        "Volume",
                    ),
                    field(
                        "alert_long_negotiable_change",
                        "日々公表の買い残（一般信用）の前日比（株）（読む行は alert_short と同じ）",
                        "Volume",
                    ),
                    field(
                        "alert_long_standardized",
                        "日々公表の買い残（制度信用、株）（読む行は alert_short と同じ）",
                        "Volume",
                    ),
                    field(
                        "alert_long_standardized_change",
                        "日々公表の買い残（制度信用）の前日比（株）（読む行は alert_short と同じ）",
                        "Volume",
                    ),
                    field(
                        "alert_restricted",
                        "読んでいる日々公表の行の公表理由に「東証の信用取引の規制措置」がある（読む行は alert_short と同じ。行が無ければ不明）",
                        "Condition",
                    ),
                    field(
                        "alert_daily_publication",
                        "読んでいる日々公表の行の公表理由に「日々公表銘柄」がある（読む行は alert_short と同じ。行が無ければ不明）",
                        "Condition",
                    ),
                    field(
                        "alert_monitoring",
                        "読んでいる日々公表の行の公表理由に「特別注意銘柄」がある（読む行は alert_short と同じ。行が無ければ不明）",
                        "Condition",
                    ),
                    field(
                        "alert_restricted_by_jsf",
                        "読んでいる日々公表の行の公表理由に「日証金の貸株申込制限」がある（読む行は alert_short と同じ。行が無ければ不明）",
                        "Condition",
                    ),
                    field(
                        "alert_precaution_by_jsf",
                        "読んでいる日々公表の行の公表理由に「日証金の貸株注意喚起」がある（読む行は alert_short と同じ。行が無ければ不明）",
                        "Condition",
                    ),
                    field(
                        "alert_unclear",
                        "読んでいる日々公表の行の公表理由に「不明確な情報等による注意喚起」がある（読む行は alert_short と同じ。行が無ければ不明）",
                        "Condition",
                    ),
                    field(
                        "alert_regulation",
                        "読んでいる日々公表の行の東証の規制区分（002 日々公表は 2、003〜006 は規制の1〜4次、101 は規制解除、102 は監理。書かれていなければ不明）",
                        "Ratio",
                    ),
                    field(
                        "alert_age",
                        "読んでいる日々公表の行が何日前の残高か（残高の日〔申込日〕からその日までの暦日）",
                        "Ratio",
                    ),
                    field(
                        "short_pos_ratio",
                        "空売り残高報告の残高割合の合計（発行済株式に対する小数の割合。0.012 は 1.2%）。前の営業日までに公表された報告のうち、報告者ごとに最後に公表された報告が 0.5% 以上のものを足す。0.5% 未満の残高は公表されないので含まない。銘柄に報告が1件も無ければ不明。J-Quants Standard 以上で取り込んだ分だけ",
                        "Ratio",
                    ),
                    field(
                        "short_pos_shares",
                        "空売り残高報告の残高の株数の合計（数える報告は short_pos_ratio と同じ。分割調整なし。株数の書かれていない報告があれば不明）",
                        "Volume",
                    ),
                    field(
                        "short_pos_holders",
                        "空売り残高が 0.5% 以上と公表されている報告者の数（数える報告は short_pos_ratio と同じ。同じ報告者でもファンドが違えば別に数える）",
                        "Ratio",
                    ),
                    field(
                        "short_pos_age",
                        "その銘柄の空売り残高報告が最後に公表された日からの暦日",
                        "Ratio",
                    ),
                    field(
                        "topix_open",
                        "TOPIX のその日の始値（指数の値。その日の足が無ければ不明）",
                        "Ratio",
                    ),
                    field(
                        "topix_high",
                        "TOPIX のその日の高値（指数の値。その日の足が無ければ不明）",
                        "Ratio",
                    ),
                    field(
                        "topix_low",
                        "TOPIX のその日の安値（指数の値。その日の足が無ければ不明）",
                        "Ratio",
                    ),
                    field(
                        "topix_close",
                        "TOPIX のその日の終値（指数の値。その日の足が無ければ不明）",
                        "Ratio",
                    ),
                    field(
                        "sector_index_open",
                        "その銘柄の東証33業種の業種別指数の、その日の始値（指数の値。業種はその日に有効な分類。J-Quants Standard 以上で取り込んだ分だけ。その日の足が無ければ不明）",
                        "Ratio",
                    ),
                    field(
                        "sector_index_high",
                        "その銘柄の東証33業種の業種別指数の、その日の高値（指数の値。業種はその日に有効な分類。J-Quants Standard 以上で取り込んだ分だけ。その日の足が無ければ不明）",
                        "Ratio",
                    ),
                    field(
                        "sector_index_low",
                        "その銘柄の東証33業種の業種別指数の、その日の安値（指数の値。業種はその日に有効な分類。J-Quants Standard 以上で取り込んだ分だけ。その日の足が無ければ不明）",
                        "Ratio",
                    ),
                    field(
                        "sector_index_close",
                        "その銘柄の東証33業種の業種別指数の、その日の終値（指数の値。業種はその日に有効な分類。J-Quants Standard 以上で取り込んだ分だけ。その日の足が無ければ不明）",
                        "Ratio",
                    ),
                    field(
                        "sector_code",
                        "東証33業種のコード（その日に有効な分類。3700 は輸送用機器）",
                        "Ratio",
                    ),
                    field(
                        "sector_sell_ex_short",
                        "その銘柄の33業種の、空売りでない売りの売買代金（円。前の営業日までに出た最新の日の分。J-Quants Standard 以上で取り込んだ分だけ。無ければ不明）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "sector_short_restricted",
                        "その銘柄の33業種の、価格規制ありの空売りの売買代金（円。`sector_sell_ex_short` と同じ日の分）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "sector_short_other",
                        "その銘柄の33業種の、価格規制なしの空売りの売買代金（円。`sector_sell_ex_short` と同じ日の分）",
                        "Price<JPY>^1·Volume^1",
                    ),
                    field(
                        "sector_short_age",
                        "読んでいる業種別空売りが何日前のものか（その日からの暦日）",
                        "Ratio",
                    ),
                ],
            },
            InterfaceHelp {
                interface_id: "sector33",
                asset_id: "jquants.classification.sector33",
                label: "東証33業種",
                fields: vec![field("value", "業種キー", "GroupKey")],
            },
            InterfaceHelp {
                interface_id: "usdjpy",
                asset_id: "boj.fx.usdjpy",
                label: "ドル円（日本銀行、東京17時。2営業日前の値、市場で1つ）",
                fields: vec![field("rate", "1ドルあたりの円", "JPY/USD")],
            },
        ],
        operators: BinaryOp::WRITTEN
            .into_iter()
            .map(|op| OperatorHelp {
                symbol: op.symbol(),
                place: "binary",
                detail: operator_text(op),
            })
            .chain([
                OperatorHelp {
                    symbol: "-",
                    place: "unary",
                    detail: "符号を反転する（-x）",
                },
                OperatorHelp {
                    symbol: "!",
                    place: "unary",
                    detail: "条件を否定する。比較に付けるときは括弧で包む（!(a > b)）",
                },
            ])
            .collect(),
        reasons: Reason::ALL
            .into_iter()
            .map(|reason| ReasonHelp {
                code: reason.code(),
                detail: reason_text(reason),
            })
            .collect(),
        functions: Function::ALL
            .into_iter()
            // The swing points and the nearest shapes are read only by the expressions over FX bars: not offered
            // where a Feature is written.
            .filter(|f| !f.is_of_bars())
            .map(|f| {
                let (summary, example) = text(f);
                FunctionHelp {
                    name: f.name(),
                    params: f
                        .params()
                        .iter()
                        .map(|p| ParamHelp {
                            name: p.name,
                            default: p.default,
                        })
                        .collect(),
                    summary,
                    example,
                }
            })
            .collect(),
    }
}

/// The Japanese summary and a short example of one function (meanings: dsl.md §5).
fn text(function: Function) -> (&'static str, &'static str) {
    match function {
        Function::Abs => ("絶対値", "abs(pct_change(c.close))"),
        Function::Sign => (
            "符号（正なら1、0なら0、負なら-1）。単位のない数",
            "sign(pct_change(c.close))",
        ),
        Function::Log => (
            "自然対数。0以下の入力は DOMAIN_ERROR",
            "log(c.close / lag(c.close, 1))",
        ),
        Function::Sqrt => (
            "平方根。負の入力は DOMAIN_ERROR",
            "sqrt(c.volume / lag(c.volume, 1))",
        ),
        Function::Clip => (
            "値を lower 以上 upper 以下に制限する（lower <= upper）",
            "clip(pct_change(c.close), -0.1, 0.1)",
        ),
        Function::Max => (
            "2つの値の大きい方（点演算、同じ単位。片方が分からなければ分からない）",
            "max(c.high - c.low, abs(c.high - lag(c.close, 1)))",
        ),
        Function::Min => (
            "2つの値の小さい方（点演算、同じ単位。片方が分からなければ分からない）",
            "min(c.close, c.open)",
        ),
        Function::If => (
            "条件が成り立つ日は then、成り立たない日は else の値（点演算、then と else は同じ単位か、どちらもCondition）。条件が分からない日は分からない。選ばれない側が分からなくても影響しない",
            "if(c.close > rolling_mean(c.close, 25), 3, 1.5) * rolling_std(pct_change(c.close), 20)",
        ),
        Function::Random => (
            "0以上1未満の乱数。seed（整数literalか$parameter）と銘柄と日だけで決まる固定の値で、窓・再開・日バッチでも同じ。seedが違えば別の列",
            "random(1) < 0.02",
        ),
        Function::Weekday => (
            "判断日の曜日（月=1〜金=5）。市場の値で、全銘柄に同じ値",
            "weekday() != 5 & c.close > 0",
        ),
        Function::WeekIndex => (
            "判断日の暦週の通し番号（月曜始まり。1970-01-05の週が0）。市場の値で、日付だけから決まる。週が変わった日は week_index() != lag(week_index(), 1)",
            "week_index() != lag(week_index(), 1) & c.close > 0",
        ),
        Function::MonthIndex => (
            "判断日の暦月の通し番号（1970-01が0）。市場の値で、日付だけから決まる。月が変わった日は month_index() != lag(month_index(), 1)",
            "month_index() != lag(month_index(), 1) & c.close > 0",
        ),
        Function::IsFinite => (
            "値が有限か（条件）。値が分からない日は unknown",
            "is_finite(c.close / c.open)",
        ),
        Function::IsKnown => (
            "値が分かるか（条件）。分からない日は false",
            "is_known(c.volume)",
        ),
        Function::Between => (
            "lower 以上 upper 以下か（条件、両端を含む）",
            "between(pct_change(c.close), -0.02, 0.02)",
        ),
        Function::DigitalScore => (
            "区間内（両端を含む）で1、外で0",
            "digital_score(pct_change(c.close), 0, 0.05)",
        ),
        Function::LinearScore => (
            "(x-lower)/(upper-lower) を0〜1に制限した値（lower < upper）",
            "linear_score(pct_change(c.close, 20), -0.1, 0.1)",
        ),
        Function::NormalScore => (
            "exp(-0.5·((x-center)/width)²)（width > 0）",
            "normal_score(pct_change(c.close), 0, 0.02)",
        ),
        Function::Lag => (
            "periods 観測前の値（暦日ではない。値が欠けた日は数えない）",
            "lag(c.close, 5)",
        ),
        Function::Difference => ("periods 観測前との差 x(t)-x(t-n)", "difference(c.close, 1)"),
        Function::PctChange => (
            "periods 観測前からの変化率 x(t)/x(t-n)-1",
            "pct_change(c.adj_close, 20)",
        ),
        Function::RollingMean => (
            "直近 window 観測の平均（完全窓。値が欠けた日は飛ばして数える）",
            "rolling_mean(c.volume, 20)",
        ),
        Function::Wma => (
            "直近 window 観測の加重移動平均（新しい日ほど重く、重みは window, window-1, …, 1 で window(window+1)/2 で割る。完全窓。値が欠けた日は飛ばして数える）",
            "wma(c.adj_close, 5) / c.adj_close",
        ),
        Function::RollingSum => (
            "直近 window 観測の合計（完全窓）",
            "rolling_sum(c.volume, 5)",
        ),
        Function::RollingMin => (
            "直近 window 観測の最小値（完全窓）",
            "rolling_min(c.low, 20)",
        ),
        Function::RollingMax => (
            "直近 window 観測の最大値（完全窓）",
            "rolling_max(c.high, 20)",
        ),
        Function::RollingMedian => (
            "直近 window 観測の中央値（完全窓。window が偶数なら中の2つの平均。値が欠けた日は飛ばして数える。同じ値だけの窓はちょうどその値）",
            "rolling_median(c.close, 5)",
        ),
        Function::Alma => (
            "直近 window 観測の ALMA（Arnaud Legoux の移動平均。窓の重みがガウス形で、offset（0〜1）の位置が一番重く、sigma（正）が大きいほど山が細い。重みは exp(-(i-m)²/(2s²))、m = offset·(window-1)、s = window/sigma、i は古い方から 0。完全窓。Pine の ta.alma の既定は offset 0.85・sigma 6 で、ここでは書く。同じ値だけの窓はちょうどその値）",
            "alma(c.close, 9, 0.85, 6)",
        ),
        Function::RollingStd => (
            "直近 window 観測の標本標準偏差（ddof=1、pandas と同じ。window >= 2）。ddof=0 と書くと母標準偏差（n で割る。チャートソフトのボリンジャーバンドの多くと同じで、標本とは20観測で幅が約2.6%違う）: rolling_std(x, 20, ddof=0)",
            "rolling_std(pct_change(c.adj_close), 20)",
        ),
        Function::RollingMeanAbsDev => (
            "直近 window 観測の平均絶対偏差（窓の平均からの差の絶対値の平均。窓は完全窓。CCIの分母に使う）",
            "rolling_mean_abs_dev((c.adj_high + c.adj_low + c.adj_close) / 3, 20)",
        ),
        Function::RollingZscore => (
            "直近 window 観測の平均と標本標準偏差による標準化",
            "rolling_zscore(c.volume, 20)",
        ),
        Function::RollingRank => (
            "直近 window 観測の中での今日の値の百分位順位（0〜1。rank と同じ平均順位。window >= 2）。例: 直近60日の市場リターンで下位5%の日",
            "rolling_rank(mean(pct_change(c.adj_close)), 60) <= 0.05",
        ),
        Function::RollingCorr => (
            "直近 window 観測での x と y の相関係数（-1〜1、window >= 2）。分散が0なら ZERO_DENOMINATOR",
            "rolling_corr(pct_change(c.adj_close), pct_change(c.adj_volume), 20)",
        ),
        Function::RollingBeta => (
            "直近 window 観測での y に対する x の回帰係数 cov(x,y)/var(y)（window >= 2）",
            "rolling_beta(pct_change(c.adj_close), pct_change(c.adj_volume), 60)",
        ),
        Function::RollingCorrWhen => (
            "直近 window 観測のうち condition が true の日だけでの x と y の相関係数（-1〜1。true の日が2日未満なら ZERO_DENOMINATOR）",
            "rolling_corr_when(mean(pct_change(c.adj_close)) < 0, pct_change(c.adj_close), mean(pct_change(c.adj_close)), 120)",
        ),
        Function::RollingBetaWhen => (
            "直近 window 観測のうち condition が true の日だけでの y に対する x の回帰係数（例: 市場が下げた日だけのβ。true の日が2日未満なら ZERO_DENOMINATOR）",
            "rolling_beta_when(mean(pct_change(c.adj_close)) < 0, pct_change(c.adj_close), mean(pct_change(c.adj_close)), 120)",
        ),
        Function::Ema => (
            "start からの指数移動平均（α=2/(span+1)。span 観測目に最初の span 個の平均を初期値にし、以後 (1-α)·前回+α·x。start が違えば値も少し違う）",
            "ema(c.adj_close, 12, start=first) / c.adj_close",
        ),
        Function::WilderMean => (
            "start を1観測目とするWilder平均（period 観測目から値が出る。start が違えば値も少し違う。start=first はデータの先頭から、入力が読める最初の日。日付も書ける）",
            "wilder_mean(abs(difference(c.close)), 14, start=first)",
        ),
        Function::CumulativeMax => (
            "start からの累積最大",
            "cumulative_max(c.close, start=first)",
        ),
        Function::CumulativeSum => (
            "start からの累積和。cumulative_sum(c.close * 0 + 1, start=first) は start 以後の観測数で、start より後に上場した銘柄では上場からの日数になる（J-Quants は上場日を出さないので、start 以前からの銘柄は start からの数。start はデータの先頭より後に）",
            "cumulative_sum(log(1 + pct_change(c.adj_close)), start=first)",
        ),
        Function::BarsSince => (
            "条件が最後に true になってからの観測数（Int）",
            "bars_since(c.close > lag(c.close, 1), start=first)",
        ),
        Function::ValueWhen => (
            "条件が最後に true になった日の x の値（start から。まだ一度も true でなければ NO_EVENT）。nth=n（1〜8、既定1）で、直近から数えて n 番目に true になった日の x（n 回に満たなければ NO_EVENT）",
            "value_when(lag(c.adj_close, 3) == rolling_max(c.adj_close, 7), lag(c.adj_close, 3), start=first, nth=2)",
        ),
        Function::MinSince => (
            "条件が最後に true になった日から今日までの x の最小（その日と今日を含む。窓の長さの上限なし。start から。まだ一度も true でなければ NO_EVENT。その間に x や条件が分からない日（値が空など）があれば、次に条件が true になるまで分からない。行のない日は数えず飛ばす）",
            "min_since(c.close > rolling_mean(c.close, 25), c.adj_low, start=first)",
        ),
        Function::MaxSince => (
            "条件が最後に true になった日から今日までの x の最大（min_since と同じ規則）",
            "max_since(c.close > rolling_mean(c.close, 25), c.adj_high, start=first)",
        ),
        Function::MeanSince => (
            "条件が最後に true になった日から今日までの x の平均（min_since と同じ規則）",
            "mean_since(c.close > rolling_mean(c.close, 25), c.adj_close, start=first)",
        ),
        Function::Rci => (
            "順位相関指数（値域 -1〜1。×100 すると一般的な表示になる。window >= 2）",
            "rci(c.close, 9)",
        ),
        Function::Rank => (
            "当日の母集団での百分位順位（0〜1。x が分からない銘柄は数えず、その銘柄は分からないまま）",
            "rank(pct_change(c.adj_close, 20))",
        ),
        Function::GroupRank => (
            "当日の業種内での百分位順位（0〜1。x か業種が分からない銘柄は数えない）",
            "group_rank(pct_change(c.adj_close, 20), s)",
        ),
        Function::SwingPrice => (
            "交互にそろえた山・谷のうち、直近から n 番目の値（確定は k 本あと。FXの足の式だけ）",
            "swing_price(m.high, m.low, 3)",
        ),
        Function::SwingSide => (
            "直近から n 番目の点が山なら 1、谷なら -1（FXの足の式だけ）",
            "swing_side(m.high, m.low, 3)",
        ),
        Function::SwingBars => (
            "直近から n 番目の点の足から何本たったか（FXの足の式だけ）",
            "swing_bars(m.high, m.low, 3)",
        ),
        Function::SwingEvent => (
            "その足で山谷の列に起きたこと（0 なし、1 新しい点、2 最後の点の入れ替え、3 捨てた。FXの足の式だけ）",
            "swing_event(m.high, m.low, 3)",
        ),
        Function::SwingOpen => (
            "最後の点のあとの仮の点（谷のあとの最高値、山のあとの最安値。FXの足の式だけ）",
            "swing_open(m.high, m.low, 3)",
        ),
        Function::SupertrendLine => (
            "2本の帯を追う線。終値が上の帯を上抜くまでは上の帯、下の帯を下抜くまでは下の帯（FXの足の式だけ）",
            "supertrend_line(m.high + 0.3, m.low - 0.3, m.close)",
        ),
        Function::SupertrendSide => (
            "その線が下の帯（終値が上）なら 1、上の帯（終値が下）なら -1（FXの足の式だけ）",
            "supertrend_side(m.high + 0.3, m.low - 0.3, m.close)",
        ),
        Function::KnnEmbed => (
            "形（s の直近 m 個を step 本おき）が今の足に近い過去の足 k 本について、その後 h 本の x の変化率の平均（h 本たって結果が出た足だけ。lookback 本前まで。FXの足の式だけ）",
            "knn_embed(rolling_zscore(m.close, 24), m.close, 6, 4, 24, 20, 3000)",
        ),
        Function::KnnCount => (
            "knn_embed が見つけた近い過去の足の本数（k 本まで。FXの足の式だけ）",
            "knn_count(rolling_zscore(m.close, 24), m.close, 6, 4, 24, 20, 3000)",
        ),
        Function::KnnDistance => (
            "knn_embed が見つけた近い過去の足までの距離の平均（s の単位。FXの足の式だけ）",
            "knn_distance(rolling_zscore(m.close, 24), m.close, 6, 4, 24, 20, 3000)",
        ),
        Function::TopN => (
            "当日の母集団で x の大きい方から n 件なら true（同値は銘柄コード順、x が分からない銘柄は数えない）",
            "top_n(lag(c.turnover, 1), 100)",
        ),
        Function::GroupTopN => (
            "当日の業種内で x の大きい方から n 件なら true",
            "group_top_n(lag(c.market_cap, 1), s, 5)",
        ),
        Function::MonthStart => (
            "その日を含む月の最初の観測日の前日（前月最後の観測日）の値。月の間は同じ値",
            "month_start(c.market_cap)",
        ),
        Function::Sum => (
            "当日の母集団の合計（市場）。欠けでない理由（0で割ったなど）で分からない銘柄が1つでもあると不明",
            "sum(c.volume)",
        ),
        Function::Count => (
            "当日の母集団で値が分かる件数（市場）。欠けでない理由（0で割ったなど）で分からない銘柄が1つでもあると不明",
            "count(c.close)",
        ),
        Function::Mean => (
            "当日の母集団の平均（市場）。欠けでない理由（0で割ったなど）で分からない銘柄が1つでもあると不明",
            "mean(pct_change(c.adj_close))",
        ),
        Function::GroupSum => (
            "当日の業種ごとの合計。欠けでない理由（0で割ったなど）で分からない銘柄が1つでもあると不明",
            "group_sum(c.volume, s)",
        ),
        Function::GroupCount => (
            "当日の業種ごとの値が分かる件数。欠けでない理由（0で割ったなど）で分からない銘柄が1つでもあると不明",
            "group_count(c.close, s)",
        ),
        Function::GroupMean => (
            "当日の業種ごとの平均。欠けでない理由（0で割ったなど）で分からない銘柄が1つでもあると不明",
            "group_mean(pct_change(c.adj_close), s)",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The editor completes exactly the fields the checker accepts: both read `EQUITY_BAR_FIELDS`.
    #[test]
    fn help_lists_every_field_the_checker_accepts() {
        let help = help();
        let equity = help
            .interfaces
            .iter()
            .find(|i| i.interface_id == "equity_bar")
            .unwrap();
        let listed: BTreeSet<_> = equity.fields.iter().map(|f| f.name).collect();
        let accepted: BTreeSet<_> = qrp_dsl::EQUITY_BAR_FIELDS.iter().map(|(n, _)| *n).collect();
        assert_eq!(listed, accepted);
        assert_eq!(equity.fields.len(), listed.len(), "a field is listed twice");
    }

    /// Every reserved word is in the Help's keywords, so the editor can complete it.
    #[test]
    fn help_lists_the_reserved_words() {
        let listed: BTreeSet<_> = help().keywords.iter().map(|k| k.name).collect();
        for word in qrp_dsl::RESERVED_ALIASES {
            assert!(listed.contains(word), "{word} is reserved but not in Help");
        }
    }

    #[test]
    fn help_lists_every_position_field() {
        let help = help();
        let listed: Vec<_> = help.position.iter().map(|f| f.name).collect();
        assert_eq!(listed, PositionField::NAMES);
    }

    /// Every operator the Help lists is read by the checker, and the list has every symbol
    /// the parser takes (the unary ones aside, `WRITTEN` is the parser's table).
    #[test]
    fn help_lists_the_operators_the_checker_reads() {
        let help = help();
        for op in &help.operators {
            assert!(!op.detail.is_empty(), "{}", op.symbol);
            let formula = match (op.place, op.symbol) {
                ("unary", "!") => "!(c.close > c.open)".to_owned(),
                ("unary", symbol) => format!("{symbol}c.close"),
                (_, "&" | "|") => format!("c.close > c.open {} c.close > c.low", op.symbol),
                (_, symbol) => format!("c.close {symbol} c.open"),
            };
            let source = format!("input primary c: equity_bar\n{formula}");
            let read = crate::compile(&source, &[], &qrp_dsl::expand::NoFeatures);
            assert!(
                read.is_ok(),
                "{formula}: {:?}",
                read.err().map(|e| e.message)
            );
        }
        let binary = help.operators.iter().filter(|o| o.place == "binary");
        assert_eq!(binary.count(), BinaryOp::WRITTEN.len());
    }

    #[test]
    fn help_lists_every_reason_with_its_code() {
        let help = help();
        let codes: Vec<_> = help.reasons.iter().map(|r| r.code).collect();
        let all: Vec<_> = Reason::ALL.into_iter().map(Reason::code).collect();
        assert_eq!(codes, all);
        assert!(help.reasons.iter().all(|r| !r.detail.is_empty()));
    }
}

#[cfg(test)]
mod english {
    use super::*;

    /// Every text of the Help the Japanese has, as `(where, japanese, english)`.
    fn pairs() -> Vec<(String, &'static str, &'static str)> {
        let (ja, en) = (help_in(Lang::Ja), help_in(Lang::En));
        let mut out = Vec::new();
        for (a, b) in ja.interfaces.iter().zip(&en.interfaces) {
            out.push((format!("interface {}", a.interface_id), a.label, b.label));
            for (x, y) in a.fields.iter().zip(&b.fields) {
                out.push((
                    format!("field {}.{}", a.interface_id, x.name),
                    x.label,
                    y.label,
                ));
            }
        }
        for (a, b) in ja.position.iter().zip(&en.position) {
            out.push((format!("position {}", a.name), a.label, b.label));
        }
        for (a, b) in ja.keywords.iter().zip(&en.keywords) {
            out.push((format!("keyword {}", a.name), a.detail, b.detail));
        }
        for (a, b) in ja.functions.iter().zip(&en.functions) {
            out.push((format!("function {}", a.name), a.summary, b.summary));
        }
        for (a, b) in ja.operators.iter().zip(&en.operators) {
            out.push((format!("operator {}", a.symbol), a.detail, b.detail));
        }
        for (a, b) in ja.reasons.iter().zip(&en.reasons) {
            out.push((format!("reason {}", a.code), a.detail, b.detail));
        }
        out
    }

    /// The Japanese terms an English text may carry in brackets, as the name of a thing of the
    /// Japanese market a reader may look up.
    const KEPT: [&str; 11] = [
        "自己資本",
        "一般信用",
        "制度信用",
        "貸借",
        "日々公表銘柄",
        "特別注意銘柄",
        "日証金の貸株申込制限",
        "日証金の貸株注意喚起",
        "監理",
        "日々公表",
        "決算短信",
    ];

    fn has_japanese(text: &str) -> bool {
        text.chars().any(|c| {
            matches!(c, '\u{3040}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}')
        })
    }

    /// The numbers (digits with a decimal point inside) of a text.
    fn numbers(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut current = String::new();
        let chars: Vec<char> = text.chars().collect();
        for (i, c) in chars.iter().enumerate() {
            let inside = c.is_ascii_digit()
                || (*c == '.'
                    && !current.is_empty()
                    && chars.get(i + 1).is_some_and(char::is_ascii_digit));
            if inside {
                current.push(*c);
            } else if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
        }
        if !current.is_empty() {
            out.push(current);
        }
        out
    }

    /// The words written in ASCII (two characters or more): the names, codes and terms of the
    /// formulas, which a translation keeps as they are.
    fn words(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut current = String::new();
        for c in text.chars() {
            if c.is_ascii_alphanumeric() || c == '_' {
                current.push(c);
            } else if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
        }
        if !current.is_empty() {
            out.push(current);
        }
        out.into_iter()
            .filter(|w| w.len() >= 2 && w.starts_with(|c: char| c.is_ascii_alphabetic()))
            .collect()
    }

    /// Everything that has Japanese has English, and the English is not the Japanese.
    #[test]
    fn every_text_has_its_english() {
        let all = pairs();
        assert!(all.len() > 200, "{} texts", all.len());
        for (place, ja, en) in &all {
            if ja.is_empty() {
                continue;
            }
            assert_ne!(ja, en, "{place}: no English");
            let mut left = en.to_string();
            for kept in KEPT {
                left = left.replace(kept, "");
            }
            assert!(!has_japanese(&left), "{place}: Japanese is left in {en}");
        }
    }

    /// A translation does not change the numbers or the names of the formulas in a text: they
    /// are what the meaning of a computation hangs on (a default, a limit, an error code, an
    /// argument).
    #[test]
    fn the_english_keeps_the_numbers_and_the_names() {
        let mut failures = Vec::new();
        for (place, ja, en) in pairs() {
            let lower = en.to_lowercase();
            let present = |needle: &str| {
                let needle = needle.to_lowercase();
                lower.match_indices(&needle).any(|(at, _)| {
                    let before = lower[..at].chars().next_back();
                    let after = lower[at + needle.len()..].chars().next();
                    let part =
                        |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
                    !part(before) && !part(after)
                })
            };
            for number in numbers(ja) {
                // A small number may be spelled out: 2つの値 is "two values", 1観測目 the
                // "first observation", and 1株当たり is "per share".
                let spelled: &[&str] = match number.as_str() {
                    "1" => &["one", "first", "per share"],
                    "2" => &["two", "second"],
                    "3" => &["three", "third"],
                    _ => &[],
                };
                if !lower.contains(&number) && !spelled.iter().any(|w| present(w)) {
                    failures.push(format!(
                        "{place}: the number {number} is not in the English"
                    ));
                }
            }
            for word in words(ja) {
                if !present(&word) {
                    failures.push(format!("{place}: `{word}` is not in the English"));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// The Japanese Help is what it was: `help_in(Ja)` is `help()`.
    #[test]
    fn the_japanese_is_not_touched() {
        assert_eq!(
            serde_json::to_string(&help_in(Lang::Ja)).unwrap(),
            serde_json::to_string(&help()).unwrap()
        );
        assert_eq!(Lang::parse("en"), Some(Lang::En));
        assert_eq!(Lang::parse("ja"), Some(Lang::Ja));
        assert_eq!(Lang::parse("fr"), None);
    }

    /// The same names, units, defaults and examples in both languages: only the texts differ.
    #[test]
    fn only_the_texts_differ() {
        let (mut ja, mut en) = (
            serde_json::to_value(help_in(Lang::Ja)).unwrap(),
            serde_json::to_value(help_in(Lang::En)).unwrap(),
        );
        fn blank(value: &mut serde_json::Value) {
            match value {
                serde_json::Value::Object(map) => {
                    for (key, value) in map.iter_mut() {
                        if matches!(key.as_str(), "label" | "detail" | "summary") {
                            *value = serde_json::Value::Null;
                        } else {
                            blank(value);
                        }
                    }
                }
                serde_json::Value::Array(items) => items.iter_mut().for_each(blank),
                _ => {}
            }
        }
        blank(&mut ja);
        blank(&mut en);
        assert_eq!(ja, en);
    }
}
