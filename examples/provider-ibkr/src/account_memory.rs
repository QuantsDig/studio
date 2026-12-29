//! つながった Gateway の口座を、初めて見たときに覚え、以後は照合する(0.6.5)。
//!
//! 同じ機械で別の人の IB Gateway につながったとき(ポートの取り違えなど)に、その人の口座を読んだり
//! その人の口座へ注文を届けたりしないため。`--expect-account` を手で書かなくても効くようにした。
//!
//! - 覚える場所: `~/.qrp-rs/providers/ibkr-accounts.json`(`--accounts-file` で変えられる)。本人だけが
//!   読める(unix 0600)。口座番号はそのまま書かず、ファイルごとの乱数(salt)をつけた SHA-256 で持つ。
//!   口座番号は桁が少ないので、ファイルを持つ人が総当たりすれば戻せる。目的は「画面やログに番号を
//!   出さない」ことで、秘密を守ることではない。
//! - ペーパー(`DU…`)と実口座は別々に覚える。同じ人でもペーパーと実は口座番号が違うため。
//! - 照合: 今見えている口座のうち、その種類で覚えた口座が1つも無ければ ACCOUNT_MISMATCH。
//!   覚えた口座が1つでもあれば通す(口座の追加で止めない)。新しく見えた口座は覚え足さない。
//! - 覚え直し: ファイルを消して(種類だけなら、その欄を消して)プロバイダを起動し直す。ユーザーの操作。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// 口座の種類。ペーパーと実は別々に覚える。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Paper,
    Live,
}

impl Kind {
    pub fn of(account: &str) -> Kind {
        if account.starts_with("DU") {
            Kind::Paper
        } else {
            Kind::Live
        }
    }

    fn key(self) -> &'static str {
        match self {
            Kind::Paper => "paper",
            Kind::Live => "live",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Paper => "ペーパー",
            Kind::Live => "実口座",
        }
    }
}

/// 照合の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// 覚えた口座が見えている。
    Known,
    /// 初めてなので覚えた(`kinds` はこの回に覚えた種類)。
    Remembered(Vec<Kind>),
    /// その種類で覚えた口座が、見えている口座に1つも無い。
    Mismatch(Kind),
    /// 覚える場所が無い・読めない・書けない(照合しない。理由はログへ)。
    Off(String),
}

pub struct AccountMemory {
    path: Option<PathBuf>,
}

impl AccountMemory {
    pub fn new(path: Option<PathBuf>) -> AccountMemory {
        AccountMemory { path }
    }

    /// 既定の場所。`HOME`(Windows は `USERPROFILE`)が無ければ None(照合しない)。
    pub fn default_path() -> Option<PathBuf> {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|h| PathBuf::from(h).join(".qrp-rs/providers/ibkr-accounts.json"))
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// 見えている口座を、覚えた口座と照らす。種類ごとに、覚えていなければ覚える。
    pub fn check(&self, accounts: &[String]) -> Verdict {
        let Some(path) = &self.path else {
            return Verdict::Off(
                "覚える場所がありません(HOME が無い。--accounts-file で指定できます)".into(),
            );
        };
        let mut stored = match read(path) {
            Ok(v) => v,
            Err(e) => return Verdict::Off(e),
        };
        let salt = match stored["salt"].as_str() {
            Some(s) => s.to_string(),
            None => {
                let s = new_salt();
                stored["salt"] = json!(s);
                s
            }
        };
        let mut remembered = Vec::new();
        for kind in [Kind::Paper, Kind::Live] {
            let seen: BTreeSet<String> = accounts
                .iter()
                .filter(|a| Kind::of(a) == kind)
                .map(|a| digest(&salt, a))
                .collect();
            if seen.is_empty() {
                continue;
            }
            let known: BTreeSet<String> = stored[kind.key()]
                .as_array()
                .map(|v| {
                    v.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if known.is_empty() {
                stored[kind.key()] = json!(seen.into_iter().collect::<Vec<_>>());
                remembered.push(kind);
            } else if known.is_disjoint(&seen) {
                return Verdict::Mismatch(kind);
            }
        }
        if remembered.is_empty() {
            return Verdict::Known;
        }
        stored["note"] = json!(
            "QuantsDig の ibkr プロバイダが、初めてつながった Gateway の口座を覚えたもの(口座番号は salt つき SHA-256)。別の口座に変えるときは、このファイル(または paper/live の欄)を消してプロバイダを起動し直す"
        );
        match write(path, &stored) {
            Ok(()) => Verdict::Remembered(remembered),
            Err(e) => Verdict::Off(e),
        }
    }
}

fn digest(salt: &str, account: &str) -> String {
    let mut h = Sha256::new();
    h.update(salt.as_bytes());
    h.update(b"\0");
    h.update(account.as_bytes());
    let out = h.finalize();
    let mut s = String::from("sha256:");
    for b in out {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn new_salt() -> String {
    let mut buf = [0u8; 16];
    if getrandom::fill(&mut buf).is_err() {
        // 乱数が取れないときは時刻で代える(番号を伏せる目的には足りる)。
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        buf.copy_from_slice(&t.to_le_bytes());
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn read(path: &Path) -> Result<Value, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let v: Value = serde_json::from_str(&text)
                .map_err(|_| format!("{} の形が読めません(消せば覚え直します)", path.display()))?;
            if !v.is_object() {
                return Err(format!(
                    "{} の形が読めません(消せば覚え直します)",
                    path.display()
                ));
            }
            Ok(v)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({"version": 1})),
        Err(e) => Err(format!("{} を読めません: {e}", path.display())),
    }
}

fn write(path: &Path, v: &Value) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{} に書けません: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(v).unwrap_or_default() + "\n";
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp).map_err(fail)?;
        f.write_all(text.as_bytes()).map_err(fail)?;
        f.sync_all().map_err(fail)?;
    }
    std::fs::rename(&tmp, path).map_err(fail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ibkr-mem-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("ibkr-accounts.json")
    }

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_first_gateway_is_remembered_and_another_persons_is_refused() {
        let path = tmp("first");
        let m = AccountMemory::new(Some(path.clone()));
        assert_eq!(
            m.check(&v(&["DU0001234"])),
            Verdict::Remembered(vec![Kind::Paper])
        );
        assert_eq!(m.check(&v(&["DU0001234"])), Verdict::Known);
        assert_eq!(m.check(&v(&["DU0009999"])), Verdict::Mismatch(Kind::Paper));
        // 覚えた口座があれば、口座が増えても止めない。
        assert_eq!(m.check(&v(&["DU0001234", "DU0005555"])), Verdict::Known);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("DU0001234"), "番号をそのまま書かない");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn paper_and_live_are_remembered_separately() {
        let m = AccountMemory::new(Some(tmp("kinds")));
        assert_eq!(
            m.check(&v(&["DU0001234"])),
            Verdict::Remembered(vec![Kind::Paper])
        );
        // 同じ人の実口座(番号が違う)は、初めての実口座として覚える。
        assert_eq!(
            m.check(&v(&["U0007777"])),
            Verdict::Remembered(vec![Kind::Live])
        );
        assert_eq!(m.check(&v(&["U0008888"])), Verdict::Mismatch(Kind::Live));
        assert_eq!(m.check(&v(&["DU0001234"])), Verdict::Known);
    }

    #[test]
    fn a_deleted_file_is_learned_again_and_a_broken_one_turns_the_check_off() {
        let path = tmp("reset");
        let m = AccountMemory::new(Some(path.clone()));
        m.check(&v(&["DU0001234"]));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            m.check(&v(&["DU0009999"])),
            Verdict::Remembered(vec![Kind::Paper])
        );
        std::fs::write(&path, "not json").unwrap();
        assert!(matches!(m.check(&v(&["DU0009999"])), Verdict::Off(_)));
        assert!(matches!(
            AccountMemory::new(None).check(&v(&["DU1"])),
            Verdict::Off(_)
        ));
    }
}
