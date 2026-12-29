//! LaunchAgent の雛形(`launchd/com.qrp.provider-ibkr.plist`)の検査。macOS では `plutil -lint` も通す。

use std::path::PathBuf;

fn plist() -> (PathBuf, String) {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("launchd/com.qrp.provider-ibkr.plist");
    let text = std::fs::read_to_string(&path).unwrap();
    (path, text)
}

#[cfg(target_os = "macos")]
#[test]
fn the_template_is_a_valid_plist() {
    let (path, _) = plist();
    let out = std::process::Command::new("plutil")
        .arg("-lint")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// XML のコメントの中に `--` は書けない(厳密なパーサーでは不正。`plutil -lint` は通る)。コメントは `-` で終わってもいけない。
#[test]
fn xml_comments_have_no_double_hyphen() {
    let (_, text) = plist();
    let mut rest = text.as_str();
    let mut comments = 0;
    while let Some(i) = rest.find("<!--") {
        let after = &rest[i + 4..];
        let end = after.find("-->").expect("コメントが閉じていない");
        let body = &after[..end];
        assert!(!body.contains("--"), "コメントの中に `--`: {body:?}");
        assert!(
            !body.ends_with('-'),
            "コメントが `-` で終わっている: {body:?}"
        );
        comments += 1;
        rest = &after[end + 3..];
    }
    assert!(comments >= 3, "コメントを読めていない");
}

#[test]
fn the_template_has_the_documented_shape_and_no_real_paths() {
    let (_, text) = plist();
    // 書き換える箇所は印のまま(自分の絶対パスを入れない)。コメントの中の例は数えない
    let mut body = String::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find("<!--") {
        body.push_str(&rest[..i]);
        rest = &rest[i + 4..];
        rest = rest.split_once("-->").map_or("", |(_, r)| r);
    }
    body.push_str(rest);
    assert_eq!(body.matches("&lt;YOUR_BINARY_PATH&gt;").count(), 1);
    assert_eq!(
        body.matches("&lt;YOUR_HOME&gt;").count(),
        3,
        "HOME とログ 2 つ"
    );
    assert!(!body.contains("/Users/"), "実パスが入っている");
    // 起動の引数: --attach だけ(--socket は省略時の既定)
    assert!(text.contains("<string>--attach</string>"));
    assert!(!body.contains("--socket"), "--socket は省略時の既定にする");
    // 常駐の設定
    assert!(text.contains("<key>RunAtLoad</key>\n  <true/>"));
    assert!(text.contains("<key>SuccessfulExit</key>\n    <false/>"));
    assert!(text.contains("<key>ThrottleInterval</key>\n  <integer>30</integer>"));
    // ログは ~/.qrp-rs/logs の下、環境変数は HOME だけ
    assert!(text.contains("&lt;YOUR_HOME&gt;/.qrp-rs/logs/ibkr.out.log"));
    assert!(text.contains("&lt;YOUR_HOME&gt;/.qrp-rs/logs/ibkr.err.log"));
    let env_keys = text.matches("<key>").count();
    let named: Vec<&str> = [
        "Label",
        "ProgramArguments",
        "EnvironmentVariables",
        "HOME",
        "RunAtLoad",
        "KeepAlive",
        "SuccessfulExit",
        "ThrottleInterval",
        "StandardOutPath",
        "StandardErrorPath",
    ]
    .to_vec();
    assert_eq!(env_keys, named.len(), "知らないキーが増えている");
    for k in named {
        assert!(text.contains(&format!("<key>{k}</key>")), "{k}");
    }
}
