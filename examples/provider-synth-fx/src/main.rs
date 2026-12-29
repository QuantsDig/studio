//! synth-fx の単体の実行ファイル(撮影用・性能測定用の home に置く時。中身は crates/qrp-synth-fx)。
//! 配る版では本体の隠しコマンド `quantsdig __provider synth-fx` が同じものを動かす。

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(qrp_synth_fx::run(&args));
}
