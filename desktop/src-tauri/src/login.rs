//! The start at login (runtime.md 1.5): what the tray's check writes to the Run key on Windows.
//!
//! Windows reads the Run value as a command line. `tauri-plugin-autostart` (through `auto-launch`) writes
//! the path of the program as it is, so an install path with a space ("...\Quants Dig Studio\...") is not
//! one name in the value, and the first part up to a space can be taken as the program (旧番号 1632). On Windows
//! the entry is therefore written here, with the path in quotes: `"<path>" --hidden`. Removing the entry and
//! reading whether it is there go by the name of the entry only, so the plugin still does them.

use std::path::Path;

use tauri::AppHandle;
use tauri_plugin_autostart::ManagerExt;

/// The key of the start at login entries (of the current user).
#[cfg(windows)]
const RUN_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";

/// The path of the program as the Run value carries it: in quotes, once.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn run_path(exe: &Path) -> String {
    let text = exe.display().to_string();
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        text
    } else {
        format!("\"{text}\"")
    }
}

/// What the entry of the start at login says now, as to THIS program.
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum Entry {
    /// There is no entry.
    None,
    /// It points at this program, the path without quotes: what an earlier version wrote (旧番号 1632).
    UnquotedHere,
    /// It points at this program, the path in quotes: what this version writes.
    QuotedHere,
    /// It is something else: another program (a copy or a build of the developer started once, an install that
    /// moved), or arguments that are not the app's own. It is not this app's to change.
    Elsewhere,
}

/// Reads a Run value: the whole value is compared (not the beginning of it), the paths without regard to
/// case (as Windows does), so that only an entry that this program's own earlier version wrote is taken.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn classify(stored: Option<&str>, exe: &Path, args: &[&str]) -> Entry {
    let Some(stored) = stored else {
        return Entry::None;
    };
    let same = |value: String| stored.trim().to_lowercase() == value.to_lowercase();
    let tail: String = args.iter().map(|arg| format!(" {arg}")).collect();
    if same(format!("{}{tail}", exe.display())) {
        Entry::UnquotedHere
    } else if same(format!("{}{tail}", run_path(exe))) {
        Entry::QuotedHere
    } else {
        Entry::Elsewhere
    }
}

/// The value of the entry in the current user's Run key.
#[cfg(windows)]
fn stored_value(name: &str) -> Option<String> {
    windows_registry::CURRENT_USER
        .open(RUN_KEY)
        .and_then(|key| key.get_string(name))
        .ok()
}

/// Registers the start at login (what the tray's check does when it is checked: the person chose this
/// program, so the entry is written for it whatever it was).
pub(crate) fn enable(app: &AppHandle) -> Result<(), String> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut builder = auto_launch::AutoLaunchBuilder::new();
        builder
            .set_app_name(&app.package_info().name)
            .set_app_path(&run_path(&exe))
            .set_args(&[crate::HIDDEN]);
        builder
            .build()
            .map_err(|e| e.to_string())?
            .enable()
            .map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        app.autolaunch().enable().map_err(|e| e.to_string())
    }
}

/// An entry that an earlier version wrote for THIS program, without the quotes, is written again with them,
/// at the start of the app while the start at login is on (no need to check it again in the tray). An entry that
/// is something else (a copy, a build of the developer, an install that moved: the person checks it again in
/// the tray) is left as it is. The line to put in the app's log.
pub(crate) fn refresh(app: &AppHandle) -> Option<String> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().ok()?;
        let stored = stored_value(&app.package_info().name);
        match classify(stored.as_deref(), &exe, &[crate::HIDDEN]) {
            Entry::UnquotedHere if app.autolaunch().is_enabled().unwrap_or(false) => {
                return Some(match enable(app) {
                    Ok(()) => "start at login: the entry of this program was written again, with the path in quotes"
                        .to_owned(),
                    Err(error) => {
                        format!("start at login: the entry could not be written again: {error}")
                    }
                });
            }
            Entry::Elsewhere => {
                return Some(
                    "start at login: the entry is not of this program: left as it is".to_owned(),
                );
            }
            _ => {}
        }
    }
    let _ = app;
    None
}

#[cfg(test)]
mod tests {
    use super::{Entry, classify, run_path};
    use std::path::Path;

    const EXE: &str = r"C:\Users\someone\AppData\Local\Quants Dig Studio\quantsdig-desktop.exe";
    const HIDDEN: &[&str] = &["--hidden"];

    #[test]
    fn a_path_with_a_space_is_one_quoted_name() {
        let exe = Path::new(EXE);
        let quoted = run_path(exe);
        assert_eq!(
            quoted,
            r#""C:\Users\someone\AppData\Local\Quants Dig Studio\quantsdig-desktop.exe""#
        );
        // The value `auto-launch` writes is the path, a space and the arguments: the program ends at the
        // closing quote, so a space in the path is not where the program name ends.
        let value = format!("{quoted} --hidden");
        assert!(value.starts_with('"'));
        let end = value[1..].find('"').unwrap() + 1;
        assert_eq!(&value[1..end], exe.display().to_string());
        assert_eq!(&value[end + 1..], " --hidden");
    }

    #[test]
    fn a_path_is_quoted_once() {
        let once = run_path(Path::new(r"C:\a b\x.exe"));
        assert_eq!(once, r#""C:\a b\x.exe""#);
        assert_eq!(run_path(Path::new(&once)), once);
    }

    #[test]
    fn a_path_without_a_space_is_quoted_too() {
        assert_eq!(run_path(Path::new(r"C:\qrp\x.exe")), r#""C:\qrp\x.exe""#);
    }

    #[test]
    fn an_unquoted_entry_of_this_program_is_the_one_to_write_again() {
        let exe = Path::new(EXE);
        let old = format!("{EXE} --hidden");
        assert_eq!(classify(Some(&old), exe, HIDDEN), Entry::UnquotedHere);
        // The case of the letters in the path does not matter to Windows.
        assert_eq!(
            classify(Some(&old.to_uppercase()), exe, HIDDEN),
            Entry::UnquotedHere
        );
    }

    #[test]
    fn a_quoted_entry_of_this_program_is_left_alone() {
        let exe = Path::new(EXE);
        let quoted = format!("\"{EXE}\" --hidden");
        assert_eq!(classify(Some(&quoted), exe, HIDDEN), Entry::QuotedHere);
    }

    #[test]
    fn an_entry_of_another_place_is_not_this_programs_to_change() {
        let exe = Path::new(EXE);
        // The real install, while a copy or a build of the developer runs; or the one that moved.
        let elsewhere = r"C:\Program Files\Quants Dig Studio\quantsdig-desktop.exe --hidden";
        assert_eq!(classify(Some(elsewhere), exe, HIDDEN), Entry::Elsewhere);
        let quoted_elsewhere =
            r#""C:\Program Files\Quants Dig Studio\quantsdig-desktop.exe" --hidden"#;
        assert_eq!(
            classify(Some(quoted_elsewhere), exe, HIDDEN),
            Entry::Elsewhere
        );
        // A path that only begins like this one (the whole value is compared, not its beginning).
        let longer = format!("{EXE}.old --hidden");
        assert_eq!(classify(Some(&longer), exe, HIDDEN), Entry::Elsewhere);
        // The same program with other arguments is not the app's own entry.
        let other_args = format!("{EXE} --other");
        assert_eq!(classify(Some(&other_args), exe, HIDDEN), Entry::Elsewhere);
    }

    #[test]
    fn no_entry_is_nothing_to_write() {
        assert_eq!(classify(None, Path::new(EXE), HIDDEN), Entry::None);
    }
}
