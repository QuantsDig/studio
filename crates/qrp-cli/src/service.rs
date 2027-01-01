//! The Service process and its control from the CLI.
//!
//! `start` runs the current release's binary as `qrp __service <home> <port>`, detached in its
//! own session. The Service holds `run/service.lock` for its whole life, so liveness is a
//! `flock` probe rather than a pid check. It binds 127.0.0.1 only (all interfaces, with a
//! peer filter, when `lan-access` lists the home LAN's networks; see lan.rs) and answers
//! `GET /api/health` with `{"build_id": ..., "data_root_readable": ...}` over a minimal
//! HTTP/1.1 handler (one request per connection).

use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};

use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use qrp_data::schedule::Scheduler;
use serde_json::Value;

use crate::api::{self, App};
use crate::error::{Context, Error, Result};
use crate::features::Previews;
use crate::fetch::Providers;
use crate::home::{BUILD_ID, Home, ServiceInfo, binary_in};
use crate::lan::Lan;
use crate::queue::{INTERRUPTED, Queue, WORKER_LOST};
use crate::remote::Remote;
use crate::strategies;
use crate::{compute, daily, http, worker};

/// The internal argument that makes `qrp` run as the Service. Not an operation.
pub const SERVICE_ARG: &str = "__service";

const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
const STOP_TIMEOUT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(50);
/// How long a starting Service retries `run/service.lock` while a probe holds it.
const LOCK_RETRY: Duration = Duration::from_millis(500);
const IO_TIMEOUT: Duration = Duration::from_secs(5);
/// The variable that turns macOS's large cache off for the Service (not in `man malloc`;
/// a macOS that does not read it runs the Service with the cache, as before).
#[cfg(target_os = "macos")]
const LARGE_CACHE: &str = "MallocLargeCache";

/// Starts the Service from the current release on `port` and waits until it reports the
/// current build as healthy. The caller holds the operations lock and has checked that no
/// Service is running.
pub fn start(home: &Home, port: u16) -> Result<ServiceInfo> {
    let build_id = home.current()?;
    let exe = binary_in(&home.release(&build_id));
    let log_path = home.log_file();
    let log = File::create(&log_path).context(|| format!("create {}", log_path.display()))?;
    let log_err = log
        .try_clone()
        .context(|| format!("open {}", log_path.display()))?;
    let mut command = Command::new(&exe);
    command
        .arg(SERVICE_ARG)
        .arg(home.root())
        .arg(port.to_string())
        .current_dir(home.root())
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err);
    // macOS's allocator keeps freed large regions resident and dirty (its large cache), so a
    // heavy job run after another peaked higher by them (QQL portfolio's 5 parameter sets
    // 441MB against 1 set 332MB; without the cache 327MB and 311MB, the same time). The
    // variable is read when the process starts; one already set is left as it is.
    #[cfg(target_os = "macos")]
    if std::env::var_os(LARGE_CACHE).is_none() {
        command.env(LARGE_CACHE, "0");
    }
    detach(&mut command);
    let mut child = command
        .spawn()
        .context(|| format!("spawn {}", exe.display()))?;
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    loop {
        if let Some(status) = child.try_wait().context(|| "wait for the Service".into())? {
            return Err(Error::Op(format!(
                "the Service exited during startup ({status}); see {}",
                log_path.display()
            )));
        }
        // Healthy means this child answers: the build matches and the lock holder's recorded
        // pid is the child's, so another process on the port is not mistaken for it.
        if alive(port).is_ok_and(|answering| answering == build_id)
            && let Some(info) = started(home, child.id())
        {
            return Ok(info);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            // The Service's own log would end without a word of why it is gone.
            note_ended_at_start(&log_path);
            return Err(Error::Op(format!(
                "the Service did not become healthy within {}s; see {}",
                STARTUP_TIMEOUT.as_secs(),
                log_path.display()
            )));
        }
        std::thread::sleep(POLL);
    }
}

/// Says in the Service's log that `start` ended it, after its last line.
fn note_ended_at_start(log_path: &Path) {
    let line = format!(
        "qrp start: ended the Service: it did not answer /api/alive within {}s of its start\n",
        STARTUP_TIMEOUT.as_secs()
    );
    let written = fs::OpenOptions::new()
        .append(true)
        .open(log_path)
        .and_then(|mut log| log.write_all(line.as_bytes()));
    if let Err(error) = written {
        eprintln!("qrp start: {}: {error}", log_path.display());
    }
}

/// Runs the child in its own session, so that it outlives the terminal that started it.
#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe and touches no memory of the parent.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// The handle values [`detach`] looks at on Windows: the first 65,536 (a value is a multiple
/// of 4). `start` holds a few dozen handles, so the values are far below the end; the whole
/// scan is some 65,000 cheap calls.
#[cfg(windows)]
const SCAN_TO: usize = 1 << 18;

/// Runs the child without a console and in its own process group, so that it outlives the
/// console that started it and does not receive its Ctrl+C.
#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::{
        GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
    };
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    // Windows hands a new process every inheritable handle of this one, whatever it is given
    // as its standard streams: when `start` itself has a pipe for its output (a script, a
    // test, `| tee`), the Service would hold the pipe's write end for as long as it runs, and
    // whoever reads the pipe to its end would wait for ever. This process's own streams are
    // made not inheritable (a stream that is no handle, or not open, fails and stays as it
    // is); the Service's own streams are the log and the null device, given below.
    let streams = [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ];
    for handle in streams {
        // SAFETY: a handle of this process's streams, or one that is not valid (the call fails).
        unsafe { SetHandleInformation(handle.cast(), HANDLE_FLAG_INHERIT, 0) };
    }
    // The streams are not all there is (旧Issue 2176): a nested `powershell -File inner.ps1`
    // whose output the outer one reads gives the inner shell the outer pipe as an inheritable
    // handle that is not its standard stream (its own streams are another pipe), and the inner
    // shell hands it on to `start` with every other inheritable handle. The Service would hold
    // that pipe's write end, and the outer reader would not see its end. So every inheritable
    // handle this process holds is made not inheritable here. The streams the Service is given
    // (the log and the null device, below) are made inheritable by the standard library inside
    // `spawn`, after this: nothing the Service needs is taken away. Handle values are
    // multiples of 4; a value that is no handle fails and is passed.
    for value in (4..SCAN_TO).step_by(4) {
        let handle = value as HANDLE;
        let mut flags = 0;
        // SAFETY: a value that is no handle of this process only makes the call fail.
        unsafe {
            if GetHandleInformation(handle, &mut flags) != 0 && flags & HANDLE_FLAG_INHERIT != 0 {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

/// The Service `pid` recorded, once it holds the lock and has written its pid file. The child
/// takes the lock, then binds, then writes the pid file, so a missing pid file while the lock is
/// held means "not yet", not a failure: when another Service of the same build already answers
/// on the port, the child exits on the bind, and `start` then says that it exited.
fn started(home: &Home, pid: u32) -> Option<ServiceInfo> {
    match home.running_service() {
        Ok(Some(info)) if info.pid == pid => Some(info),
        _ => None,
    }
}

/// A Service that `stop` stopped, and how many `RUNNING` tasks became `FAILED`
/// (`INTERRUPTED`).
pub struct Stopped {
    pub info: ServiceInfo,
    pub interrupted: usize,
}

/// Ends the running Service (SIGTERM; on Windows `taskkill /F`, which ends it as SIGTERM does,
/// without a handler) and waits until it releases `run/service.lock`, then
/// marks the tasks its Worker was running `FAILED` (`INTERRUPTED`). Returns `None` when no
/// Service was running.
pub fn stop(home: &Home) -> Result<Option<Stopped>> {
    let Some(info) = home.running_service()? else {
        return Ok(None);
    };
    let pid = info.pid;
    terminate(pid)?;
    let deadline = Instant::now() + STOP_TIMEOUT;
    while home.service_running()? {
        if Instant::now() >= deadline {
            return Err(Error::Op(format!(
                "the Service (pid {pid}) did not stop within {}s",
                STOP_TIMEOUT.as_secs()
            )));
        }
        std::thread::sleep(POLL);
    }
    home.remove_pid_file()?;
    let interrupted = Queue::new(&home.data_root()).fail_running(INTERRUPTED)?;
    Ok(Some(Stopped { info, interrupted }))
}

/// Sends SIGTERM to `pid`. The pid is the live lock holder's: the Service writes the pid file
/// after taking the lock, and the lock is held, so the pid is not reused.
#[cfg(unix)]
fn terminate(pid: u32) -> Result<()> {
    let pid =
        libc::pid_t::try_from(pid).map_err(|_| Error::Op(format!("pid {pid} is out of range")))?;
    // SAFETY: kill only sends a signal.
    if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
        return Err(Error::Io(
            format!("signal pid {pid}"),
            std::io::Error::last_os_error(),
        ));
    }
    Ok(())
}

/// Ends `pid` with `taskkill /F` from the system directory. The pid is the live lock holder's,
/// as on Unix.
#[cfg(windows)]
fn terminate(pid: u32) -> Result<()> {
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let taskkill = Path::new(&system_root).join(r"System32\taskkill.exe");
    let output = Command::new(&taskkill)
        .args(["/PID", &pid.to_string(), "/F"])
        .stdin(Stdio::null())
        .output()
        .context(|| format!("run {}", taskkill.display()))?;
    if !output.status.success() {
        return Err(Error::Op(format!(
            "taskkill /PID {pid} /F: {} {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

/// The answer of `GET /api/health`.
pub struct Health {
    pub build_id: String,
    pub data_root_readable: bool,
}

/// Requests `GET /api/<name>` from the Service on `port`: the JSON of a 200, and what to say
/// when it is not of the expected shape.
fn get(port: u16, name: &str) -> Result<(Value, String)> {
    let what = || format!("GET http://127.0.0.1:{port}/api/{name}");
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&addr, IO_TIMEOUT).context(what)?;
    stream.set_read_timeout(Some(IO_TIMEOUT)).context(what)?;
    let request =
        format!("GET /api/{name} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).context(what)?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).context(what)?;
    let response = String::from_utf8_lossy(&response);
    let (head, body) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| Error::Op(format!("{}: malformed response", what())))?;
    let status = head.lines().next().unwrap_or_default();
    if !status.starts_with("HTTP/1.1 200 ") {
        return Err(Error::Op(format!("{}: {status}", what())));
    }
    let value: Value =
        serde_json::from_str(body).map_err(|error| Error::Op(format!("{}: {error}", what())))?;
    Ok((value, format!("{}: unexpected body {body}", what())))
}

/// Requests `GET /api/health` from the Service on `port`.
pub fn health(port: u16) -> Result<Health> {
    let (value, unexpected) = get(port, "health")?;
    match (
        value["build_id"].as_str(),
        value["data_root_readable"].as_bool(),
    ) {
        (Some(build_id), Some(data_root_readable)) => Ok(Health {
            build_id: build_id.to_owned(),
            data_root_readable,
        }),
        _ => Err(Error::Op(unexpected)),
    }
}

/// The build of the Service that answers on `port` (`GET /api/alive`): asked by `start`,
/// and answered without reading the Data Plane, so that a Data Plane that is slow to open
/// (large, or being sealed at this start) does not look like a Service that did not start.
fn alive(port: u16) -> Result<String> {
    let (value, unexpected) = get(port, "alive")?;
    value["build_id"]
        .as_str()
        .map(str::to_owned)
        .ok_or(Error::Op(unexpected))
}

/// The authority of `public-origin`, or none when the file does not exist. A file that does not
/// hold one origin stops the Service from starting, so a typo is not mistaken for "loopback only".
fn public_origin(home: &Home) -> Result<Option<String>> {
    let path = home.public_origin_file();
    match fs::read_to_string(&path) {
        Ok(text) => api::public_authority(&text)
            .map(Some)
            .map_err(|error| Error::Op(format!("{}: {error}", path.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Op(format!("read {}: {error}", path.display()))),
    }
}

/// The networks of `lan-access`, or none when the file does not exist. A file that does not
/// hold private networks stops the Service from starting, so a typo is not mistaken for "off".
/// Sets the memory limit of this process from the home's `memory-limit-mb` (a whole number
/// of MB; at least the least limit), and says the limit in force. It never changes a result,
/// only how much runs at once.
fn memory_limit(home: &Home) -> Result<()> {
    use qrp_data::memory;
    match fs::read_to_string(home.memory_limit_file()) {
        Ok(text) => {
            let mb: u64 = text.trim().parse().map_err(|_| {
                Error::Op(format!(
                    "memory-limit-mb must be a whole number of MB like 2000, not {:?}",
                    text.trim()
                ))
            })?;
            memory::set_limit_bytes(mb.saturating_mul(1_000_000));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(Error::Op(format!(
                "read {}: {error}",
                home.memory_limit_file().display()
            )));
        }
    }
    eprintln!(
        "qrp service: memory limit {} MB (least {} MB, physical memory {})",
        memory::limit_bytes() / 1_000_000,
        memory::LEAST_LIMIT_BYTES / 1_000_000,
        memory::physical_bytes().map_or("unknown".to_owned(), |bytes| format!(
            "{} MB",
            bytes / 1_000_000
        ))
    );
    Ok(())
}

fn lan_access(home: &Home, port: u16) -> Result<Option<Lan>> {
    let path = home.lan_access_file();
    match fs::read_to_string(&path) {
        Ok(text) => Lan::parse(&text, port)
            .map(Some)
            .map_err(|error| Error::Op(format!("{}: {error}", path.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Op(format!("read {}: {error}", path.display()))),
    }
}

/// The public demo of `public-demo`, or none when the file does not exist (public_demo.rs). The
/// files that open the Service another way (`public-origin`, `lan-access`, `remote-entry`,
/// `fx-follow`) stop it from starting beside the mark: a demo for anyone is not also a home's.
fn public_demo(home: &Home) -> Result<Option<crate::public_demo::PublicDemo>> {
    let path = home.public_demo_file();
    let demo = match fs::read_to_string(&path) {
        Ok(text) => crate::public_demo::PublicDemo::parse(&text)
            .map_err(|error| Error::Op(format!("{}: {error}", path.display())))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::Op(format!("read {}: {error}", path.display()))),
    };
    for other in [
        home.public_origin_file(),
        home.lan_access_file(),
        home.remote_entry_file(),
        home.fx_follow_file(),
        home.provider_data_follow_file(),
    ] {
        if other.exists() {
            return Err(Error::Op(format!(
                "{} and {} are not used together: a public demo is not opened another way",
                path.display(),
                other.display()
            )));
        }
    }
    Ok(Some(demo))
}

/// The remote entry of `remote-entry`, or none when the file does not exist. A file that does
/// not hold one port and one origin stops the Service from starting, so a typo is not mistaken
/// for "off".
fn remote_entry(home: &Home, port: u16) -> Result<Option<Remote>> {
    let path = home.remote_entry_file();
    match fs::read_to_string(&path) {
        Ok(text) => Remote::parse(&text, port)
            .map(Some)
            .map_err(|error| Error::Op(format!("{}: {error}", path.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Op(format!("read {}: {error}", path.display()))),
    }
}

/// The token of `remote-token` for the remote entry, or none when the file does not exist. A
/// file that is not a token, or one that other users of the machine can read, stops the
/// Service from starting; so does a loopback `http` origin without the file (nothing else
/// would tell one local program from another). The token itself is never printed.
fn remote_token(home: &Home, remote: &Remote) -> Result<Option<crate::remote::Token>> {
    let path = home.remote_token_file();
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if remote.loopback {
                return Err(Error::Op(format!(
                    "remote-entry names an http origin on loopback ({}), which needs a token: put one line of {} or more characters in {} (for example `openssl rand -hex 32`)",
                    remote.origin(),
                    crate::remote::TOKEN_MIN,
                    path.display()
                )));
            }
            return Ok(None);
        }
        Err(error) => return Err(Error::Op(format!("read {}: {error}", path.display()))),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path)
            .map_err(|error| Error::Op(format!("read {}: {error}", path.display())))?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            return Err(Error::Op(format!(
                "{} can be read by other users of this machine (mode {:o}); run `chmod 600` on it",
                path.display(),
                mode & 0o777
            )));
        }
    }
    crate::remote::Token::parse(&text)
        .map(Some)
        .map_err(|error| Error::Op(format!("{}: {error}", path.display())))
}

/// The pairs of `fx-follow`, or none when the file does not exist. A file that does not name
/// a provider and a pair of the table stops the Service from starting.
fn fx_follow(home: &Home) -> Result<Option<crate::fx_follow::Follow>> {
    followed(&crate::fx_follow::FX, home.fx_follow_file())
}

/// The datasets of `provider-data-follow`, or none when the file does not exist. A line that
/// is not a provider and a dataset stops the Service from starting.
fn provider_data_follow(home: &Home) -> Result<Option<crate::provider_data_follow::Follow>> {
    let path = home.provider_data_follow_file();
    match fs::read_to_string(&path) {
        Ok(text) => crate::provider_data_follow::Follow::parse(&text)
            .map(Some)
            .map_err(|error| Error::Op(format!("{}: {error}", path.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Op(format!("read {}: {error}", path.display()))),
    }
}

/// What the file of `kind` names, or none when it does not exist.
fn followed(
    kind: &crate::fx_follow::Kind,
    path: std::path::PathBuf,
) -> Result<Option<crate::fx_follow::Follow>> {
    match fs::read_to_string(&path) {
        Ok(text) => crate::fx_follow::Follow::parse_of(kind, &text)
            .map(Some)
            .map_err(|error| Error::Op(format!("{}: {error}", path.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Op(format!("read {}: {error}", path.display()))),
    }
}

/// The Service process: `qrp __service <home> <port>`. Runs until it is signalled.
pub fn run(home: &Path, port: &str) -> ExitCode {
    match serve(&Home::at(home.to_owned()), port) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("qrp service: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `quantsdig serve-demo`: the Service of a public demo (public_demo.rs), run in the
/// foreground until it is signalled, for a container whose process is the Service itself (a
/// cloud front starts it and watches it; `start` leaves the Service behind and returns). It
/// makes the layout of the home and the mark `public-demo` when they are not there, then runs
/// as `quantsdig __service <home> <port>` does. The port is `QUANTSDIG_PORT`, which a
/// container's start line may set from its front's `PORT`.
pub fn serve_demo(home: &Home, port: u16) -> Result<()> {
    home.create_layout()?;
    let mark = home.public_demo_file();
    if !mark.exists() {
        fs::write(
            &mark,
            "# A public demo: made by `quantsdig serve-demo` (docs/spec/runtime.md 1.6.3).\n",
        )
        .context(|| format!("write {}", mark.display()))?;
    }
    serve(home, &port.to_string())
}

/// Test-only, read when the Service starts: `1` keeps a Service that `lan-access` or `public-demo` would
/// have listen on every interface on 127.0.0.1 alone. A test that starts such a Service from a copy of the binary in
/// a throw-away folder would otherwise be asked about by the firewall of Windows each time (a program it has not seen
/// listening on all interfaces), and a test is only ever reached from the machine it runs on. It narrows what the
/// Service listens on and opens nothing; the peer filter of `lan-access` and the table of a public demo are
/// as they are. A handed-out build does not read it.
pub const TEST_LOOPBACK_ONLY: &str = "QRP_TEST_LOOPBACK_ONLY";

/// Whether [`TEST_LOOPBACK_ONLY`] (its value) applies: the value `1`, in a build that is not handed out.
fn test_loopback_only(value: Option<&str>, handed_out: bool) -> bool {
    !handed_out && value == Some("1")
}

/// The address the Service listens on: every interface when it is opened to the LAN or is a public demo
/// (`wide`), 127.0.0.1 otherwise or where a test keeps it there.
fn bind_address(wide: bool, loopback_only: bool) -> Ipv4Addr {
    if wide && !loopback_only {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    }
}

fn serve(home: &Home, port: &str) -> Result<()> {
    let port: u16 = port
        .parse()
        .map_err(|_| Error::Op(format!("invalid port {port}")))?;
    let lock = home.service_lock()?;
    // `service_running` probes by taking the lock for a moment (the `start` that spawned us polls
    // it), so a failed attempt is retried briefly; another Service holds it for good.
    let deadline = Instant::now() + LOCK_RETRY;
    while lock.try_lock().is_err() {
        if Instant::now() >= deadline {
            return Err(Error::Op("another Service holds run/service.lock".into()));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let exe = std::env::current_exe().context(|| "locate the running binary".into())?;
    let build_id_path = exe.with_file_name(BUILD_ID);
    let build_id = fs::read_to_string(&build_id_path)
        .context(|| format!("read {}", build_id_path.display()))?
        .trim()
        .to_owned();
    // The ledger of approximations and conventions is compiled in; a build whose document
    // does not follow its format does not start.
    crate::rules::check().map_err(Error::Op)?;
    let providers = Arc::new(Providers::from_env().map_err(Error::Op)?);
    let notifier = Arc::new(crate::notify::Notifier::from_env().map_err(Error::Op)?);
    crate::updates::init().map_err(Error::Op)?;
    let public = public_origin(home)?;
    let lan = lan_access(home, port)?;
    let remote = remote_entry(home, port)?;
    let remote_token = match &remote {
        Some(remote) => remote_token(home, remote)?,
        None => None,
    };
    let follow = fx_follow(home)?;
    let public_demo = public_demo(home)?;
    let demo_on = public_demo.is_some();
    let crypto_follow = followed(&crate::fx_follow::CRYPTO, home.crypto_follow_file())?;
    let data_follow = provider_data_follow(home)?;
    // With `lan-access` the Service listens on every interface and drops a peer outside the
    // networks before it reads a byte; loopback is always served. A public demo listens on
    // every interface and serves every peer, by the table of public_demo.rs.
    let wide = lan.is_some() || demo_on;
    let loopback_only = test_loopback_only(
        std::env::var(TEST_LOOPBACK_ONLY).ok().as_deref(),
        crate::shut::HANDED_OUT,
    );
    let bind_address = bind_address(wide, loopback_only);
    // Said in the log where a test kept a Service that is to listen wide on loopback.
    let kept = if wide && loopback_only {
        format!(" [{TEST_LOOPBACK_ONLY}: listening on loopback only]")
    } else {
        String::new()
    };
    let listener = TcpListener::bind((bind_address, port))
        .context(|| format!("bind {bind_address}:{port}"))?;
    // The remote entry's listener is bound here too, so a port in use stops the start.
    let remote_listener = match &remote {
        Some(remote) => Some(
            TcpListener::bind((Ipv4Addr::LOCALHOST, remote.port))
                .context(|| format!("bind 127.0.0.1:{} (remote-entry)", remote.port))?,
        ),
        None => None,
    };
    // A task still `RUNNING` was left by a Service that died without `stop`.
    let data_root = home.data_root();
    // The secrets written plain by an earlier build are wrapped with this machine's key.
    let wrapped = crate::secret_file::wrap_plain(&data_root);
    if wrapped > 0 {
        eprintln!("qrp service: wrapped {wrapped} plain secret file(s) with this machine's key");
    }
    // Preview areas do not survive a restart (strategy.md §3.3).
    strategies::clear_areas(&data_root);
    // Before anything opens a Data Plane: the places under the data root that are a Data Plane
    // of their own (places.rs), of an earlier format.
    crate::places::bring_all_up(&data_root);
    crate::demo::remove_unused(&data_root);
    crate::fx_synthetic::remove_unused(&data_root);
    if demo_on {
        // The demo shows the made-up pair, and no real data is fetched. The invented stock demo
        // (`demo/` of the dist) is placed beside it with its stocks only (no invented rates of
        // its own: the two currency demos are not shown at once, api.rs). The Features a dist
        // carries are saved as the desktop app does on a new machine; the table of
        // public_demo.rs lets a visitor read them, and no write.
        let dist = exe.parent().map(Path::to_owned).unwrap_or_default();
        if crate::demo::active(&data_root) && !crate::demo::stocks_only(&data_root.join("demo")) {
            return Err(Error::Op(
                "public-demo and the install's synthetic demo (demo/) are not used together".into(),
            ));
        }
        // A home that kept its demo (a restart that did not make the home again) has the stocks
        // already: they are not placed over themselves. The Features are placed on every start
        // (those a stopped start left unsaved are saved; saved ones are left alone).
        if !crate::demo::active(&data_root) && crate::demo::install_stocks_only(&dist, &data_root)?
        {
            eprintln!("qrp service: public demo reads the stocks of the dist's demo/");
        }
        let saved = crate::features::place_samples(&data_root, &dist);
        if saved > 0 {
            eprintln!("qrp service: public demo saved {saved} sample feature(s)");
        }
        crate::fx_synthetic::turn_on(&data_root)
            .context(|| "turn the made-up currency pair on for the public demo".into())?;
    }
    strategies::clear_live_areas(&data_root);
    let lost = Queue::new(&data_root).fail_running(WORKER_LOST)?;
    if lost > 0 {
        eprintln!("qrp service: {lost} task(s) left RUNNING are FAILED (WORKER_LOST)");
    }
    // The compute work (Previews, sweeps, the derived store's daily build, today's
    // judgement) runs by priority within the parallel limit (runtime.md §3).
    let previews = Arc::new(Previews::new(Scheduler::for_host()));
    eprintln!("qrp service: parallel limit {}", previews.scheduler.limit());
    memory_limit(home)?;
    // Whether the large cache is off (`start` sets the variable; the allocator read it at
    // startup, and nothing tells whether this macOS honours it).
    #[cfg(target_os = "macos")]
    eprintln!(
        "qrp service: {LARGE_CACHE}={}",
        std::env::var(LARGE_CACHE).unwrap_or_else(|_| "(unset)".into())
    );
    // A public demo fetches nothing, checks no update and builds no derived store: there is
    // no real data in it, and what it may call is its table's (public_demo.rs).
    if !demo_on {
        worker::spawn(data_root.clone(), Arc::clone(&providers));
        daily::spawn(data_root.clone(), Arc::clone(&providers));
        crate::updates::spawn(data_root.clone());
        compute::spawn(
            data_root.clone(),
            Arc::clone(&previews),
            build_id.clone(),
            Arc::clone(&notifier),
        );
    }
    if let Some(authority) = &public {
        eprintln!("qrp service also answers https://{authority} (public-origin)");
    }
    let follow_settings = crate::fx_follow::Settings::new(home.fx_follow_file(), follow.clone());
    let crypto_follow_settings = crate::fx_follow::Settings::of(
        &crate::fx_follow::CRYPTO,
        home.crypto_follow_file(),
        crypto_follow.clone(),
    );
    let app = Arc::new(
        App::new(
            build_id.clone(),
            data_root,
            api::web_dir(&exe),
            providers,
            public,
            lan.clone(),
            previews,
            port,
            notifier,
        )
        .with_remote(remote.clone())
        .with_shut(crate::shut::Shut::of_this_build_at(
            &home.open_features_file(),
        ))
        .with_public_demo(public_demo)
        .with_remote_token(remote_token.clone())
        .with_follow(Arc::clone(&follow_settings))
        .with_crypto_follow(Arc::clone(&crypto_follow_settings)),
    );
    if let Some(follow) = &follow {
        eprintln!(
            "qrp service: following the currency bars: {}",
            follow.describe()
        );
    }
    crate::fx_follow::spawn(follow_settings, Arc::clone(&app), home.data_root());
    if let Some(follow) = &crypto_follow {
        eprintln!(
            "qrp service: following the crypto bars: {}",
            follow.describe()
        );
    }
    crate::fx_follow::spawn(crypto_follow_settings, Arc::clone(&app), home.data_root());
    if let Some(follow) = &data_follow {
        eprintln!(
            "qrp service: taking in the provider series once a day: {}",
            follow.describe()
        );
    }
    crate::provider_data_follow::start(data_follow, Arc::clone(&app));
    // When this Service started: a signal decided before it is taken only when the broker's fills can tell whether it was sent.
    crate::fx_orders::behind::started_now();
    // The steps of the orders pressed for by hand that wait (a stop after its fill): looked at
    // each second while a plan is not through, and not at all otherwise.
    {
        let app = Arc::clone(&app);
        let spawned = std::thread::Builder::new()
            .name("fx-orders".into())
            .spawn(move || {
                let mut panics = 0;
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    looked("fx-orders", &mut panics, || app.look_at_fx_orders());
                }
            });
        if let Err(error) = spawned {
            eprintln!("qrp service: fx-orders not started: {error}");
        }
    }
    // The orders sent for the signals of marked bindings: a call written down is looked at
    // at once, and what is open (a limit resting, a position held) each second. The first
    // look after the start takes up what was left open when the Service stopped.
    {
        let app = Arc::clone(&app);
        let spawned = std::thread::Builder::new()
            .name("fx-auto".into())
            .spawn(move || {
                let mut panics = 0;
                loop {
                    crate::fx_orders::auto::wait(std::time::Duration::from_secs(1));
                    looked("fx-auto", &mut panics, || app.look_at_fx_auto());
                }
            });
        if let Err(error) = spawned {
            eprintln!("qrp service: fx-auto not started: {error}");
        }
    }
    home.write_pid_file(ServiceInfo {
        pid: std::process::id(),
        port,
    })?;
    match &lan {
        Some(lan) => eprintln!(
            "qrp service {build_id} listening on {bind_address}:{port} (LAN: {}; view, try, save and delete){kept}",
            lan.describe()
        ),
        None if demo_on => eprintln!(
            "qrp service {build_id} listening on {bind_address}:{port} (public demo: only the calls of its table){kept}"
        ),
        None => eprintln!("qrp service {build_id} listening on 127.0.0.1:{port}"),
    }
    if let (Some(remote), Some(remote_listener)) = (&remote, remote_listener) {
        eprintln!(
            "qrp service also listens on 127.0.0.1:{} for {} (remote-entry; {})",
            remote.port,
            remote.origin(),
            if remote_token.is_some() {
                "every call needs the remote-token"
            } else {
                "no token"
            }
        );
        let app = Arc::clone(&app);
        let log = home.remote_log_file();
        std::thread::Builder::new()
            .name("remote-entry".into())
            .spawn(move || serve_remote(&remote_listener, &app, &log))
            .context(|| "spawn the remote entry".into())?;
    }
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        if let Some(lan) = &lan {
            // A peer outside the networks is closed without a word (and without a thread).
            let allowed = stream
                .peer_addr()
                .is_ok_and(|peer| peer.ip().is_loopback() || lan.allows_peer(peer.ip()));
            if !allowed {
                continue;
            }
        }
        let app = Arc::clone(&app);
        // `std::thread::spawn` panics when no thread can be made (many connections at once),
        // which would end the Service; the connection is dropped instead.
        let spawned = std::thread::Builder::new().spawn(move || {
            let response = match http::read_request(&mut stream) {
                Ok(request) => {
                    // A job of this request that waited for its turn asks whether the peer is still there.
                    let _peer = http::watch_peer(&stream);
                    app.handle(&request)
                }
                Err(response) => response,
            };
            if let Err(error) = http::write_response(&mut stream, response) {
                eprintln!("qrp service: respond: {error}");
            }
        });
        if let Err(error) = spawned {
            eprintln!("qrp service: no thread for a connection: {error}");
        }
    }
    // `lock` is held until the process exits; SIGTERM ends the process and releases it.
    drop(lock);
    Ok(())
}

/// One look of a loop that watches over orders. A look that panics does not end the loop
/// (the steps that wait and the positions held would never be looked at again while the
/// Service still answers): it is written to the log, the first time and then every hundredth,
/// and the next look goes on from the ledger, as after a restart. Whether the look panicked.
fn looked(name: &str, panics: &mut u64, look: impl FnOnce()) -> bool {
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(look)).is_err();
    if panicked {
        *panics += 1;
        if *panics % 100 == 1 {
            eprintln!(
                "qrp service: a look of {name} panicked ({panics} so far); the next look goes on"
            );
        }
    }
    panicked
}

/// The remote entry's accept loop: one thread per connection, as the screen's port, and one
/// line per request in `logs/remote.log` (time, method, path, status, milliseconds; never a
/// body or a header).
fn serve_remote(listener: &TcpListener, app: &Arc<App>, log: &Path) {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let app = Arc::clone(app);
        let log = log.to_owned();
        let spawned = std::thread::Builder::new().spawn(move || {
            let started = Instant::now();
            let (line, response) = match http::read_request(&mut stream) {
                Ok(request) => {
                    let response = app.handle_remote(&request);
                    (Some((request.method, request.path)), response)
                }
                Err(response) => (None, response),
            };
            let status = response.status;
            if let Err(error) = http::write_response(&mut stream, response) {
                eprintln!("qrp service: remote respond: {error}");
            }
            let (method, path) = line.unwrap_or_else(|| ("-".into(), "-".into()));
            append_remote_log(&log, &method, &path, status, started.elapsed());
        });
        if let Err(error) = spawned {
            eprintln!("qrp service: no thread for a remote connection: {error}");
        }
    }
}

/// Appends one line to `logs/remote.log`. The path is the request line's, without the query,
/// and control characters are replaced, so a request cannot forge a line.
fn append_remote_log(log: &Path, method: &str, path: &str, status: u16, took: Duration) {
    let clean = |text: &str| -> String {
        text.chars()
            .map(|c| if c.is_control() || c == ' ' { '_' } else { c })
            .take(200)
            .collect()
    };
    let line = format!(
        "{} {} {} {} {}ms\n",
        crate::clock::now_utc(),
        clean(method),
        clean(path),
        status,
        took.as_millis()
    );
    let written = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .and_then(|mut file| file.write_all(line.as_bytes()));
    if let Err(error) = written {
        eprintln!("qrp service: write {}: {error}", log.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A look that panics is counted and the loop's next look still runs.
    #[test]
    fn a_service_ended_at_its_start_says_so_after_its_last_line() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("service.log");
        std::fs::write(&log, "qrp service x listening on 127.0.0.1:1\n").unwrap();
        note_ended_at_start(&log);
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.starts_with("qrp service x listening"));
        assert!(text.ends_with("did not answer /api/alive within 10s of its start\n"));
    }

    #[test]
    fn the_daily_intake_of_the_series_is_off_without_its_file_and_a_typo_stops_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().to_owned());
        home.create_layout().unwrap();
        // No file: nothing is read, nothing runs (in a handed-out build too).
        let none = provider_data_follow(&home).unwrap();
        assert!(none.is_none() && !crate::provider_data_follow::runs(&none));
        fs::write(home.provider_data_follow_file(), "my-series alt.d1\n").unwrap();
        let on = provider_data_follow(&home).unwrap();
        assert!(crate::provider_data_follow::runs(&on));
        fs::write(home.provider_data_follow_file(), "my-series\n").unwrap();
        let wrong = provider_data_follow(&home).err().unwrap().to_string();
        assert!(
            wrong.contains("provider-data-follow") && wrong.contains("line 1"),
            "{wrong}"
        );
    }

    /// `public-demo` makes a public demo, and does not start beside a file that opens the
    /// Service another way.
    #[test]
    fn a_public_demo_is_not_opened_another_way_too() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().to_owned());
        home.create_layout().unwrap();
        assert!(public_demo(&home).unwrap().is_none());
        fs::write(home.public_demo_file(), "# anyone\n").unwrap();
        assert!(public_demo(&home).unwrap().is_some());
        for other in [
            home.public_origin_file(),
            home.lan_access_file(),
            home.remote_entry_file(),
            home.fx_follow_file(),
            home.provider_data_follow_file(),
        ] {
            fs::write(&other, "x\n").unwrap();
            let refused = public_demo(&home).err().unwrap().to_string();
            assert!(refused.contains("not used together"), "{refused}");
            fs::remove_file(&other).unwrap();
        }
        fs::write(home.public_demo_file(), "on\n").unwrap();
        assert!(public_demo(&home).is_err());
    }

    /// What the Service listens on, decided without listening: every interface for the LAN and a public demo,
    /// loopback otherwise, and loopback where a test (not a handed-out build) asks for it.
    #[test]
    fn the_address_is_every_interface_for_the_lan_and_a_public_demo_and_loopback_where_a_test_asks()
    {
        assert_eq!(bind_address(true, false), Ipv4Addr::UNSPECIFIED);
        assert_eq!(bind_address(false, false), Ipv4Addr::LOCALHOST);
        assert_eq!(bind_address(true, true), Ipv4Addr::LOCALHOST);
        assert_eq!(bind_address(false, true), Ipv4Addr::LOCALHOST);
        assert!(test_loopback_only(Some("1"), false));
        for other in [None, Some(""), Some("0"), Some("yes"), Some("true")] {
            assert!(!test_loopback_only(other, false), "{other:?}");
        }
        // A handed-out build listens as its files say, whatever the environment says.
        assert!(!test_loopback_only(Some("1"), true));
    }

    #[test]
    fn a_look_that_panics_does_not_end_its_loop() {
        let mut panics = 0;
        let mut looks = 0;
        for n in 0..3 {
            let panicked = looked("test", &mut panics, || {
                looks += 1;
                assert!(n != 1, "the second look panics");
            });
            assert_eq!(panicked, n == 1);
        }
        assert_eq!((looks, panics), (3, 1));
    }

    /// Between taking the lock and writing its pid file, a starting Service is "not yet
    /// started", not a failure of `start` (which read the missing pid file and failed with
    /// "read run/service.pid: No such file" when another Service answered on the port).
    #[test]
    fn a_held_lock_without_a_pid_file_is_not_yet_started() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().to_owned());
        home.create_layout().unwrap();
        let lock = home.service_lock().unwrap();
        lock.try_lock().unwrap();
        assert!(home.running_service().is_err());
        assert!(started(&home, 42).is_none());

        home.write_pid_file(ServiceInfo { pid: 7, port: 1 })
            .unwrap();
        assert!(started(&home, 42).is_none(), "another pid");
        assert_eq!(started(&home, 7).map(|i| i.port), Some(1));
    }

    /// 旧Issue 2176 (Windows only; not run on the machine that wrote it): an inheritable handle
    /// that is none of the standard streams, which a nested shell leaves in `start`, is not
    /// inheritable once `detach` has run, so the Service does not hold it.
    #[cfg(windows)]
    #[test]
    fn detach_takes_the_inheritance_from_every_handle_not_only_the_streams() {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{
            GetHandleInformation, HANDLE_FLAG_INHERIT, SetHandleInformation,
        };
        let leaked = File::open("NUL").unwrap();
        let handle = leaked.as_raw_handle();
        let flags = || {
            let mut flags = 0;
            // SAFETY: the handle of a file held open here.
            let read = unsafe { GetHandleInformation(handle.cast(), &mut flags) };
            assert_ne!(read, 0);
            flags & HANDLE_FLAG_INHERIT
        };
        // SAFETY: the same handle.
        let set = unsafe {
            SetHandleInformation(handle.cast(), HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT)
        };
        assert_ne!(set, 0);
        assert_ne!(flags(), 0, "made inheritable, as a nested shell leaves it");
        detach(&mut Command::new("unused"));
        assert_eq!(flags(), 0, "not inheritable after detach");
    }
}
