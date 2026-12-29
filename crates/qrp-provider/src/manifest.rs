//! `provider.json`(provider.md §10): プロバイダの届け方。承認は、このファイルのバイト列の sha256 に付く。
//!
//! 起動のコマンドは利用者が自分で置くファイルにだけ書く。画面・API・AI からは書き換えない。
//! 接続先(ホスト・ポート・クライアントID)は `params` で名前だけ宣言し、値は設定(承認の対象外)から渡す。

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::protocol::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    /// QRP が子プロセスを起動し、標準入出力で話す。QRP が落ちれば終わる。
    Spawn,
    /// 常駐しているプロバイダへ QRP から接続する。QRP を入れ替えても購読と窓が切れない(常時接続の主経路)。
    Attach,
}

impl Launch {
    pub fn as_str(self) -> &'static str {
        match self {
            Launch::Spawn => "spawn",
            Launch::Attach => "attach",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transport {
    Stdio,
    /// Unix ドメインソケット(同じPC)。Windows では使えない。
    Uds {
        path: PathBuf,
    },
}

/// 接続先の1項目(宣言)。値は設定から渡る。`secret` の値(API キーなど)は QRP が本人だけが読める
/// ファイルに持ち、コマンドには書かず、`hello` の `secrets` で渡す(provider.md §10.1)。
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamDef {
    pub name: String,
    #[serde(default)]
    pub label: Option<String>,
    /// `text`(既定)・`host`・`port`・`int`・`choice`・`secret`。
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub choices: Vec<String>,
    /// 値がなくても起動してよい(`secret` だけに書ける。2026-12-28)。キーがなくても使える部分があり、
    /// キーがある時だけ口座の機能が足される、という提供元のため。書かなければ、既定がない項目は値が要る。
    #[serde(default)]
    pub optional: bool,
}

impl ParamDef {
    pub fn kind(&self) -> &str {
        self.kind.as_deref().unwrap_or("text")
    }

    pub fn label(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.name)
    }

    /// 秘密の値(API キーなど)。画面にもログにも出さず、コマンドに置かない。
    pub fn is_secret(&self) -> bool {
        self.kind() == "secret"
    }

    /// 既定も `optional` もなければ、値が要る。
    pub fn required(&self) -> bool {
        self.default.is_none() && !self.optional
    }

    /// 値の形の検査(コマンドの引数になるので、制御文字と長すぎる値は通さない)。
    pub fn check(&self, value: &str) -> Result<(), String> {
        if value.is_empty() || value.chars().count() > 200 || value.chars().any(char::is_control) {
            return Err("1〜200文字の、制御文字を含まない値にしてください".into());
        }
        if self.is_secret() && value.chars().any(char::is_whitespace) {
            return Err("空白を含まない値にしてください".into());
        }
        match self.kind() {
            "port" => match value.parse::<u16>() {
                Ok(p) if p >= 1 => Ok(()),
                _ => Err("1〜65535の整数にしてください".into()),
            },
            "int" => value
                .parse::<i64>()
                .map(|_| ())
                .map_err(|_| "整数にしてください".to_string()),
            "host" => {
                let ok = value
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b':' | b'_'));
                if ok {
                    Ok(())
                } else {
                    Err("ホスト名またはIPアドレスにしてください(英数字と . - : _ のみ)".into())
                }
            }
            "choice" => {
                if self.choices.iter().any(|c| c == value) {
                    Ok(())
                } else {
                    Err(format!(
                        "次のどれかにしてください: {}",
                        self.choices.join(" / ")
                    ))
                }
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub protocol: Range,
    pub transport: Transport,
    command: Option<Command>,
    pub env_pass: Vec<String>,
    pub params: Vec<ParamDef>,
    pub needs: Vec<String>,
    /// `hosts`(provider.md §10): プロバイダが通信する相手のホスト名。書き手の宣言で、QRP は
    /// 承認の画面に出すだけ(通信を絞らない)。None は書いていない、空は「外へ出ない」の宣言。
    pub hosts: Option<Vec<String>>,
    /// `synthetic`(provider.md §10): 流す値が作りもの(合成)だという書き手の宣言。QRP は、撮影用の
    /// 合成データの data root(SHOWCASE の印)でだけ、このプロバイダにつなぐ。
    pub synthetic: bool,
    /// `launch`(provider.md §10.1): 常駐のプロバイダがいないときに QRP が起動するコマンド。uds だけ。
    pub auto_start: Option<AutoStart>,
    /// `install`(§10.1): 承認のあとに QRP が行う準備の手順(`files`・`venv`・`check` だけ)。
    pub install: Vec<InstallStep>,
}

/// 常駐のプロバイダがいないときに起動するコマンド。`{名前}` は `params` の値、`{app}`・`{venv}` は
/// QRP が置く場所。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoStart {
    command: Command,
    /// 起動してからソケットができるまで待つ秒数。
    pub wait_s: u64,
}

/// 準備の手順の1つ。任意のシェルは書けない。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallStep {
    /// 宣言ファイルのディレクトリの下の `from` を、`app/` の下の `to` へ複写する。
    Files { from: String, to: String },
    /// 専用の環境を作り、版とハッシュを固定した物だけを入れる。
    Venv(VenvSpec),
    /// 読み取りの適合検査を、起動した相手に流す。
    Check,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VenvSpec {
    /// `3.12` のような Python の版(MAJOR.MINOR)。`python3` がこの版以上であること。
    pub python: String,
    /// 取得元。この `https://…` の index だけから取る。
    pub index: String,
    /// 推移的な依存も含めた全部(`--no-deps`)。
    pub requirements: Vec<Requirement>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Requirement {
    pub name: String,
    pub version: String,
    /// 許す配布物の sha256(16進小文字64桁)。1つ以上。
    pub sha256: Vec<String>,
    /// 宣言した大きさ(情報。なければ画面は「不明」と出す)。
    pub size_bytes: Option<u64>,
    /// ビルド済み(wheel)がない配布物を、ソース配布物(sdist)から入れる。`sha256` はその sdist の1つ。
    /// ビルドは、同じ一覧のビルド済みを入れたあとの環境で行う(ビルド用の道具も一覧に書く)。
    pub source: bool,
}

/// 実口座を許す引数は `launch` に書けない(実口座は利用者が自分で起動した常駐だけが持つ)。
fn allows_real_accounts(token: &str) -> bool {
    let t = token.to_ascii_lowercase().replace('_', "-");
    let head = t.split('=').next().unwrap_or("");
    t.contains("allow-real")
        || t.contains("allow-live")
        || matches!(head, "--real" | "--live" | "-real" | "-live")
}

impl AutoStart {
    /// 承認された内容そのままの argv(OSごとに選んだもの。置き換える前)。
    pub fn command_template(&self) -> Option<Vec<String>> {
        match &self.command {
            Command::All(argv) => Some(argv.clone()),
            Command::PerOs { windows, unix } => if cfg!(windows) { windows } else { unix }.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Command {
    All(Vec<String>),
    PerOs {
        windows: Option<Vec<String>>,
        unix: Option<Vec<String>>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct ManifestError(pub String);

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ManifestError {}

/// `hosts` に書けるホスト名の数。
const HOSTS_MOST: usize = 16;

fn err<T>(message: impl Into<String>) -> Result<T, ManifestError> {
    Err(ManifestError(message.into()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTransport {
    kind: String,
    #[serde(default)]
    path: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawCommand {
    All(Vec<String>),
    PerOs {
        #[serde(default)]
        windows: Option<Vec<String>>,
        #[serde(default)]
        unix: Option<Vec<String>>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    name: String,
    version: String,
    protocol: Range,
    #[serde(default)]
    command: Option<RawCommand>,
    #[serde(default)]
    transport: Option<RawTransport>,
    #[serde(default)]
    env_pass: Vec<String>,
    #[serde(default)]
    params: Vec<ParamDef>,
    #[serde(default)]
    needs: Vec<String>,
    #[serde(default)]
    hosts: Option<Vec<String>>,
    #[serde(default)]
    synthetic: bool,
    #[serde(default)]
    launch: Option<RawAutoStart>,
    #[serde(default)]
    install: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAutoStart {
    command: RawCommand,
    #[serde(default)]
    wait_s: Option<u64>,
}

/// 読み込んだ結果。`fingerprint` は承認の対象(ファイルのバイト列の sha256、16進小文字)。
#[derive(Clone, Debug)]
pub struct Loaded {
    pub manifest: Manifest,
    pub fingerprint: String,
    /// 版の番号(`version`)を除いた宣言の指紋([`scope`])。許す範囲(起動・渡す環境変数・入力欄・
    /// 権限・入れる依存物)が同じかを、版が上がった宣言どうしで比べるためのもの。
    pub scope: String,
}

pub fn fingerprint(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// 宣言から最上位の `version` を除き、キーを名前順に並べ直した JSON の sha256(16進小文字)。
/// 書き方(空白・キーの順)と版の番号だけが違う宣言は同じ値になり、ほかが1つでも違えば違う値になる。
/// JSON として読めないバイト列は、その全文の指紋。
pub fn scope(bytes: &[u8]) -> String {
    fn write(value: &serde_json::Value, out: &mut String) {
        match value {
            serde_json::Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                out.push('{');
                for (i, key) in keys.into_iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&serde_json::Value::String(key.clone()).to_string());
                    out.push(':');
                    write(&map[key], out);
                }
                out.push('}');
            }
            serde_json::Value::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write(item, out);
                }
                out.push(']');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let Ok(serde_json::Value::Object(mut map)) = serde_json::from_slice(bytes) else {
        return fingerprint(bytes);
    };
    map.remove("version");
    let mut text = String::new();
    write(&serde_json::Value::Object(map), &mut text);
    fingerprint(text.as_bytes())
}

/// 利用者のホームを指す環境変数。Windows には `HOME` が無い。
const USER_HOME: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };

/// `~/…` は利用者のホーム(`HOME`、Windows は `USERPROFILE`)の下。それ以外はそのまま。
fn expand_home(path: &str) -> Result<PathBuf, ManifestError> {
    match path.strip_prefix("~/") {
        None => Ok(PathBuf::from(path)),
        Some(rest) => match std::env::var_os(USER_HOME) {
            Some(home) if !home.is_empty() => Ok(PathBuf::from(home).join(rest)),
            _ => err(format!(
                "provider.json: the path starts with ~/ but {USER_HOME} is not set"
            )),
        },
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
}

fn valid_env_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
        && !name.as_bytes()[0].is_ascii_digit()
}

impl Manifest {
    /// `base` は相対の `path` の基準(`provider.json` のあるディレクトリ)。
    pub fn parse(bytes: &[u8], base: &Path) -> Result<Loaded, ManifestError> {
        let raw: Raw = serde_json::from_slice(bytes)
            .map_err(|e| ManifestError(format!("provider.json: {e}")))?;
        if !valid_name(&raw.name) {
            return err(format!(
                "provider.json: name {:?} is not 1-32 of a-z 0-9 - _",
                raw.name
            ));
        }
        if !raw.protocol.is_single_major() {
            return err(
                "provider.json: protocol.min and protocol.max must be one MAJOR with min <= max",
            );
        }
        for var in &raw.env_pass {
            if !valid_env_name(var) {
                return err(format!(
                    "provider.json: env_pass {var:?} is not an environment variable name"
                ));
            }
        }
        let mut seen = Vec::new();
        for param in &raw.params {
            if !valid_name(&param.name) || seen.contains(&param.name) {
                return err(format!(
                    "provider.json: param name {:?} is invalid or repeated",
                    param.name
                ));
            }
            if !matches!(
                param.kind(),
                "text" | "host" | "port" | "int" | "choice" | "secret"
            ) {
                return err(format!(
                    "provider.json: param {:?} has an unknown kind {:?}",
                    param.name,
                    param.kind()
                ));
            }
            if param.is_secret() && (param.default.is_some() || !param.choices.is_empty()) {
                return err(format!(
                    "provider.json: the secret {:?} has no default and no choices (its value is the user's own)",
                    param.name
                ));
            }
            if param.optional && !param.is_secret() {
                return err(format!(
                    "provider.json: param {:?} is optional but is not a secret (only a secret may be left out; others have a default)",
                    param.name
                ));
            }
            if param.kind() == "choice" && param.choices.is_empty() {
                return err(format!(
                    "provider.json: param {:?} is a choice without choices",
                    param.name
                ));
            }
            if let Some(default) = &param.default
                && let Err(message) = param.check(default)
            {
                return err(format!(
                    "provider.json: the default of {:?}: {message}",
                    param.name
                ));
            }
            seen.push(param.name.clone());
        }
        // A secret is never written in a command (an argument is seen by every process of the PC).
        let secrets: Vec<String> = raw
            .params
            .iter()
            .filter(|p| p.is_secret())
            .map(|p| p.name.clone())
            .collect();
        seen.retain(|n| !secrets.contains(n));
        let no_secret = |placeholder: &str, place: &str| -> Result<(), ManifestError> {
            if secrets.iter().any(|n| n == placeholder) {
                return err(format!(
                    "provider.json: {place} uses the secret {{{placeholder}}}; a secret is never written in a command (QuantsDig gives it in hello)"
                ));
            }
            Ok(())
        };
        let transport = match raw.transport {
            None => Transport::Stdio,
            Some(t) if t.kind == "stdio" && t.path.is_none() => Transport::Stdio,
            Some(RawTransport {
                kind,
                path: Some(path),
            }) if kind == "uds" => {
                let path = expand_home(&path)?;
                Transport::Uds {
                    path: if path.is_absolute() {
                        path
                    } else {
                        base.join(path)
                    },
                }
            }
            Some(t) => {
                return err(format!(
                    "provider.json: transport {:?} is not stdio or uds (with a path)",
                    t.kind
                ));
            }
        };
        let command = match (&transport, raw.command) {
            (Transport::Stdio, None) => {
                return err("provider.json: a stdio provider needs a command");
            }
            (Transport::Stdio, Some(RawCommand::All(argv))) => Some(Command::All(argv)),
            (Transport::Stdio, Some(RawCommand::PerOs { windows, unix })) => {
                Some(Command::PerOs { windows, unix })
            }
            (Transport::Uds { .. }, None) => None,
            (Transport::Uds { .. }, Some(_)) => {
                return err(
                    "provider.json: an attach provider is started by the user, so it has no command",
                );
            }
        };
        if let Some(command) = &command {
            let all: Vec<&Vec<String>> = match command {
                Command::All(a) => vec![a],
                Command::PerOs { windows, unix } => windows.iter().chain(unix.iter()).collect(),
            };
            if all.is_empty() {
                return err("provider.json: command has neither windows nor unix");
            }
            for argv in all {
                if argv.first().is_none_or(|program| program.is_empty()) {
                    return err("provider.json: command is empty");
                }
                for token in argv {
                    for placeholder in placeholders(token) {
                        no_secret(&placeholder, "command")?;
                        if !seen.contains(&placeholder) {
                            return err(format!(
                                "provider.json: command uses {{{placeholder}}} but params does not declare it"
                            ));
                        }
                    }
                }
            }
        }
        let auto_start = match raw.launch {
            None => None,
            Some(launch) => {
                if !matches!(transport, Transport::Uds { .. }) {
                    return err(
                        "provider.json: launch is only for an attach (uds) provider; a stdio provider is started by its command",
                    );
                }
                if seen.iter().any(|n| n == "app" || n == "venv") {
                    return err(
                        "provider.json: a param cannot be named app or venv when launch is used ({app} and {venv} are the places QuantsDig gives)",
                    );
                }
                let command = match launch.command {
                    RawCommand::All(argv) => Command::All(argv),
                    RawCommand::PerOs { windows, unix } => Command::PerOs { windows, unix },
                };
                let all: Vec<&Vec<String>> = match &command {
                    Command::All(a) => vec![a],
                    Command::PerOs { windows, unix } => windows.iter().chain(unix.iter()).collect(),
                };
                if all.is_empty() {
                    return err("provider.json: launch.command has neither windows nor unix");
                }
                for argv in all {
                    if argv.first().is_none_or(|program| program.is_empty()) {
                        return err("provider.json: launch.command is empty");
                    }
                    for token in argv {
                        if allows_real_accounts(token) {
                            return err(format!(
                                "provider.json: launch.command has {token:?}; an argument that allows real accounts is never written in launch (the user starts that provider)"
                            ));
                        }
                        for placeholder in placeholders(token) {
                            no_secret(&placeholder, "launch.command")?;
                            if placeholder != "app"
                                && placeholder != "venv"
                                && !seen.contains(&placeholder)
                            {
                                return err(format!(
                                    "provider.json: launch.command uses {{{placeholder}}} but params does not declare it"
                                ));
                            }
                        }
                    }
                }
                let wait_s = launch.wait_s.unwrap_or(10);
                if !(1..=600).contains(&wait_s) {
                    return err("provider.json: launch.wait_s is 1 to 600");
                }
                Some(AutoStart { command, wait_s })
            }
        };
        let install = parse_install(&raw.install)?;
        // ホスト名だけ(小文字・数字・`-`・`.`)。URL・ポート・パス・`*` は書かせない: 画面に
        // そのまま出す事実の欄で、読み違える形を残さない。
        let named = |host: &String| {
            !host.is_empty()
                && host.len() <= 253
                && host
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
                && host.split('.').all(|label| {
                    !label.is_empty() && !label.starts_with('-') && !label.ends_with('-')
                })
        };
        if let Some(hosts) = &raw.hosts
            && (hosts.len() > HOSTS_MOST || !hosts.iter().all(named))
        {
            return err(format!(
                "provider.json: hosts は通信する相手のホスト名(小文字・数字・-・. だけ。URL やポートは書かない)を{HOSTS_MOST}個まで"
            ));
        }
        let manifest = Manifest {
            name: raw.name,
            version: raw.version,
            protocol: raw.protocol,
            transport,
            command,
            env_pass: raw.env_pass,
            params: raw.params,
            needs: raw.needs,
            hosts: raw.hosts,
            synthetic: raw.synthetic,
            auto_start,
            install,
        };
        Ok(Loaded {
            manifest,
            fingerprint: fingerprint(bytes),
            scope: scope(bytes),
        })
    }

    pub fn load(path: &Path) -> Result<Loaded, ManifestError> {
        let bytes =
            std::fs::read(path).map_err(|e| ManifestError(format!("{}: {e}", path.display())))?;
        Self::parse(&bytes, path.parent().unwrap_or(Path::new(".")))
    }

    /// 承認画面に出す、準備と起動の中身(事実だけ。判定の語はない)。何も宣言していなければ `None`。
    pub fn plan(&self) -> Option<serde_json::Value> {
        if self.auto_start.is_none() && self.install.is_empty() {
            return None;
        }
        let steps: Vec<serde_json::Value> = self
            .install
            .iter()
            .map(|step| match step {
                InstallStep::Files { from, to } => {
                    serde_json::json!({"kind": "files", "from": from, "to": to})
                }
                InstallStep::Venv(v) => serde_json::json!({
                    "kind": "venv",
                    "python": v.python,
                    "index": v.index,
                    "packages": v.requirements.iter().map(|r| serde_json::json!({
                        "name": r.name,
                        "version": r.version,
                        "sha256": r.sha256,
                        "size_bytes": r.size_bytes,
                        "source": r.source,
                    })).collect::<Vec<_>>(),
                }),
                InstallStep::Check => serde_json::json!({"kind": "check"}),
            })
            .collect();
        Some(serde_json::json!({
            "install": steps,
            "auto_start": self.auto_start.as_ref().map(|a| serde_json::json!({
                "command": a.command_template(),
                "wait_s": a.wait_s,
            })),
        }))
    }

    pub fn launch(&self) -> Launch {
        match self.transport {
            Transport::Stdio => Launch::Spawn,
            Transport::Uds { .. } => Launch::Attach,
        }
    }

    /// 承認された内容そのままの argv(`{名前}` を置き換える前)。attach では `None`。画面に全文を見せるため。
    pub fn command_template(&self) -> Option<Vec<String>> {
        match self.command.as_ref()? {
            Command::All(argv) => Some(argv.clone()),
            Command::PerOs { windows, unix } => if cfg!(windows) { windows } else { unix }.clone(),
        }
    }

    /// 秘密の項目(`kind: secret`)の名前。
    pub fn secret_names(&self) -> Vec<&str> {
        self.params
            .iter()
            .filter(|p| p.is_secret())
            .map(|p| p.name.as_str())
            .collect()
    }

    /// 起動する argv(`{名前}` を値で置き換えたもの)。attach では `None`。
    /// 値は設定から渡される。宣言のない名前は無視し、値も既定もない名前はエラー。
    pub fn command(
        &self,
        values: &BTreeMap<String, String>,
    ) -> Result<Option<Vec<String>>, ManifestError> {
        let argv = match &self.command {
            None => return Ok(None),
            Some(Command::All(argv)) => argv,
            Some(Command::PerOs { windows, unix }) => {
                let picked = if cfg!(windows) { windows } else { unix };
                match picked {
                    Some(argv) => argv,
                    None => {
                        return err(format!(
                            "provider.json: no command for this OS ({})",
                            if cfg!(windows) { "windows" } else { "unix" }
                        ));
                    }
                }
            }
        };
        self.fill(argv, values, &[]).map(Some)
    }

    /// `launch` の argv(`{名前}` は設定の値、`{app}`・`{venv}` は QRP が置く場所)。`launch` がなければ `None`。
    pub fn auto_start_command(
        &self,
        values: &BTreeMap<String, String>,
        app: &Path,
        venv: &Path,
    ) -> Result<Option<Vec<String>>, ManifestError> {
        let Some(auto) = &self.auto_start else {
            return Ok(None);
        };
        let argv = match &auto.command {
            Command::All(argv) => argv,
            Command::PerOs { windows, unix } => match if cfg!(windows) { windows } else { unix } {
                Some(argv) => argv,
                None => {
                    return err(format!(
                        "provider.json: no launch command for this OS ({})",
                        if cfg!(windows) { "windows" } else { "unix" }
                    ));
                }
            },
        };
        let places = [
            ("app", app.to_string_lossy().into_owned()),
            ("venv", venv.to_string_lossy().into_owned()),
        ];
        self.fill(argv, values, &places).map(Some)
    }

    fn fill(
        &self,
        argv: &[String],
        values: &BTreeMap<String, String>,
        places: &[(&str, String)],
    ) -> Result<Vec<String>, ManifestError> {
        let mut out = Vec::with_capacity(argv.len());
        for token in argv {
            let mut text = token.clone();
            for name in placeholders(token) {
                if let Some((_, place)) = places.iter().find(|(n, _)| *n == name) {
                    text = text.replace(&format!("{{{name}}}"), place);
                    continue;
                }
                let value = values.get(&name).cloned().or_else(|| {
                    self.params
                        .iter()
                        .find(|p| p.name == name)
                        .and_then(|p| p.default.clone())
                });
                let Some(value) = value else {
                    return err(format!(
                        "the connection setting {name:?} has no value and no default"
                    ));
                };
                text = text.replace(&format!("{{{name}}}"), &value);
            }
            out.push(text);
        }
        Ok(out)
    }
}

const MAX_STEPS: usize = 16;
const MAX_REQUIREMENTS: usize = 64;

fn relative_inside(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.starts_with('\\')
        && !path.contains(':')
        && !path.chars().any(char::is_control)
        && path
            .split(['/', '\\'])
            .all(|part| !part.is_empty() && part != "..")
}

fn word_of(map: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    map.get(key)?.as_str().map(str::to_owned)
}

/// `install` の手順を読む。知らない種類・知らない欄・任意のコマンドになりうる書き方は拒否する。
fn parse_install(steps: &[serde_json::Value]) -> Result<Vec<InstallStep>, ManifestError> {
    if steps.len() > MAX_STEPS {
        return err(format!(
            "provider.json: install has more than {MAX_STEPS} steps"
        ));
    }
    let mut out = Vec::new();
    for (k, step) in steps.iter().enumerate() {
        let at = |what: &str| format!("provider.json: install[{k}]: {what}");
        let Some(map) = step.as_object() else {
            return err(at("a step is an object"));
        };
        let allowed: &[&str] = match word_of(map, "kind").as_deref() {
            Some("files") => &["kind", "from", "to"],
            Some("venv") => &["kind", "python", "index", "requirements"],
            Some("check") => &["kind"],
            _ => {
                return err(at(
                    "kind is files, venv or check (no other step can be written)",
                ));
            }
        };
        if let Some(extra) = map.keys().find(|key| !allowed.contains(&key.as_str())) {
            return err(at(&format!("unknown field {extra:?}")));
        }
        match word_of(map, "kind").as_deref() {
            Some("files") => {
                let (Some(from), Some(to)) = (word_of(map, "from"), word_of(map, "to")) else {
                    return err(at("files needs from and to (strings)"));
                };
                if !relative_inside(&from) || !relative_inside(&to) {
                    return err(at(
                        "from and to are relative paths without .. (inside the manifest's directory and the app directory)",
                    ));
                }
                out.push(InstallStep::Files { from, to });
            }
            Some("venv") => {
                if out.iter().any(|s| matches!(s, InstallStep::Venv(_))) {
                    return err(at("only one venv step"));
                }
                let python = word_of(map, "python").unwrap_or_default();
                let valid_python = python.split_once('.').is_some_and(|(a, b)| {
                    a == "3" && (1..=2).contains(&b.len()) && b.bytes().all(|c| c.is_ascii_digit())
                });
                if !valid_python {
                    return err(at("python is a version like \"3.11\""));
                }
                let index = word_of(map, "index").unwrap_or_default();
                if !index.starts_with("https://")
                    || index.len() > 300
                    || index.chars().any(|c| c.is_whitespace() || c.is_control())
                {
                    return err(at("index is an https:// URL"));
                }
                let Some(list) = map.get("requirements").and_then(|v| v.as_array()) else {
                    return err(at("requirements is a list"));
                };
                if list.is_empty() || list.len() > MAX_REQUIREMENTS {
                    return err(at(&format!(
                        "requirements has 1 to {MAX_REQUIREMENTS} entries"
                    )));
                }
                let mut requirements: Vec<Requirement> = Vec::new();
                for entry in list {
                    let Some(r) = entry.as_object() else {
                        return err(at("a requirement is an object"));
                    };
                    if let Some(extra) = r.keys().find(|key| {
                        !["name", "version", "sha256", "size_bytes", "source"]
                            .contains(&key.as_str())
                    }) {
                        return err(at(&format!("a requirement has an unknown field {extra:?}")));
                    }
                    let name = word_of(r, "name").unwrap_or_default();
                    let version = word_of(r, "version").unwrap_or_default();
                    let name_ok = !name.is_empty()
                        && name.len() <= 100
                        && name
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'));
                    let version_ok = !version.is_empty()
                        && version.len() <= 50
                        && version.bytes().all(|c| {
                            c.is_ascii_alphanumeric()
                                || matches!(c, b'.' | b'+' | b'!' | b'-' | b'_')
                        });
                    if !name_ok || !version_ok {
                        return err(at(&format!(
                            "a requirement needs a name and one pinned version ({name:?} {version:?})"
                        )));
                    }
                    if requirements
                        .iter()
                        .any(|q| q.name.eq_ignore_ascii_case(&name))
                    {
                        return err(at(&format!("{name:?} is listed twice")));
                    }
                    let hashes: Vec<String> = match r.get("sha256").and_then(|v| v.as_array()) {
                        Some(a) => a
                            .iter()
                            .filter_map(|h| h.as_str().map(str::to_owned))
                            .collect(),
                        None => Vec::new(),
                    };
                    let declared = r
                        .get("sha256")
                        .and_then(|v| v.as_array())
                        .map_or(0, Vec::len);
                    if hashes.is_empty()
                        || hashes.len() != declared
                        || hashes.iter().any(|h| {
                            h.len() != 64
                                || !h
                                    .bytes()
                                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                        })
                    {
                        return err(at(&format!(
                            "{name:?} needs sha256 (one or more, 64 lower-case hex digits each)"
                        )));
                    }
                    let size_bytes = match r.get("size_bytes") {
                        None | Some(serde_json::Value::Null) => None,
                        Some(v) => match v.as_u64() {
                            Some(n) => Some(n),
                            None => return err(at("size_bytes is a whole number")),
                        },
                    };
                    let source = match r.get("source") {
                        None | Some(serde_json::Value::Null) => false,
                        Some(serde_json::Value::Bool(yes)) => *yes,
                        Some(_) => return err(at("source is true or false")),
                    };
                    if source && hashes.len() != 1 {
                        return err(at(&format!(
                            "{name:?}: a source distribution has one sha256 (the one sdist)"
                        )));
                    }
                    requirements.push(Requirement {
                        name,
                        version,
                        sha256: hashes,
                        size_bytes,
                        source,
                    });
                }
                if requirements.iter().all(|r| r.source) {
                    return err(at(
                        "a source distribution is built with the wheels of the same list (list the build tool, such as setuptools, too)",
                    ));
                }
                out.push(InstallStep::Venv(VenvSpec {
                    python,
                    index,
                    requirements,
                }));
            }
            _ => {
                if out.contains(&InstallStep::Check) {
                    return err(at("only one check step"));
                }
                out.push(InstallStep::Check);
            }
        }
    }
    Ok(out)
}

/// `{name}` の name 一覧(`{` `}` で囲まれた a-z 0-9 - _)。
fn placeholders(token: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = token;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end) if valid_name(&after[..end]) => {
                found.push(after[..end].to_string());
                rest = &after[end + 1..];
            }
            _ => rest = after,
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Loaded, ManifestError> {
        Manifest::parse(text.as_bytes(), Path::new("/plugins/p"))
    }

    const IBKR: &str = r#"{"name": "ibkr", "version": "0.2.0", "protocol": {"min": "0.1", "max": "0.1"},
        "command": ["qrp-provider-ibkr", "--host", "{host}", "--port", "{port}"],
        "params": [{"name": "host", "default": "127.0.0.1"}, {"name": "port"}],
        "env_pass": ["IBKR_ACCOUNT"], "needs": ["IB Gateway"]}"#;

    #[test]
    fn the_hosts_a_provider_talks_to_are_host_names_only_and_may_be_left_out() {
        let with =
            |hosts: &str| IBKR.replace(r#""needs""#, &format!(r#""hosts": {hosts}, "needs""#));
        assert_eq!(parse(IBKR).unwrap().manifest.hosts, None);
        assert_eq!(parse(&with("[]")).unwrap().manifest.hosts, Some(vec![]));
        assert_eq!(
            parse(&with(r#"["api.example.com", "localhost"]"#))
                .unwrap()
                .manifest
                .hosts,
            Some(vec!["api.example.com".to_owned(), "localhost".to_owned()])
        );
        // Not a URL, a port, a path, a pattern, an upper-case name or an empty label.
        for bad in [
            "https://api.example.com",
            "api.example.com:443",
            "api.example.com/v1",
            "*.example.com",
            "API.example.com",
            "api..example.com",
            "-api.example.com",
            "",
        ] {
            let refused = parse(&with(&format!(r#"["{bad}"]"#))).unwrap_err();
            assert!(refused.0.contains("hosts"), "{bad}: {}", refused.0);
        }
        let many = format!("[{}]", vec![r#""a.example.com""#; 17].join(","));
        assert!(parse(&with(&many)).is_err());
        // The declaration's bytes are what is approved: writing the hosts changes its print.
        assert_ne!(
            parse(IBKR).unwrap().fingerprint,
            parse(&with("[]")).unwrap().fingerprint
        );
    }

    #[test]
    fn a_spawn_manifest_loads_and_fills_the_connection_target() {
        let loaded = parse(IBKR).unwrap();
        let m = &loaded.manifest;
        assert_eq!((m.name.as_str(), m.launch()), ("ibkr", Launch::Spawn));
        let mut values = BTreeMap::new();
        values.insert("port".to_string(), "4002".to_string());
        assert_eq!(
            m.command(&values).unwrap().unwrap(),
            ["qrp-provider-ibkr", "--host", "127.0.0.1", "--port", "4002"]
        );
        // 値も既定もなければ、黙って空にせず止める。
        assert!(m.command(&BTreeMap::new()).unwrap_err().0.contains("port"));
        assert_eq!(loaded.fingerprint.len(), 64);
    }

    #[test]
    fn the_fingerprint_follows_the_bytes_and_not_the_meaning() {
        let a = parse(IBKR).unwrap().fingerprint;
        let b = parse(&IBKR.replace("0.2.0", "0.2.1")).unwrap().fingerprint;
        let c = parse(&format!("{IBKR} ")).unwrap().fingerprint;
        assert!(a != b && a != c);
        assert_eq!(a, parse(IBKR).unwrap().fingerprint);
        assert_eq!(
            fingerprint(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn a_socket_path_may_start_in_the_home_directory() {
        let text = r#"{"name": "kabu", "version": "1", "protocol": {"min": "0.1", "max": "0.1"},
            "transport": {"kind": "uds", "path": "~/.qrp-rs/providers/ibkr.sock"}}"#;
        let m = parse(text).unwrap().manifest;
        let home = std::env::var_os(USER_HOME).expect("the home is set in the test environment");
        assert_eq!(
            m.transport,
            Transport::Uds {
                path: PathBuf::from(home).join(".qrp-rs/providers/ibkr.sock")
            }
        );
    }

    #[test]
    fn an_attach_manifest_has_a_socket_and_no_command() {
        let text = r#"{"name": "kabu", "version": "1", "protocol": {"min": "0.1", "max": "0.2"},
            "transport": {"kind": "uds", "path": "run/kabu.sock"}}"#;
        let m = parse(text).unwrap().manifest;
        assert_eq!(m.launch(), Launch::Attach);
        assert_eq!(
            m.transport,
            Transport::Uds {
                path: PathBuf::from("/plugins/p/run/kabu.sock")
            }
        );
        assert_eq!(m.command(&BTreeMap::new()).unwrap(), None);
        let with_command = text.replace(r#""transport""#, r#""command": ["x"], "transport""#);
        assert!(parse(&with_command).unwrap_err().0.contains("no command"));
    }

    #[test]
    fn a_wrong_manifest_is_refused_with_the_reason() {
        let cases = [
            (IBKR.replace("ibkr", "IBKR!"), "name"),
            (IBKR.replace(r#""max": "0.1""#, r#""max": "1.0""#), "MAJOR"),
            (IBKR.replace("IBKR_ACCOUNT", "ibkr account"), "env_pass"),
            (IBKR.replace("{host}", "{nope}"), "nope"),
            (IBKR.replace("env_pass", "env_pas"), "env_pas"),
            (
                r#"{"name": "x", "version": "1", "protocol": {"min": "0.1", "max": "0.1"}}"#
                    .to_string(),
                "needs a command",
            ),
            (
                IBKR.replace(r#""needs""#, r#""transport": {"kind": "tcp"}, "needs""#),
                "transport",
            ),
        ];
        for (text, word) in cases {
            let error = parse(&text).unwrap_err();
            assert!(error.0.contains(word), "{word}: {error}");
        }
    }

    #[test]
    fn an_optional_secret_does_not_hold_the_provider_back() {
        let text = r#"{"name": "x", "version": "1", "protocol": {"min": "0.1", "max": "0.2"},
            "command": {"windows": ["x.exe"], "unix": ["x"]},
            "params": [{"name": "api_key", "kind": "secret", "optional": true},
                       {"name": "api_secret", "kind": "secret"}]}"#;
        let m = parse(text).unwrap().manifest;
        assert!(
            !m.params[0].required(),
            "an optional secret is not required"
        );
        assert!(
            m.params[1].required(),
            "a secret not marked optional still is"
        );
        assert_eq!(m.secret_names(), ["api_key", "api_secret"]);
        // Only a secret may be optional.
        let plain = text.replace(
            r#""kind": "secret", "optional": true"#,
            r#""kind": "text", "optional": true"#,
        );
        assert!(
            parse(&plain)
                .unwrap_err()
                .to_string()
                .contains("optional but is not a secret")
        );
    }

    #[test]
    fn a_secret_is_declared_apart_from_the_command() {
        let text = r#"{"name": "x", "version": "1", "protocol": {"min": "0.1", "max": "0.2"},
            "command": {"windows": ["x.exe"], "unix": ["x"]},
            "params": [{"name": "api_key", "kind": "secret", "label": "API キー"}]}"#;
        let m = parse(text).unwrap().manifest;
        assert_eq!(m.secret_names(), ["api_key"]);
        let key = &m.params[0];
        assert!(key.is_secret() && key.required());
        assert!(key.check("abc123").is_ok());
        assert!(key.check("a b").is_err() && key.check("").is_err());
    }

    /// The gmo-fx declaration (examples/) asks for no key, keeps nothing secret in its command and names its one host.
    #[test]
    fn the_gmo_fx_declaration_asks_for_no_key() {
        let text = include_str!("../../../examples/provider-gmo-fx/provider.json");
        let m = parse(text).unwrap().manifest;
        assert!(m.secret_names().is_empty());
        assert!(m.params.is_empty());
        assert_eq!(m.hosts, Some(vec!["forex-api.coin.z.com".to_string()]));
        assert!(
            m.command_template()
                .unwrap()
                .iter()
                .all(|t| !t.contains('{'))
        );
    }

    /// The gmo-coin declaration (examples/) asks for no secret and no setting at all (it reads GMO Coin's public
    /// API, which takes no key; 0.4.0), keeps `{…}` out of its command and names the one host it reaches.
    #[test]
    fn the_gmo_coin_declaration_asks_for_no_key() {
        let text = include_str!("../../../examples/provider-gmo-coin/provider.json");
        let m = parse(text).unwrap().manifest;
        assert!(m.secret_names().is_empty());
        assert!(m.params.is_empty());
        assert!(
            m.command_template()
                .unwrap()
                .iter()
                .all(|t| !t.contains('{'))
        );
        assert_eq!(m.name, "gmo-coin");
        assert_eq!(m.hosts, Some(vec!["api.coin.z.com".to_string()]));
    }

    #[test]
    fn connection_settings_are_checked_by_their_kind() {
        let text = r#"{"name": "x", "version": "1", "protocol": {"min": "0.1", "max": "0.1"}, "command": ["x", "{host}", "{port}", "{mode}"],
            "params": [{"name": "host", "kind": "host", "label": "ホスト", "default": "127.0.0.1"}, {"name": "port", "kind": "port"},
                       {"name": "mode", "kind": "choice", "choices": ["paper", "live"]}]}"#;
        let m = parse(text).unwrap().manifest;
        let [host, port, mode] = [&m.params[0], &m.params[1], &m.params[2]];
        assert_eq!(
            (host.label(), port.label(), host.required(), port.required()),
            ("ホスト", "port", false, true)
        );
        assert!(
            host.check("localhost").is_ok()
                && host.check("a b").is_err()
                && host.check("a;b").is_err()
        );
        assert!(
            port.check("4002").is_ok()
                && port.check("0").is_err()
                && port.check("70000").is_err()
                && port.check("x").is_err()
        );
        assert!(mode.check("paper").is_ok() && mode.check("other").is_err());
        assert!(host.check("").is_err() && host.check("a\nb").is_err());
        assert_eq!(
            m.command_template().unwrap(),
            ["x", "{host}", "{port}", "{mode}"]
        );
        for (bad, word) in [
            (
                text.replace(r#""kind": "port""#, r#""kind": "password""#),
                "unknown kind",
            ),
            // A secret is never put in a command, and has no default of its own.
            (
                text.replace(r#""kind": "port""#, r#""kind": "secret""#),
                "never written in a command",
            ),
            (
                text.replace(
                    r#""default": "127.0.0.1""#,
                    r#""default": "127.0.0.1"}, {"name": "key", "kind": "secret", "default": "k""#,
                ),
                "no default",
            ),
            (
                text.replace(r#""choices": ["paper", "live"]"#, r#""choices": []"#),
                "without choices",
            ),
            (
                text.replace(r#""default": "127.0.0.1""#, r#""default": "a b""#),
                "default",
            ),
        ] {
            assert!(parse(&bad).unwrap_err().0.contains(word), "{word}");
        }
    }

    #[test]
    fn a_command_per_os_picks_the_running_os() {
        let text = r#"{"name": "x", "version": "1", "protocol": {"min": "0.1", "max": "0.1"},
            "command": {"windows": ["x.exe"], "unix": ["x"]}}"#;
        let argv = parse(text)
            .unwrap()
            .manifest
            .command(&BTreeMap::new())
            .unwrap()
            .unwrap();
        assert_eq!(argv, [if cfg!(windows) { "x.exe" } else { "x" }]);
        let only_windows = r#"{"name": "x", "version": "1", "protocol": {"min": "0.1", "max": "0.1"}, "command": {"windows": ["x.exe"]}}"#;
        assert_eq!(
            parse(only_windows)
                .unwrap()
                .manifest
                .command(&BTreeMap::new())
                .is_err(),
            !cfg!(windows)
        );
    }

    const SOCK: &str = r#""transport": {"kind": "uds", "path": "run/m.sock"}"#;
    const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn attach(extra: &str) -> String {
        let tail = if extra.is_empty() {
            String::new()
        } else {
            format!(", {extra}")
        };
        format!(
            r#"{{"name": "m", "version": "1", "protocol": {{"min": "0.1", "max": "0.1"}}, {SOCK}{tail}}}"#
        )
    }

    #[test]
    fn launch_and_install_are_read_and_shown_as_a_plan() {
        let text = attach(&format!(
            r#""params": [{{"name": "port", "kind": "port"}}],
            "launch": {{"command": ["{{venv}}/bin/python", "{{app}}/m.py", "--port", "{{port}}"], "wait_s": 20}},
            "install": [
                {{"kind": "files", "from": "app", "to": "."}},
                {{"kind": "venv", "python": "3.11", "index": "https://pypi.org/simple",
                  "requirements": [{{"name": "protobuf", "version": "4.25.3", "sha256": ["{HASH}"], "size_bytes": 394000}}]}},
                {{"kind": "check"}}]"#
        ));
        let m = parse(&text).unwrap().manifest;
        let auto = m.auto_start.as_ref().unwrap();
        assert_eq!(auto.wait_s, 20);
        assert_eq!(
            auto.command_template().unwrap(),
            ["{venv}/bin/python", "{app}/m.py", "--port", "{port}"]
        );
        assert_eq!(m.install.len(), 3);
        let plan = m.plan().unwrap();
        assert_eq!(plan["install"][1]["packages"][0]["version"], "4.25.3");
        assert_eq!(plan["install"][1]["packages"][0]["size_bytes"], 394000);
        assert_eq!(plan["install"][1]["index"], "https://pypi.org/simple");
        assert_eq!(plan["auto_start"]["wait_s"], 20);
        // 宣言がなければ計画もない。
        assert!(parse(&attach("")).unwrap().manifest.plan().is_none());
    }

    #[test]
    fn changing_launch_or_install_changes_the_fingerprint() {
        let a = attach(r#""launch": {"command": ["m"]}"#);
        let b = attach(r#""launch": {"command": ["m", "-x"]}"#);
        assert!(parse(&a).unwrap().fingerprint != parse(&b).unwrap().fingerprint);
        assert_eq!(parse(&a).unwrap().manifest.auto_start.unwrap().wait_s, 10);
    }

    #[test]
    fn a_wrong_launch_is_refused_with_the_reason() {
        let cases = [
            // stdio は command で起動する。launch は attach だけ。
            (
                IBKR.replace(r#""needs""#, r#""launch": {"command": ["x"]}, "needs""#),
                "only for an attach",
            ),
            (attach(r#""launch": {"command": []}"#), "empty"),
            (
                attach(r#""launch": {"command": ["m", "--allow-real"]}"#),
                "real accounts",
            ),
            (
                attach(r#""launch": {"command": ["m", "--live=1"]}"#),
                "real accounts",
            ),
            (attach(r#""launch": {"command": ["m", "{nope}"]}"#), "nope"),
            (
                attach(r#""launch": {"command": ["m"], "wait_s": 0}"#),
                "wait_s",
            ),
            (
                attach(r#""launch": {"command": ["m"], "wait_s": 601}"#),
                "wait_s",
            ),
            (
                attach(r#""launch": {"command": ["m"], "shell": "x"}"#),
                "shell",
            ),
            (
                attach(r#""params": [{"name": "app"}], "launch": {"command": ["m"]}"#),
                "app or venv",
            ),
        ];
        for (text, word) in cases {
            let error = parse(&text).unwrap_err();
            assert!(error.0.contains(word), "{word}: {error}");
        }
    }

    #[test]
    fn a_wrong_install_is_refused_with_the_reason() {
        let venv = |requirements: &str, index: &str, python: &str| {
            attach(&format!(
                r#""install": [{{"kind": "venv", "python": "{python}", "index": "{index}", "requirements": {requirements}}}]"#
            ))
        };
        let ok = format!(r#"[{{"name": "a", "version": "1.0", "sha256": ["{HASH}"]}}]"#);
        assert!(parse(&venv(&ok, "https://pypi.org/simple", "3.11")).is_ok());
        // A source distribution: one hash, and the wheels it is built with in the same list.
        let built = |hashes: &str, tool: &str| {
            format!(
                r#"[{{"name": "b", "version": "2", "sha256": [{hashes}], "source": true}}{tool}]"#
            )
        };
        let tool = format!(r#", {{"name": "setuptools", "version": "84", "sha256": ["{HASH}"]}}"#);
        let one = format!(r#""{HASH}""#);
        let source = parse(&venv(
            &built(&one, &tool),
            "https://pypi.org/simple",
            "3.12",
        ))
        .unwrap();
        let Some(InstallStep::Venv(spec)) = source.manifest.install.first() else {
            panic!("a venv step");
        };
        assert_eq!(
            spec.requirements
                .iter()
                .map(|r| r.source)
                .collect::<Vec<_>>(),
            [true, false]
        );
        for (text, word) in [
            (built(&format!("{one}, {one}"), &tool), "one sha256"),
            (built(&one, ""), "build tool"),
            (
                ok.replace(r#""version""#, r#""source": "yes", "version""#),
                "true or false",
            ),
        ] {
            let error = parse(&venv(&text, "https://pypi.org/simple", "3.12")).unwrap_err();
            assert!(error.0.contains(word), "{word}: {error}");
        }
        let cases = [
            (
                attach(r#""install": [{"kind": "shell", "run": "rm -rf /"}]"#),
                "no other step",
            ),
            (
                attach(r#""install": [{"kind": "check", "run": "x"}]"#),
                "unknown field",
            ),
            (
                attach(r#""install": [{"kind": "check"}, {"kind": "check"}]"#),
                "only one check",
            ),
            (
                attach(r#""install": [{"kind": "files", "from": "../x", "to": "y"}]"#),
                "relative",
            ),
            (
                attach(r#""install": [{"kind": "files", "from": "x", "to": "/etc"}]"#),
                "relative",
            ),
            (
                attach(r#""install": [{"kind": "files", "from": "x", "to": "C:y"}]"#),
                "relative",
            ),
            (
                attach(r#""install": [{"kind": "files", "from": "x"}]"#),
                "from and to",
            ),
            (venv(&ok, "http://pypi.org/simple", "3.11"), "https"),
            (venv(&ok, "https://a b", "3.11"), "https"),
            (venv(&ok, "https://pypi.org/simple", "3"), "python"),
            (venv(&ok, "https://pypi.org/simple", "2.7"), "python"),
            (
                venv("[]", "https://pypi.org/simple", "3.11"),
                "requirements",
            ),
            (
                venv(
                    r#"[{"name": "a", "version": "1.0"}]"#,
                    "https://pypi.org/simple",
                    "3.11",
                ),
                "sha256",
            ),
            (
                venv(
                    r#"[{"name": "a", "version": "1.0", "sha256": ["ABC"]}]"#,
                    "https://pypi.org/simple",
                    "3.11",
                ),
                "sha256",
            ),
            (
                venv(
                    r#"[{"name": "a", "version": ">=1", "sha256": ["x"]}]"#,
                    "https://pypi.org/simple",
                    "3.11",
                ),
                "pinned",
            ),
            (
                venv(
                    &format!(
                        r#"[{{"name": "a", "version": "1", "sha256": ["{HASH}"]}}, {{"name": "A", "version": "2", "sha256": ["{HASH}"]}}]"#
                    ),
                    "https://pypi.org/simple",
                    "3.11",
                ),
                "twice",
            ),
            (
                venv(
                    &format!(
                        r#"[{{"name": "a", "version": "1", "sha256": ["{HASH}"], "url": "x"}}]"#
                    ),
                    "https://pypi.org/simple",
                    "3.11",
                ),
                "unknown field",
            ),
        ];
        for (text, word) in cases {
            let error = parse(&text).unwrap_err();
            assert!(error.0.contains(word), "{word}: {error}");
        }
    }

    #[test]
    fn the_real_account_check_reads_the_flag_not_the_word() {
        for ok in ["--port", "--readonly", "{app}/real_time.py", "--mode=paper"] {
            assert!(!allows_real_accounts(ok), "{ok}");
        }
        for bad in [
            "--allow-real",
            "--allow_real",
            "--ALLOW-LIVE",
            "--real",
            "--live=true",
        ] {
            assert!(allows_real_accounts(bad), "{bad}");
        }
    }

    /// The declaration of the gmo-fx build that has the account part (`examples/provider-gmo-fx/account/`, not in the
    /// public tree) still asks for its two secrets and names no hosts: only its `version` differs from the 0.6.x
    /// declaration, so that a bundled copy keeps its approval (`provider_hub::carried_over`). Skipped where the
    /// directory is absent.
    #[test]
    fn the_gmo_fx_declaration_with_the_account_part_takes_the_key_but_does_not_need_it() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/provider-gmo-fx/account/provider.json");
        let Ok(text) = std::fs::read_to_string(&path) else {
            eprintln!("NOT RUN: {} is not in this tree", path.display());
            return;
        };
        let m = parse(&text).unwrap().manifest;
        assert_eq!(m.secret_names(), ["api_key", "api_secret"]);
        // The market needs no key (0.7.1): the provider starts without them, and the account part is added when they are set.
        assert!(m.params.iter().all(|p| p.optional && !p.required()));
        assert_eq!(
            m.hosts.as_deref(),
            Some(&["forex-api.coin.z.com".to_string()][..])
        );
        assert_eq!(m.name, "gmo-fx");
    }
}
