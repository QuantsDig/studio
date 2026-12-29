//! attach(UDS): 常駐するプロバイダへ、同じPCの QRP がソケットで接続しに行く(仕様 §2.1)。
//!
//! - ソケットは `~/.qrp-rs/providers/<名前>.sock`(`--socket` で変えられる)。置き場のディレクトリは本人だけ
//!   (0700)、ソケットのファイルも本人だけ(0600)。
//! - セッションは同時に1つ。2つ目の接続は、最初の要求(`hello`)に `SESSION_BUSY`(再試行可)を返して閉じる。
//! - 起動時に `~/.qrp-rs/providers/<名前>.lock`(ソケットと同じ場所・同じ名前の `.lock`)の排他ロック(`flock`)を取り、
//!   プロセスが生きている間は持つ。取れなければ(同じ名前のプロバイダが動いている)自分で終了する(終了コード2)。
//!   ロックのファイルには pid を書く(読む人のための情報で、排他はロックで決まる)。
//! - 無通信が `--session-idle-secs`(`limits.session_idle_s`)続いたら、自分からセッションを閉じる。
//! - QRP が切れても、プロバイダは終わらず、Gateway への接続と口座要約の購読を保つ。次のセッションは新しい
//!   `epoch` で始まり、`hello.instance` は同じ(QRP を入れ替えても動き続けていたと分かる)。

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::{Fail, Shared, process_line};

/// プロバイダの名前(ソケットのファイル名)。
const NAME: &str = "ibkr";
/// 読みの待ち。この間隔で、無通信・`shutdown`・終了を見る。
const TICK: Duration = Duration::from_millis(250);

/// 既定のソケットのパス。`~/.qrp-rs/providers/ibkr.sock`。
pub fn default_socket() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME")
        .ok_or("HOME が無いので、既定のソケットの場所を決められません。--socket を使う")?;
    Ok(PathBuf::from(home)
        .join(".qrp-rs")
        .join("providers")
        .join(format!("{NAME}.sock")))
}

/// ロックのファイル: ソケットと同じ場所・同じ名前の `.lock`(`ibkr.sock` → `ibkr.lock`)。
pub fn lock_path(socket: &Path) -> PathBuf {
    socket.with_extension("lock")
}

/// 置き場を用意する(本人だけ。新しく作るときだけ権限を決め、既存の置き場は触らない)。
fn prepare_dir(path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("置き場を作れません: {e}"))?;
    }
    Ok(())
}

/// 同じ名前のプロバイダが2つ動かないように、排他ロックを取る。返す `File` を持っている間がロックの間
/// (プロセスが終われば、落ちたときも OS が外す)。取れなければ、別のプロバイダが動いている。
pub fn acquire_lock(socket: &Path) -> Result<File, String> {
    prepare_dir(socket)?;
    let path = lock_path(socket);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false) // 取れる前に、動いている側の pid を消さない
        .mode(0o600)
        .open(&path)
        .map_err(|e| format!("ロックのファイルを開けません: {e}"))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            return Err("別のプロバイダが動いています(ロックが取れません)".to_string());
        }
        Err(std::fs::TryLockError::Error(e)) => return Err(format!("ロックを取れません: {e}")),
    }
    // 取れたあとで、自分の pid に書き換える(読む人のための情報)。
    file.set_len(0)
        .and_then(|()| writeln!(file, "{}", std::process::id()))
        .and_then(|()| file.flush())
        .map_err(|e| format!("ロックのファイルに書けません: {e}"))?;
    Ok(file)
}

/// ソケットを用意する(ロックを取ったあとに呼ぶ)。ロックを持つのは自分だけなので、ソケットのファイルが残って
/// いれば残骸のはずだが、ロックを知らない古い版や別物が同じパスで待ち受けているかもしれないので、消す前に
/// 接続を試す。つながれば入らない(失敗)。**接続を拒否されたとき(誰も聞いていない残骸)だけ**消して作り直す。
/// ソケットでないファイルや、拒否以外の失敗は、消さずに失敗する。
pub fn bind(path: &Path) -> Result<UnixListener, String> {
    prepare_dir(path)?;
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => match UnixStream::connect(path) {
            Ok(_) => return Err("別のプロバイダがこのソケットで動いています".to_string()),
            Err(e) if e.kind() == ErrorKind::ConnectionRefused => {
                std::fs::remove_file(path).map_err(|e| format!("古いソケットを消せません: {e}"))?
            }
            Err(e) => return Err(format!("ソケットの残骸か確かめられません: {e}")),
        },
        Ok(_) => return Err("ソケットのパスに、ソケットでないファイルがあります".to_string()),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(format!("ソケットのパスを調べられません: {e}")),
    }
    // 0600 にしてから置き場に現れるようにする: 本人だけの一時の置き場(0700)で作って権限を決め、`rename` で移す
    // (作ってから `chmod` までの間に、既定の権限〔0755〕のソケットが見える時間をなくす)。
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!(".{NAME}-bind-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&tmp)
        .map_err(|e| format!("一時の置き場を作れません: {e}"))?;
    let result: Result<UnixListener, String> = (|| {
        let staged = tmp.join("s");
        let listener =
            UnixListener::bind(&staged).map_err(|e| format!("ソケットを開けません: {e}"))?;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("ソケットの権限を 0600 にできません: {e}"))?;
        std::fs::rename(&staged, path).map_err(|e| format!("ソケットを置けません: {e}"))?;
        Ok(listener)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    let listener = result?;
    Ok(listener)
}

/// 接続を待ち受けて、セッションを1つずつ処理する(ブロックする)。
pub fn serve(sh: Arc<Shared>) -> Result<(), String> {
    let path = match &sh.cfg.socket {
        Some(p) => p.clone(),
        None => default_socket()?,
    };
    // ロックはプロセスが生きている間持つ(この関数は待ち受けから戻らない)。
    let _lock = acquire_lock(&path)?;
    let listener = bind(&path)?;
    eprintln!("ibkr: attach で待ち受けています(ソケットは本人だけ)");
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let sh = sh.clone();
        std::thread::spawn(move || connection(sh, stream));
    }
    Ok(())
}

fn connection(sh: Arc<Shared>, stream: UnixStream) {
    // 同時に1つ。取れなければ、断る側に回る。
    if sh
        .session_busy
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return refuse(stream);
    }
    session(&sh, stream);
    sh.session_busy.store(false, Ordering::SeqCst);
}

/// 2つ目の接続: 最初の要求に `SESSION_BUSY` を返して閉じる。
fn refuse(stream: UnixStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut line = String::new();
    if BufReader::new(stream).read_line(&mut line).is_err() {
        return;
    }
    let id = serde_json::from_str::<Value>(line.trim())
        .ok()
        .and_then(|v| v.get("id").cloned())
        .unwrap_or(Value::Null);
    let fail = Fail::new("SESSION_BUSY", "別のセッションがつながっています");
    let _ = writeln!(writer, "{}", json!({"id": id, "error": fail.to_json()}));
}

fn session(sh: &Arc<Shared>, stream: UnixStream) {
    let _ = stream.set_read_timeout(Some(TICK));
    let Ok(writer) = stream.try_clone() else {
        return;
    };
    let generation = sh.begin_session(Box::new(writer));
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let mut last = Instant::now();
    let idle = sh.cfg.session_idle;
    loop {
        if sh.stopping.load(Ordering::Relaxed) || sh.session_close.load(Ordering::Relaxed) {
            break;
        }
        match reader.read_line(&mut line) {
            Ok(0) => break, // QRP が切れた
            Ok(_) => {
                last = Instant::now();
                if line.ends_with('\n') {
                    process_line(sh, &line);
                    line.clear();
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if last.elapsed() >= idle {
                    eprintln!("ibkr: 無通信が続いたので、セッションを閉じます");
                    break;
                }
            }
            Err(_) => break,
        }
    }
    sh.end_session(generation);
}
