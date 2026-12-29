//! `qrp`: the command's name before it became `quantsdig` (docs/spec/runtime.md §0). It runs
//! the `quantsdig` beside it with the same arguments, input and output, and ends as it ends,
//! so that what was set up with the old name goes on working: an AI's MCP settings, the
//! agent that starts the Service at login, an `update` run by an older build. It says
//! nothing itself (its output may be an MCP stream).

use std::process::Command;

const COMMAND: &str = if cfg!(windows) {
    "quantsdig.exe"
} else {
    "quantsdig"
};

fn main() {
    let beside = match std::env::current_exe() {
        Ok(me) => me.with_file_name(COMMAND),
        Err(error) => {
            eprintln!("qrp: cannot locate itself: {error}");
            std::process::exit(127);
        }
    };
    let mut command = Command::new(&beside);
    command.args(std::env::args_os().skip(1));
    std::process::exit(run(command, &beside));
}

/// Unix: becomes the command (the same process, so signals and the pid are its own).
#[cfg(unix)]
fn run(mut command: Command, beside: &std::path::Path) -> i32 {
    use std::os::unix::process::CommandExt;
    let error = command.exec();
    eprintln!("qrp: cannot run {}: {error}", beside.display());
    127
}

/// Elsewhere: runs it and waits.
#[cfg(not(unix))]
fn run(mut command: Command, beside: &std::path::Path) -> i32 {
    match command.status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            eprintln!("qrp: cannot run {}: {error}", beside.display());
            127
        }
    }
}
