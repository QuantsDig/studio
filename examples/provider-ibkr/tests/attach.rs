//! attach(UDS)の振る舞い。Gateway は要らない(接続先は誰も待ち受けていないポート)。
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct Provider {
    child: Child,
    dir: PathBuf,
}

impl Provider {
    fn start(name: &str, extra: &[&str]) -> Provider {
        let dir =
            std::env::temp_dir().join(format!("qrp-attach-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let child = Self::spawn(&dir, extra);
        let p = Provider { child, dir };
        // 重い処理と重なると、新しいバイナリの初回起動は遅い(30秒まで待つ)。
        let deadline = Instant::now() + Duration::from_secs(30);
        while !p.socket().exists() {
            assert!(Instant::now() < deadline, "ソケットができない");
            std::thread::sleep(Duration::from_millis(50));
        }
        p
    }

    fn spawn(dir: &Path, extra: &[&str]) -> Child {
        Command::new(env!("CARGO_BIN_EXE_qrp-provider-ibkr"))
            .args(["--attach", "--socket"])
            .arg(dir.join("p").join("ibkr.sock"))
            .args(["--port", "7497", "--startup-wait-secs", "0"])
            .args(extra)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    fn socket(&self) -> PathBuf {
        self.dir.join("p").join("ibkr.sock")
    }

    /// セッションを開く。前のセッションの後片付け(最大250ms)と重なると `SESSION_BUSY` で断られるので、
    /// そのときは接続し直す(`retryable: true` の使い方)。
    fn open(&self) -> (Conn, Value) {
        let t0 = Instant::now();
        loop {
            let mut c = self.connect();
            let r = c.hello();
            if r["error"]["code"] != "SESSION_BUSY" || t0.elapsed() > Duration::from_secs(3) {
                return (c, r);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn connect(&self) -> Conn {
        let s = UnixStream::connect(self.socket()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        Conn {
            reader: BufReader::new(s.try_clone().unwrap()),
            writer: s,
            next_id: 0,
        }
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Conn {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    next_id: u64,
}

impl Conn {
    fn call(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        writeln!(
            self.writer,
            "{}",
            json!({"id": id, "method": method, "params": params})
        )
        .unwrap();
        loop {
            let mut line = String::new();
            let n = self.reader.read_line(&mut line).expect("応答が来ない");
            assert!(n > 0, "{method} の応答の前に切られた");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == id {
                return v;
            }
        }
    }

    fn hello(&mut self) -> Value {
        self.call(
            "hello",
            json!({"protocol": {"min": "0.1", "max": "0.1"}, "client": {"name": "t", "version": "0"}, "stage": 1}),
        )
    }

    /// 相手に閉じられるまで読む。閉じられるまでの時間を返す(`within` を過ぎたら None)。
    fn closed_within(&mut self, within: Duration) -> Option<Duration> {
        let t0 = Instant::now();
        let _ = self
            .reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(200)));
        while t0.elapsed() < within {
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) => return Some(t0.elapsed()),
                Ok(_) => {}
                Err(_) => {}
            }
        }
        None
    }
}

#[test]
fn socket_is_private_and_sessions_are_one_at_a_time() {
    let p = Provider::start("one", &["--session-idle-secs", "30"]);
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&p.socket()), 0o600, "ソケットは本人だけ");
    assert_eq!(
        mode(p.socket().parent().unwrap()),
        0o700,
        "置き場は本人だけ"
    );

    let (mut a, h1) = p.open();
    let instance = h1["result"]["instance"]["id"].as_str().unwrap().to_string();
    let epoch1 = h1["result"]["epoch"].as_str().unwrap().to_string();
    assert!(h1["result"]["now"].as_str().unwrap().ends_with('Z'));
    let spec = a.call("spec", json!({}));
    assert_eq!(spec["result"]["limits"]["session_idle_s"], 30);

    // 2つ目は SESSION_BUSY(再試行可)で断られ、最初のセッションは影響を受けない
    let mut b = p.connect();
    let busy = b.hello();
    assert_eq!(busy["error"]["code"], "SESSION_BUSY", "{busy}");
    assert_eq!(busy["error"]["retryable"], true);
    assert_eq!(busy["id"], 1);
    assert!(
        b.closed_within(Duration::from_secs(5)).is_some(),
        "断った接続は閉じられる"
    );
    assert!(a.call("ping", json!({}))["result"]["at"].is_string());

    // QRP が切れても、プロバイダは動き続ける。次のセッションは新しい epoch で、instance は同じ
    drop(a);
    std::thread::sleep(Duration::from_millis(600));
    let (_c, h2) = p.open();
    assert_eq!(
        h2["result"]["instance"]["id"],
        instance.as_str(),
        "プロセスは入れ替わっていない"
    );
    assert_ne!(
        h2["result"]["epoch"],
        epoch1.as_str(),
        "セッションごとに epoch が新しい"
    );
}

#[test]
fn shutdown_closes_only_the_session_and_idle_sessions_are_closed() {
    let p = Provider::start("idle", &["--session-idle-secs", "2"]);
    let (mut a, h) = p.open();
    let instance = h["result"]["instance"]["id"].clone();
    // shutdown は「このセッションを閉じる」で、プロバイダは終わらない
    assert_eq!(a.call("shutdown", json!({}))["result"], json!({}));
    assert!(a.closed_within(Duration::from_secs(5)).is_some());

    let mut b = p.connect();
    assert_eq!(
        b.hello()["result"]["instance"]["id"],
        instance,
        "shutdown のあとも同じプロセス"
    );

    // ping で保っている間は閉じない
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(800));
        assert!(b.call("ping", json!({}))["result"]["at"].is_string());
    }
    // 無通信が session_idle_s を超えたら、自分で閉じる
    let closed = b
        .closed_within(Duration::from_secs(8))
        .expect("無通信で閉じられる");
    assert!(
        closed >= Duration::from_millis(1500),
        "idle の前に閉じた: {closed:?}"
    );
    // 閉じたあとは、新しいセッションがつながる
    assert!(p.open().1["result"].is_object());
}

#[test]
fn a_stale_socket_is_replaced_and_a_live_one_is_refused() {
    let p = Provider::start("stale", &[]);
    // 生きているソケットに2つ目のプロバイダは入れない
    let mut second = Provider::spawn(&p.dir, &[]);
    let status = (0..100)
        .find_map(|_| {
            std::thread::sleep(Duration::from_millis(100));
            second.try_wait().unwrap()
        })
        .expect("2つ目が終わらない");
    assert_eq!(status.code(), Some(2));
    // 最初のプロバイダはそのまま使える
    assert!(p.open().1["result"].is_object());

    // 落ちたあとに残ったソケットのファイルは、次の起動で置き換わる
    let mut p = p;
    p.child.kill().unwrap();
    p.child.wait().unwrap();
    assert!(p.socket().exists(), "落ちたあともファイルは残る");
    p.child = Provider::spawn(&p.dir, &[]);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(s) = UnixStream::connect(p.socket()) {
            drop(s);
            break;
        }
        assert!(Instant::now() < deadline, "古いソケットが置き換わらない");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(p.open().1["result"].is_object());
}

/// ペーパーの Gateway で、QRP の入れ替え(セッションの切れ目)をまたいで、Gateway への接続と口座要約の購読が
/// 続くことを確かめる。`QRP_IBKR_PAPER=1 cargo test --test attach -- --ignored --nocapture`
#[test]
#[ignore = "ペーパーの IB Gateway が要る(QRP_IBKR_PAPER=1)"]
fn paper_attach_keeps_the_gateway_and_the_subscription_across_sessions() {
    if std::env::var("QRP_IBKR_PAPER").is_ok_and(|v| v == "1") {
        let port = std::env::var("QRP_IBKR_PORT").unwrap_or_else(|_| "4002".into());
        let p = Provider::start(
            "paper",
            &[
                "--port",
                &port,
                "--startup-wait-secs",
                "30",
                "--session-idle-secs",
                "30",
                "--refresh-min-secs",
                "1",
            ],
        );
        // QRP が来る前から、プロバイダは Gateway につながり、口座要約を受け取っている(最初の呼び出しは待つ)
        let (mut a, h1) = p.open();
        let instance = h1["result"]["instance"]["id"].clone();
        let first = a.call("account.balance", json!({}));
        assert_eq!(first["result"]["x-stale"], false, "{first}");
        let as_of1 = first["result"]["as_of"].as_str().unwrap().to_string();
        let list = a.call("accounts.list", json!({}));
        assert_eq!(list["result"]["accounts"][0]["env"], "PAPER");
        drop(a); // QRP が落ちた
        std::thread::sleep(Duration::from_secs(3));

        // QRP が戻る: 同じプロセス・新しい epoch。待たずに最新の値が読め、購読が続いていた(refresh で受け取り直せる)
        let (mut b, h2) = p.open();
        assert_eq!(
            h2["result"]["instance"]["id"], instance,
            "プロセスは動き続けていた"
        );
        let t0 = Instant::now();
        let again = b.call("account.balance", json!({}));
        assert!(t0.elapsed() < Duration::from_secs(2), "待たされた");
        assert_eq!(again["result"]["x-stale"], false, "{again}");
        assert!(again["result"]["as_of"].as_str().unwrap() >= as_of1.as_str());
        let fresh = b.call("account.balance", json!({"refresh": true}));
        assert!(
            fresh["result"]["as_of"].as_str().unwrap() > as_of1.as_str(),
            "{fresh}"
        );
    }
}

/// 終わるまで待つ(終了コード)。`within` を過ぎたら None。
fn exit_code(child: &mut Child, within: Duration) -> Option<i32> {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

#[test]
fn the_lock_keeps_a_second_provider_out_even_without_a_socket_to_probe() {
    let p = Provider::start("lock", &[]);
    let lock = p.socket().with_extension("lock");
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&lock), 0o600, "ロックのファイルは本人だけ");
    let pid: u32 = std::fs::read_to_string(&lock)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(pid, p.child.id(), "ロックのファイルに動いている側の pid");

    // ソケットのファイルが消えて接続の確かめが効かない状態でも、ロックで2つ目は入れない(終了コード2)
    std::fs::remove_file(p.socket()).unwrap();
    let mut second = Provider::spawn(&p.dir, &[]);
    assert_eq!(exit_code(&mut second, Duration::from_secs(10)), Some(2));
    assert_eq!(
        std::fs::read_to_string(&lock)
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap(),
        pid,
        "取れなかった側が、動いている側の pid を消さない"
    );
    assert!(!p.socket().exists(), "取れなかった側がソケットを作らない");
}

#[test]
fn a_dead_providers_lock_is_free_and_its_pid_is_replaced() {
    let mut p = Provider::start("relock", &[]);
    let lock = p.socket().with_extension("lock");
    let old: u32 = std::fs::read_to_string(&lock)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    p.child.kill().unwrap();
    p.child.wait().unwrap();
    // 落ちたあとも、ロックのファイルとソケットの残骸は残るが、ロックは OS が外す
    assert!(lock.exists() && p.socket().exists());
    p.child = Provider::spawn(&p.dir, &[]);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(s) = std::fs::read_to_string(&lock)
            && s.trim().parse::<u32>().ok() == Some(p.child.id())
            && UnixStream::connect(p.socket()).is_ok()
        {
            break;
        }
        assert!(Instant::now() < deadline, "残骸とロックを引き継げない");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_ne!(p.child.id(), old);
}

#[test]
fn something_else_listening_on_the_path_or_a_plain_file_is_never_removed() {
    // ロックを知らない別物(古い版など)が同じパスで待ち受けている: ロックが取れても入らない(終了コード2)
    let dir = std::env::temp_dir().join(format!("qrp-attach-test-{}-foreign", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("p")).unwrap();
    let sock = dir.join("p").join("ibkr.sock");
    let foreign = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    let mut child = Provider::spawn(&dir, &[]);
    assert_eq!(exit_code(&mut child, Duration::from_secs(10)), Some(2));
    assert!(
        UnixStream::connect(&sock).is_ok(),
        "別物のソケットを消していない"
    );
    drop(foreign);

    // ソケットでないファイルがあるパスには、消さずに失敗する
    std::fs::remove_file(&sock).unwrap();
    std::fs::write(&sock, "not a socket").unwrap();
    let mut child = Provider::spawn(&dir, &[]);
    assert_eq!(exit_code(&mut child, Duration::from_secs(10)), Some(2));
    assert_eq!(std::fs::read_to_string(&sock).unwrap(), "not a socket");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Gateway が「つながるが何も返さない」状態(ハンドシェイクで待たされる)でも、`hello` は即返る。
#[test]
fn hello_returns_at_once_while_the_gateway_connection_is_stuck() {
    // 受け付けるだけで返事をしない待ち受け(ハンドシェイクが終わらない Gateway の代わり)
    let silent = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = silent.local_addr().unwrap().port().to_string();
    let held = std::thread::spawn(move || {
        let mut conns = Vec::new();
        for c in silent.incoming().take(3).flatten() {
            conns.push(c);
        }
        std::thread::sleep(Duration::from_secs(15));
    });

    let p = Provider::start("stuck", &["--allow-live", "--port", &port]);
    // 起動から接続のハンドシェイクが始まっている。そこへ hello
    std::thread::sleep(Duration::from_millis(500));
    let mut c = p.connect();
    let t0 = Instant::now();
    let h = c.hello();
    let took = t0.elapsed();
    assert!(h["result"]["instance"]["id"].is_string(), "{h}");
    assert!(
        took < Duration::from_secs(1),
        "hello が接続を待っている: {took:?}"
    );
    // 接続前の呼び出しは、猶予(0秒)のあとは待たずに NOT_READY
    let t1 = Instant::now();
    let r = c.call("account.balance", json!({}));
    assert_eq!(r["error"]["code"], "NOT_READY", "{r}");
    assert!(t1.elapsed() < Duration::from_secs(1));
    drop(c);
    drop(p);
    drop(held);
}
