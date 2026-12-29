//! The reference of a Strategy script (docs/spec/strategy.md §2.2) beside [`crate::script::CALL_HELP`]: the
//! lines that are not calls, the terms of `universe(…)` and the hindsight functions of
//! `chart(…)`. The handbook's reference chapter and the tools' DSL reference are made from
//! these tables (`qrp handbook-data`, `strategy_check` with `help`), so nobody copies them by
//! hand; the tests below read every example with the script's own reader, so a form the reader
//! no longer takes (or a call, a named argument or a term the tables lack) fails here.

use crate::script::{Call, HindsightKind};

/// One kind of line of a script that is not a call.
#[derive(Clone, Copy, Debug)]
pub struct LineHelp {
    /// What the line is called (`parameter`, `import`, …): a stable key.
    pub name: &'static str,
    /// How it is written.
    pub form: &'static str,
    pub detail: &'static str,
    /// A whole script that has the line (read by the test).
    pub example: &'static str,
    /// The example names a saved part, which the reader of a script alone does not have.
    pub needs_saved_part: bool,
}

/// The lines of a script other than the calls, in the order they are usually written.
pub const LINE_HELP: [LineHelp; 8] = [
    LineHelp {
        name: "parameter",
        form: "$名前: 値",
        detail: "値を変えて試せる数。式の中では `$名前` と書く。整数(`$n: 20`)・小数(`$th: 0.5`)・真偽(`$on: true`)。script の先頭に書く",
        example: "$n: 20\nimport primary jquants.equity.daily as s\nentry(s.close > rolling_mean(s.close, $n))\nexit(s.close < rolling_mean(s.close, $n))",
        needs_saved_part: false,
    },
    LineHelp {
        name: "import",
        form: "import [primary] データ as 別名",
        detail: "使うデータの宣言。`primary` は売買の対象になる銘柄の集まりを決めるデータで、ちょうど1つ書く。式の中では `別名.項目`(例: `s.close`)で読む",
        example: "import primary jquants.equity.daily as s\nimport jquants.classification.sector33 as sec\nentry(group_rank(pct_change(s.adj_close, 20), sec) >= 0.8)\nexit(s.close < rolling_mean(s.close, 25))",
        needs_saved_part: false,
    },
    LineHelp {
        name: "use",
        form: "use 部品名[@版](別名, 名前=値, …) as 別名",
        detail: "保存した部品を呼ぶ。部品が公開した名前を `別名.名前` で読む。`@版` を書かなければ最新の版。部品の parameter は `名前=値` で渡す(省略すると部品の既定値)",
        example: "import primary jquants.equity.daily as s\nuse breakout(s, N=20) as bo\nentry(bo.breakout)\nexit_held(bo.stop)",
        needs_saved_part: true,
    },
    LineHelp {
        name: "variable",
        form: "名前 = 式",
        detail: "式に名前を付ける。後の行で名前を書くと、その式を書いたのと同じ意味になる。名前は英数字と `_`。定義より前では使えず、同じ名前は2回定義できない",
        example: "import primary jquants.equity.daily as s\nma25 = rolling_mean(s.adj_close, 25)\nentry(s.adj_close > ma25)\nexit(s.adj_close < ma25)",
        needs_saved_part: false,
    },
    LineHelp {
        name: "snapshot",
        form: "snapshot 名前 = 式",
        detail: "買うと決めた日の値を、持っている間ずっと残す。`exit_held`・`exit1` の中で `position.snap.名前` で読む",
        example: "import primary jquants.equity.daily as s\nsnapshot line = rolling_max(s.high, 10)\nentry(s.close > rolling_mean(s.close, 25))\nexit_held(s.close < position.snap.line * 0.9)",
        needs_saved_part: false,
    },
    LineHelp {
        name: "track",
        form: "track 名前 = max(式) [when 条件]  /  track 名前 = min(式) [when 条件]",
        detail: "持っている間の最大・最小を残す。`when` を書くと、条件が成り立つ日だけ更新する。`exit_held`・`exit1` の中で `position.track.名前` で読む",
        example: "import primary jquants.equity.daily as s\ntrack floor = max(rolling_min(s.low, 10))\nentry(s.close > rolling_mean(s.close, 25))\nexit_held(is_known(position.track.floor) & s.close < position.track.floor)",
        needs_saved_part: false,
    },
    LineHelp {
        name: "attribute",
        form: "@comment \"説明\"  /  @label \"凡例名\"  /  @color \"色\"",
        detail: "直後の変数に付ける注記。`@comment` は説明(画面が変数名の横に出す。`$parameter` の行の前にも書ける)、`@label` と `@color` は `chart(…)` の凡例名と色。売買の判断には影響しない",
        example: "@comment \"平均を見る日数\"\n$n: 25\nimport primary jquants.equity.daily as s\n@comment \"25日平均\"\n@label \"MA25\"\n@color \"blue\"\nma = rolling_mean(s.adj_close, $n)\nentry(s.adj_close > ma)\nexit(s.adj_close < ma)\nchart(ma)",
        needs_saved_part: false,
    },
    LineHelp {
        name: "comment",
        form: "# コメント",
        detail: "`#` から行末まではコメント。意味には影響しない",
        example: "import primary jquants.equity.daily as s\n# 25日平均を上回ったら買う\nentry(s.close > rolling_mean(s.close, 25))  # 行末にも書ける\nexit(s.close < rolling_mean(s.close, 25))",
        needs_saved_part: false,
    },
];

/// One term of `universe(…)` that names a fixed set (the other arguments are conditions).
#[derive(Clone, Copy, Debug)]
pub struct UniverseTermHelp {
    pub name: &'static str,
    pub form: &'static str,
    pub detail: &'static str,
    /// The term as it is written inside `universe(…)` (read by the test).
    pub example: &'static str,
}

/// The fixed terms of `universe(…)`.
pub const UNIVERSE_TERM_HELP: [UniverseTermHelp; 6] = [
    UniverseTermHelp {
        name: "code_in",
        form: "code_in(銘柄コード, …)",
        detail: "銘柄を名指しする(4文字のコード、64個まで)。母集団は名指しした銘柄だけになり、ETF など普通株以外も名指しすれば入る(QQL search の codes は名指しでなく、普通株の行を絞るだけ)。数量は売買単位の表の単位で、行のない銘柄は100株。期間の最後の日の単位が全期間に当たる(K33)",
        example: "code_in(1570,1357)",
    },
    UniverseTermHelp {
        name: "market_in",
        form: "market_in(区分, …)",
        detail: "市場区分で絞る。111 プライム、112 スタンダード、113 グロース。`$parameter` も書ける",
        example: "market_in(111,112)",
    },
    UniverseTermHelp {
        name: "sector_in",
        form: "sector_in(業種コード, …)",
        detail: "東証33業種のコード(4桁)で絞る",
        example: "sector_in(3050,3100)",
    },
    UniverseTermHelp {
        name: "scale_in",
        form: "scale_in(規模区分, …)",
        detail: "規模区分で絞る。core30・large70・mid400・small1・small2",
        example: "scale_in(core30,large70)",
    },
    UniverseTermHelp {
        name: "price_min",
        form: "price_min(円)",
        detail: "判断日の終値(調整前)がこの値以上の銘柄だけにする。`$parameter` も書ける",
        example: "price_min(500)",
    },
    UniverseTermHelp {
        name: "price_max",
        form: "price_max(円)",
        detail: "判断日の終値(調整前)がこの値以下の銘柄だけにする。`$parameter` も書ける",
        example: "price_max(5000)",
    },
];

/// One hindsight function of `chart(…)`.
#[derive(Clone, Copy, Debug)]
pub struct HindsightHelp {
    pub kind: HindsightKind,
    pub detail: &'static str,
}

/// The hindsight functions: every [`HindsightKind`], in its order.
pub fn hindsight_help() -> Vec<HindsightHelp> {
    HindsightKind::ALL
        .into_iter()
        .map(|kind| HindsightHelp {
            kind,
            detail: match kind {
                HindsightKind::Min => "その日の前後 k 日ずつの窓の中の最小の値",
                HindsightKind::Max => "その日の前後 k 日ずつの窓の中の最大の値",
                HindsightKind::IsMin => "その日が前後 k 日ずつの窓の中で最小なら真(同じ値も数える)",
                HindsightKind::IsMax => "その日が前後 k 日ずつの窓の中で最大なら真(同じ値も数える)",
            },
        })
        .collect()
}

/// What every hindsight function shares.
pub const HINDSIGHT_NOTE: &str = "後から分かる値を読む関数。`chart(…)` の式のいちばん外側にだけ `関数(式, k)` の形で書ける。その日には分からない値なので、売買の条件(entry・exit など)には書けない";

/// The calls in the order of [`crate::script::CALL_HELP`]: every [`Call`] is one of them (the test).
pub const CALLS: [Call; 10] = [
    Call::Entry,
    Call::Exit,
    Call::ExitHeld,
    Call::Exit1,
    Call::Exit2,
    Call::Exit3,
    Call::Exit4,
    Call::Select,
    Call::Universe,
    Call::Chart,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Strategy;
    use crate::script::CALL_HELP;
    use std::collections::BTreeSet;

    /// Reads and checks `script` as the Strategy screen does: the reader, then the types.
    fn lower(script: &str) -> Result<(), String> {
        let lowered = crate::script::lower(script).map_err(|e| e.message)?;
        let checked = Strategy::check(&lowered.definition(), &[]);
        match checked.diagnostics.first() {
            Some(found) => Err(format!("{found:?}")),
            None => Ok(()),
        }
    }

    /// A script that is read when `term` is a term the reader takes.
    fn with_universe(term: &str) -> String {
        format!(
            "import primary jquants.equity.daily as s\nuniverse({term})\nentry(s.close > 0)\nexit(s.close < 0)"
        )
    }

    #[test]
    fn every_example_of_a_line_is_read_by_the_script_reader() {
        for line in LINE_HELP {
            let read = lower(line.example);
            if line.needs_saved_part {
                // The reader takes the line itself; only the part is not there to be read.
                continue;
            }
            assert!(read.is_ok(), "{}: {:?}", line.name, read.err());
        }
        let names: BTreeSet<&str> = LINE_HELP.iter().map(|l| l.name).collect();
        assert_eq!(names.len(), LINE_HELP.len(), "a line is listed twice");
    }

    #[test]
    fn every_universe_term_is_read_and_another_name_is_a_condition() {
        for term in UNIVERSE_TERM_HELP {
            assert!(term.example.starts_with(term.name), "{}", term.name);
            let read = lower(&with_universe(term.example));
            assert!(read.is_ok(), "{}: {:?}", term.name, read.err());
        }
        // A name that is not a term is read as a condition, and no function has that name.
        assert!(lower(&with_universe("turnover_in(1)")).is_err());
        // The reader's own message for a term names the terms it takes: all of them are here.
        let message = lower(&with_universe("market_in(1)")).expect_err("1 is not a market");
        assert!(message.contains("market_in"), "{message}");
    }

    #[test]
    fn the_calls_and_their_named_arguments_are_the_reader_s() {
        let listed: Vec<&str> = CALL_HELP.iter().map(|c| c.name).collect();
        let calls: Vec<&str> = CALLS.iter().map(|c| c.name()).collect();
        assert_eq!(listed, calls);
        for (help, call) in CALL_HELP.iter().zip(CALLS) {
            // Exhaustive: a new call does not compile until it is placed here and in CALLS.
            match call {
                Call::Entry
                | Call::Exit
                | Call::ExitHeld
                | Call::Exit1
                | Call::Exit2
                | Call::Exit3
                | Call::Exit4
                | Call::Select
                | Call::Universe
                | Call::Chart => {}
            }
            let named: BTreeSet<&str> = call.named_arguments().iter().copied().collect();
            let told: BTreeSet<&str> = help.args.iter().map(|(name, _)| *name).collect();
            assert_eq!(named, told, "{}", help.name);
        }
    }

    #[test]
    fn a_hindsight_function_is_read_in_a_chart_only() {
        for help in hindsight_help() {
            let name = help.kind.name();
            let chart = format!(
                "import primary jquants.equity.daily as s\nentry(s.close > 0)\nexit(s.close < 0)\nchart({name}(s.adj_close, 5))"
            );
            assert!(lower(&chart).is_ok(), "{name}: {:?}", lower(&chart).err());
            let entry = format!(
                "import primary jquants.equity.daily as s\nentry({name}(s.adj_close, 5) > 0)\nexit(s.close < 0)"
            );
            assert!(lower(&entry).is_err(), "{name} in entry");
        }
    }
}
