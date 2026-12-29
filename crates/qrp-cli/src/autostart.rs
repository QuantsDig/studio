//! `quantsdig autostart on|off|status`: the Service starts when the user logs in to the Mac
//! (docs/spec/runtime.md §1.8). Maintenance, not an operation and not an MCP tool.
//!
//! A LaunchAgent (`~/Library/LaunchAgents/<label>.plist`) runs `quantsdig start` of the build that is
//! `current` at that moment, with the home and the port as they were when `on` ran. The job
//! only starts the Service and ends (the Service is its own session), so launchd does not
//! supervise it: `quantsdig stop` stops the Service and it stays stopped until the next login.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Context, Error, Result};
use crate::home::{HOME_VARS, Home, PORT_VARS, shell_exec};

/// The usage line of the arguments that follow `autostart`.
pub const USAGE: &str = "usage: quantsdig autostart <on | off | status>";

const LABEL_PREFIX: &str = "com.quantsdig.service.";
/// The prefix before the rename (2026-11-30): an agent of it is replaced by `on`, removed by
/// `off` and reported by `status`.
const OLD_LABEL_PREFIX: &str = "com.qrp.service.";

/// The launchd label of the home: one per home, so that the second QRP (another home and port)
/// has its own agent.
fn label(home: &Path) -> String {
    label_with(LABEL_PREFIX, home)
}

fn label_with(prefix: &str, home: &Path) -> String {
    let name: String = home
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    format!("{prefix}{}", name.trim_matches('-'))
}

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// The agent's property list. The command reads `current` when it runs, so an `update` or a
/// `rollback` needs no change to the agent.
fn plist(label: &str, home: &Path, port: u16, log: &Path) -> String {
    let (label, home, log) = (
        escape(label),
        escape(&home.to_string_lossy()),
        escape(&log.to_string_lossy()),
    );
    let command = escape(&shell_exec("start"));
    let (home_var, port_var) = (HOME_VARS.0, PORT_VARS.0);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{label}</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/sh</string>
    <string>-c</string>
    <string>{command}</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>{home_var}</key>
    <string>{home}</string>
    <key>{port_var}</key>
    <string>{port}</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>AbandonProcessGroup</key>
  <true/>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#
    )
}

fn agents_dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| Error::Op("HOME is not set".into()))?;
    Ok(PathBuf::from(home).join("Library").join("LaunchAgents"))
}

fn plist_path(home: &Home) -> Result<PathBuf> {
    Ok(agents_dir()?.join(format!("{}.plist", label(home.root()))))
}

/// The agent of the label before the rename, for the same home.
fn old_agent(home: &Home) -> Result<(String, PathBuf)> {
    let label = label_with(OLD_LABEL_PREFIX, home.root());
    let path = agents_dir()?.join(format!("{label}.plist"));
    Ok((label, path))
}

/// Unloads and removes the agent of the old label. Whether there was one.
fn remove_old_agent(home: &Home, domain: &str) -> Result<bool> {
    let (label, path) = old_agent(home)?;
    let _ = launchctl(&["bootout", &format!("{domain}/{label}")]);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::Io(format!("remove {}", path.display()), error)),
    }
}

fn log_path(home: &Home) -> PathBuf {
    home.root().join("logs").join("autostart.log")
}

/// The launchd domain of the logged-in user (`gui/<uid>`).
fn domain() -> Result<String> {
    let output = Command::new("id")
        .arg("-u")
        .output()
        .context(|| "run id -u".to_owned())?;
    let uid = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() || uid.is_empty() {
        return Err(Error::Op("could not read the user id (id -u)".into()));
    }
    Ok(format!("gui/{uid}"))
}

fn launchctl(args: &[&str]) -> Result<std::process::Output> {
    Command::new("launchctl")
        .args(args)
        .output()
        .context(|| format!("run launchctl {}", args.join(" ")))
}

/// Whether launchd has the agent loaded.
fn loaded(domain: &str, label: &str) -> Result<bool> {
    Ok(launchctl(&["print", &format!("{domain}/{label}")])?
        .status
        .success())
}

/// Runs `quantsdig autostart <mode>`.
pub fn run(args: &[&str], home: &Home, out: &mut dyn Write) -> Result<()> {
    if !cfg!(target_os = "macos") {
        return Err(Error::Op("autostart is available on macOS only".into()));
    }
    match args {
        ["on"] => on(home, out),
        ["off"] => off(home, out),
        ["status"] => status(home, out),
        _ => Err(Error::Op(USAGE.into())),
    }
}

fn on(home: &Home, out: &mut dyn Write) -> Result<()> {
    let build = home.current()?;
    let port = crate::service_port()?;
    let (label, path, domain) = (label(home.root()), plist_path(home)?, domain()?);
    let dir = path.parent().expect("a plist path has a directory");
    std::fs::create_dir_all(dir).context(|| format!("create {}", dir.display()))?;
    std::fs::write(&path, plist(&label, home.root(), port, &log_path(home)))
        .context(|| format!("write {}", path.display()))?;
    // Loading again replaces a loaded agent, so `on` can be run again (for another port).
    let _ = launchctl(&["bootout", &format!("{domain}/{label}")]);
    // One agent for a home: the one of the old label goes, so that login does not start twice.
    let replaced = remove_old_agent(home, &domain)?;
    let path_text = path.to_string_lossy();
    let loaded = launchctl(&["bootstrap", &domain, &path_text])?;
    if !loaded.status.success() {
        return Err(Error::Op(format!(
            "launchctl bootstrap failed ({}): {}",
            loaded.status,
            String::from_utf8_lossy(&loaded.stderr).trim()
        )));
    }
    writeln!(
        out,
        "autostart on: {} (build {build}, port {port})",
        path.display()
    )
    .context(|| "write the output".to_owned())?;
    if replaced {
        writeln!(
            out,
            "replaced the agent of the old name ({OLD_LABEL_PREFIX}…)"
        )
        .context(|| "write the output".to_owned())?;
    }
    writeln!(
        out,
        "launchd ran `quantsdig start` now (check with `quantsdig status`) and runs it at each login; `quantsdig stop` stops the Service until the next login, `quantsdig autostart off` removes the agent"
    )
    .context(|| "write the output".to_owned())
}

fn off(home: &Home, out: &mut dyn Write) -> Result<()> {
    let (label, path, domain) = (label(home.root()), plist_path(home)?, domain()?);
    let _ = launchctl(&["bootout", &format!("{domain}/{label}")]);
    let removed = match std::fs::remove_file(&path) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(Error::Io(format!("remove {}", path.display()), error)),
    };
    let removed = remove_old_agent(home, &domain)? || removed;
    let line = if removed {
        format!(
            "autostart off: removed {} (the running Service is left as it is; `quantsdig stop` stops it)",
            path.display()
        )
    } else {
        "autostart is off".to_owned()
    };
    writeln!(out, "{line}").context(|| "write the output".to_owned())
}

fn status(home: &Home, out: &mut dyn Write) -> Result<()> {
    let (mut label, mut path) = (label(home.root()), plist_path(home)?);
    // An agent set up before the rename still starts the Service (through `qrp`).
    if !path.exists() {
        let old = old_agent(home)?;
        if old.1.exists() {
            (label, path) = old;
        }
    }
    let line = if !path.exists() {
        format!("autostart: off ({label})")
    } else if loaded(&domain()?, &label)? {
        format!(
            "autostart: on ({}); it runs `quantsdig start` at each login",
            path.display()
        )
    } else {
        format!(
            "autostart: off ({} exists but launchd has not loaded it; run `quantsdig autostart on`)",
            path.display()
        )
    };
    writeln!(out, "{line}").context(|| "write the output".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_label_is_one_per_home() {
        assert_eq!(
            label(Path::new("/Users/alice/.qrp-rs")),
            "com.quantsdig.service.Users-alice--qrp-rs"
        );
        assert_ne!(
            label(Path::new("/Users/alice/.qrp-rs")),
            label(Path::new("/Users/alice/.qrp-second"))
        );
    }

    /// The agent's command, run by a real shell against made-up releases: a release of the
    /// new name is started as it is; one made before the rename (after a `rollback`) gets
    /// the home and the port under the names it reads.
    #[cfg(unix)]
    #[test]
    fn the_command_starts_a_release_of_either_name() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let release = |id: &str, binary: &str| {
            let release = home.join("releases").join(id);
            std::fs::create_dir_all(&release).unwrap();
            let path = release.join(binary);
            let script = format!(
                "#!/bin/sh\necho \"{binary} $* new=${{QUANTSDIG_HOME:-}} old=${{QRP_HOME:-}} port=${{QRP_PORT:-none}}\"\n"
            );
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        release("new", "quantsdig");
        release("new", "qrp");
        release("old", "qrp");
        let run = |current: &str, port: Option<&str>| {
            std::fs::write(home.join("current"), format!("{current}\n")).unwrap();
            let mut command = Command::new("/bin/sh");
            command
                .args(["-c", &shell_exec("start")])
                .env_remove("QRP_HOME")
                .env_remove("QRP_PORT")
                .env_remove("QUANTSDIG_PORT")
                .env("QUANTSDIG_HOME", home);
            if let Some(port) = port {
                command.env("QUANTSDIG_PORT", port);
            }
            String::from_utf8(command.output().unwrap().stdout).unwrap()
        };
        let at = home.display();
        assert_eq!(
            run("new", Some("8111")),
            format!("quantsdig start new={at} old= port=none\n")
        );
        assert_eq!(
            run("old", Some("8111")),
            format!("qrp start new={at} old={at} port=8111\n")
        );
        assert_eq!(
            run("old", None),
            format!("qrp start new={at} old={at} port=none\n")
        );
    }

    #[test]
    fn the_plist_starts_the_current_build_with_the_home_and_port() {
        let text = plist(
            "com.quantsdig.service.x",
            Path::new("/Users/a&b/.qrp-rs"),
            8111,
            Path::new("/Users/a&b/.qrp-rs/logs/autostart.log"),
        );
        assert!(
            text.contains("<string>com.quantsdig.service.x</string>"),
            "{text}"
        );
        // The command reads `current` when it runs, and the home comes from the environment.
        assert!(
            text.contains(
                "d=&quot;$QUANTSDIG_HOME/releases/$(cat &quot;$QUANTSDIG_HOME/current&quot;)&quot;; if [ -x &quot;$d/quantsdig&quot; ]; then exec &quot;$d/quantsdig&quot; start; fi;"
            ),
            "{text}"
        );
        assert!(
            text.contains("<key>QUANTSDIG_HOME</key>\n    <string>/Users/a&amp;b/.qrp-rs</string>"),
            "{text}"
        );
        assert!(
            text.contains("<key>QUANTSDIG_PORT</key>\n    <string>8111</string>"),
            "{text}"
        );
        assert!(text.contains("<key>RunAtLoad</key>\n  <true/>"), "{text}");
        // The Service must outlive the job that started it.
        assert!(
            text.contains("<key>AbandonProcessGroup</key>\n  <true/>"),
            "{text}"
        );
        assert!(!text.contains("KeepAlive"), "{text}");
    }
}
