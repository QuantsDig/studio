//! The rules of a run's account (docs/spec/quantity-engine.md §4.1a): by default the cash of
//! a SELL buys from the next decision on; with `same_morning` the day's BUYs are sized with
//! what the day's SELLs are expected to bring.

mod common;

use common::*;
use qrp_engine::{Account, Decimal, Funding, Margin, Proceeds};

const ENTRY: &str = "digital_score(s.volume, 0, 5000)";
const EXIT: &str = "s.volume > 5000";

/// A at 1,000 yen and B at 2,000, flat. A's volume lets it in on the first five sessions and
/// takes it out from the sixth; B's does the opposite.
fn world() -> World {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..w.sessions.len() {
        let (a, b) = if k < 5 {
            (1000.0, 9000.0)
        } else {
            (9000.0, 1000.0)
        };
        w.row(A, k, 1000.0, 1000.0, Some(a), Some(1.0));
        w.row(B, k, 2000.0, 2000.0, Some(b), Some(1.0));
    }
    w.classify(A);
    w.classify(B);
    w
}

/// The fills of a run: the instrument, the day and the shares (negative for a SELL).
fn fills(run: &Run) -> Vec<(String, String, i64)> {
    run.read()
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| (f.instrument_id, f.fill_time[..10].to_owned(), f.quantity))
        .collect()
}

#[test]
fn the_cash_of_a_sell_buys_the_same_morning_only_in_an_account_that_says_so() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let definition = definition(ENTRY, EXIT, 0.5);
    // 300,000: two lots of A (a lot holds 130,000 at the upper limit), 100,000 left. A lot
    // of B holds 250,000.
    let mut request = request(s[0], s[s.len() - 1], "300000");
    // Sized at the decision, as the screens, the MCP tools and the Paper do.
    request.sizing = qrp_strategy::providers::TACHIBANA;
    assert_eq!(request.holding.account, Account::default());
    let day = |k: usize| s[k].to_string();

    let usual = fills(&run(&view, &definition, &request));
    assert_eq!(
        usual,
        [
            ("JP_1301".to_owned(), day(1), 200),
            // Decided on the sixth session: A is sold at the seventh's open, and the cash
            // left does not hold a lot of B. The next decision has A's cash.
            ("JP_1301".to_owned(), day(6), -200),
            ("JP_1302".to_owned(), day(7), 100),
        ]
    );

    let mut same = request;
    same.holding.account = Account {
        proceeds: Proceeds::SameMorning,
        ..Account::default()
    };
    let switched = fills(&run(&view, &definition, &same));
    assert_eq!(
        switched,
        [
            ("JP_1301".to_owned(), day(1), 200),
            // The same decision buys B with A's expected cash: both fill at one open.
            ("JP_1301".to_owned(), day(6), -200),
            ("JP_1302".to_owned(), day(6), 100),
        ]
    );
}

#[test]
fn a_margin_account_opens_more_than_its_cash_and_pays_interest_when_it_sells() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let definition = definition(ENTRY, EXIT, 0.5);
    let mut request = request(s[0], s[s.len() - 1], "300000");
    request.sizing = qrp_strategy::providers::TACHIBANA;
    let number = |text: &str| text.parse::<Decimal>().unwrap();
    request.holding.account = Account {
        funding: Funding::Margin(Margin {
            rate: number("0.30"),
            min_margin: number("300000"),
            maintenance: number("0.20"),
            interest: number("0.0365"),
            term_months: 6,
            max_leverage: None,
        }),
        ..Account::default()
    };
    let run = run(&view, &definition, &request);
    let fills = run.read().fills().unwrap();
    // 300,000 of margin opens 1,000,000: seven lots of A (a lot holds 130,000 at the upper
    // limit), where the cash alone buys two.
    assert_eq!(
        (fills[0].instrument_id.as_str(), fills[0].quantity),
        ("JP_1301", 700)
    );
    assert_eq!(fills[0].interest, 0.0);
    // The SELL of A repays the 700,000 with its interest.
    let sold = fills.iter().find(|f| f.quantity < 0).unwrap();
    assert_eq!(sold.quantity, -700);
    assert!(
        sold.interest > 0.0 && sold.interest < 1_000.0,
        "{}",
        sold.interest
    );
}
