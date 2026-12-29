//! このプロバイダが呼んではいけない ibapi の機能が、ソースに現れないことを文字列で検査する
//! (コンパイラは「呼んでいない」ことを保証しないため)。
//!
//! 発注系(what-if・発注・取消・契約の詳細・呼値の規則)は `src/orders.rs` にだけ置く。ほかのファイルに
//! 現れたら失敗する。設定の変更・相場の取得・全取消・OCA注文は、どのファイルにも置かない。
//! 足すときは、Provider Spec の段階(§5.2)と QRP 側の検査を揃えてからこの一覧を直す。

/// どのファイルにも置かない。
const FORBIDDEN: &[&str] = &[
    "submit_order",
    "submit_oca_orders",
    "global_cancel",
    ".order(",
    "exercise_options",
    "OrderBuilder",
    // Gateway/TWS の設定を変える・サーバのログ水準を変える・FAの設定を書き換える
    "update_config",
    "set_server_log_level",
    "replace_fa",
    "request_fa",
    "ReadOnlyApi",
    "read_only_api",
    // 相場(取得しない。規約の確認が先)
    "market_data(",
    "realtime_bars",
    "historical_data",
    "head_timestamp",
    "tick_by_tick",
    "market_depth",
    "scanner",
];

/// `orders.rs` にだけ置く。
const ORDERS_ONLY: &[&str] = &[
    "place_order",
    "cancel_order",
    "what_if",
    "contract_details",
    "market_rule",
];

#[test]
fn forbidden_calls_are_absent_and_order_calls_stay_in_orders_rs() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut hits = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for (no, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            // 文字列リテラル(宣言の文言)の中は呼び出しではない。簡易に、引用符で挟まれた部分を落とす。
            let mut stripped = String::new();
            let mut in_str = false;
            for ch in code.chars() {
                if ch == '"' {
                    in_str = !in_str;
                } else if !in_str {
                    stripped.push(ch);
                }
            }
            let in_orders = path.file_name().and_then(|n| n.to_str()) == Some("orders.rs");
            let banned = FORBIDDEN
                .iter()
                .chain(ORDERS_ONLY.iter().filter(|_| !in_orders));
            for word in banned {
                if stripped.contains(word) {
                    hits.push(format!("{}:{}: {}", path.display(), no + 1, word));
                }
            }
        }
    }
    assert!(
        hits.is_empty(),
        "書き込み・相場の呼び出しが見つかりました: {hits:#?}"
    );
}

#[test]
fn live_ports_are_refused_without_the_flag() {
    let exe = env!("CARGO_BIN_EXE_qrp-provider-ibkr");
    let out = std::process::Command::new(exe)
        .args(["--port", "4001"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty(), "標準出力にメッセージ以外を書かない");
}
