//! The Quants Dig Studio desktop app: a tray icon over the quantsdig Service (docs/spec/runtime.md §1.5). It
//! installs the bundled dist into its own home, starts the Service, opens its screen in the default
//! browser and stops it when the app ends. It has no window (2026-12-18): closing the browser leaves
//! the Service running (the daily fetch and the operations go on); "quit" in the tray's menu ends it.
//! One app runs per user: a second start opens the screen again. It has no AI of its own (the Service starts with the screen's AI
//! off): users connect their own AI client to `quantsdig mcp`.

// No console window behind the app in a release build on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod home;
mod login;
mod samples;
mod service;

use std::sync::{Arc, Mutex};

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_notification::NotificationExt;

use service::Qrp;

/// The argument of a start at login (the autostart entry carries it): no window is shown, the
/// app begins in the tray.
const HIDDEN: &str = "--hidden";

/// The argument that ends the app that is running (as "quit" in the tray's menu does), for a
/// script: `quantsdig-desktop.exe --quit`. With no app running it stops a Service left behind and ends.
const QUIT: &str = "--quit";

/// Where the Service's start is: the screen it serves opens in the browser once it runs.
enum Started {
    /// Starting; `open` once it runs (a start that is not at login, or an "open" pressed meanwhile).
    Starting {
        open: bool,
    },
    Running(String),
    Failed(String),
}

/// The app's state beside the tray: the Service's start, the app's log, the file whose presence says the notice of
/// the tray was shown once (in the app's own data, beside its log; not in the Service's home), and the page of why
/// the Service did not start.
struct Resident {
    state: Mutex<Started>,
    log: std::path::PathBuf,
    told: std::path::PathBuf,
    failed: std::path::PathBuf,
}

fn main() {
    let hidden = std::env::args().any(|arg| arg == HIDDEN);
    let quit = std::env::args().any(|arg| arg == QUIT);
    let app = tauri::Builder::default()
        // First of the plugins: a second start ends at once, and this one opens the screen in the
        // browser (a start at login while the app already runs opens nothing).
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if args.iter().any(|arg| arg == QUIT) {
                app.exit(0);
            } else if !args.iter().any(|arg| arg == HIDDEN) {
                show(app);
            }
        }))
        .plugin(tauri_plugin_autostart::Builder::new().arg(HIDDEN).build())
        .plugin(tauri_plugin_notification::init())
        .setup(move |app| {
            // No window of its own (user request 2026-12-18: take the web view out of tauri too): the app lives in the
            // tray, and the screen opens in the default browser. On macOS it keeps out of the Dock as well.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let data = app.path().app_local_data_dir()?;
            let log_path = data.join("app.log");
            // The home an app of an earlier name left is used where it is (home.rs); where it is is written in
            // the app's own data, for the uninstaller (windows/hooks.nsh).
            let found = home::home_in(&data);
            if let Err(error) = home::record(&data, &found) {
                log(
                    &log_path,
                    &format!("the place of the home was not written down: {error}"),
                );
            }
            // The screen says why the data are in a new place while the homes of earlier names cannot be chosen between: on the
            // start that found them, and on the later ones (the note of that start is in the data folder, home.rs).
            let undecided = if found.several.is_empty() {
                home::undecided(&data)
            } else {
                found.several.clone()
            };
            let qrp = Arc::new(Qrp {
                dist: app.path().resource_dir()?.join("dist"),
                home: found.home.clone(),
                version: app.package_info().version.to_string(),
                undecided: home::told_to_service(&undecided),
            });
            app.manage(Arc::clone(&qrp));
            if quit {
                // No app was running to tell: the exit below stops a Service left behind.
                app.handle().exit(0);
                return Ok(());
            }
            tell_several(app.handle(), &log_path, &found);
            let tray = tray(app.handle());
            if let Err(error) = &tray {
                log(&log_path, &format!("no tray icon: {error}"));
            }
            // A start at login that an earlier version wrote without quotes around the path (旧番号 1632) is written
            // again with them.
            if let Some(line) = login::refresh(app.handle()) {
                log(&log_path, &line);
            }
            app.manage(Resident {
                state: Mutex::new(Started::Starting {
                    open: !hidden || tray.is_err(),
                }),
                log: log_path.clone(),
                told: data.join("told-tray"),
                failed: data.join("failed.html"),
            });
            // A start by hand says it is starting: with no window, nothing else shows for the few seconds it takes.
            if !hidden {
                let _ = app
                    .notification()
                    .builder()
                    .title("Quants Dig Studio を起動しています")
                    .body("数秒で、ブラウザに画面が開きます。")
                    .show();
            }
            let handle = app.handle().clone();
            // The Service takes a few seconds: the screen opens once it answers (or the page of why it did not).
            std::thread::spawn(move || {
                let note = |text: String| log(&log_path, &text);
                let started = qrp.prepare().and_then(|()| qrp.start());
                let resident = handle.state::<Resident>();
                let asked = {
                    let mut state = resident.state.lock().unwrap_or_else(|e| e.into_inner());
                    let asked = matches!(*state, Started::Starting { open: true });
                    *state = match &started {
                        Ok(url) => Started::Running(url.clone()),
                        Err(error) => Started::Failed(error.clone()),
                    };
                    asked
                };
                match started {
                    Ok(url) => {
                        note(format!("started {url}"));
                        if asked {
                            show(&handle);
                        }
                        // The samples a distribution carries (none in this repository's app).
                        if let Some(port) = port_of(&url) {
                            for line in samples::load(&qrp.dist, &qrp.home, port) {
                                note(line);
                            }
                        }
                    }
                    Err(error) => {
                        note(format!("failed: {error}"));
                        // A start at login that failed says so, instead of staying unseen.
                        show(&handle);
                    }
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the app starts");
    app.run(|app, event| match event {
        // No window ever: nothing asks the app to end but "quit" (and --quit), which call exit with a code.
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        RunEvent::Exit => {
            if let Some(qrp) = app.try_state::<Arc<Qrp>>()
                && let Err(error) = qrp.stop()
            {
                eprintln!("quantsdig stop: {error}");
            }
        }
        _ => {}
    });
}

/// The tray icon: a left click or "画面を開く" opens the screen in the browser, "quit" ends the app (which stops the
/// Service), and the check registers or removes the start at login (off until the user checks it).
fn tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "画面を開く", true, None::<&str>)?;
    let at_login = CheckMenuItem::with_id(
        app,
        "autostart",
        "ログイン時に起動する",
        true,
        app.autolaunch().is_enabled().unwrap_or(false),
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "終了", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &at_login,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    let mut builder = TrayIconBuilder::with_id("quantsdig")
        .tooltip("Quants Dig Studio")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "open" => show(app),
            "autostart" => {
                // The click has already flipped the check: register what it says now, then
                // show what is registered (so a failure leaves the check telling the truth).
                let manager = app.autolaunch();
                let result = if at_login.is_checked().unwrap_or(false) {
                    login::enable(app)
                } else {
                    manager.disable().map_err(|error| error.to_string())
                };
                if let Err(error) = result {
                    eprintln!("autostart: {error}");
                }
                let _ = at_login.set_checked(manager.is_enabled().unwrap_or(false));
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// Opens the screen in the default browser: once the Service runs; while it starts, as soon as it does; when it
/// did not start, the page that says why (a file in the app's own data). The first time, a notice says the app
/// stays in the tray.
fn show(app: &AppHandle) {
    let Some(resident) = app.try_state::<Resident>() else {
        return;
    };
    let mut state = resident.state.lock().unwrap_or_else(|e| e.into_inner());
    match &mut *state {
        Started::Starting { open } => {
            *open = true;
            let _ = app
                .notification()
                .builder()
                .title("Quants Dig Studio を起動しています")
                .body("数秒で、ブラウザに画面が開きます。")
                .show();
        }
        Started::Running(url) => {
            log(&resident.log, &format!("open {url}"));
            browse(url);
            tell_tray(app, &resident);
        }
        Started::Failed(error) => {
            let page = failed_page(error);
            let written = std::fs::write(&resident.failed, page);
            log(&resident.log, &format!("failed page: {written:?}"));
            if written.is_ok()
                && let Ok(url) = tauri::Url::from_file_path(&resident.failed)
            {
                browse(url.as_str());
            }
        }
    }
}

/// Once, the first time the screen opens: the app has no window, so it says where it is and how it ends.
fn tell_tray(app: &AppHandle, resident: &Resident) {
    if resident.told.exists() {
        return;
    }
    let shown = app
        .notification()
        .builder()
        .title("Quants Dig Studio はトレイで動いています")
        .body("画面はブラウザで開きます。ブラウザを閉じても、毎日の取得と計算のために動き続けます。画面をまた開く・終わるときは、トレイのアイコンから選びます。")
        .show();
    log(&resident.log, &format!("notice of the tray: {shown:?}"));
    if shown.is_ok() {
        if let Some(dir) = resident.told.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&resident.told, "");
    }
}

/// The page of why the Service did not start, as HTML (the reason as text).
fn failed_page(error: &str) -> String {
    let text: String = error
        .chars()
        .map(|c| match c {
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            '&' => "&amp;".to_string(),
            c => c.to_string(),
        })
        .collect();
    format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Quants Dig Studio を起動できませんでした</title>\
         <body style=\"font-family: system-ui, sans-serif; max-width: 40rem; margin: 3rem auto; padding: 0 1rem\">\
         <h1>Quants Dig Studio を起動できませんでした</h1><pre style=\"white-space: pre-wrap\">{text}</pre>\
         <p>トレイのアイコンの「終了」で終わり、もう一度起動してください。</p></body>"
    )
}

/// The port of `http://127.0.0.1:<port>/`.
fn port_of(url: &str) -> Option<u16> {
    url.strip_prefix("http://127.0.0.1:")?
        .trim_end_matches('/')
        .parse()
        .ok()
}

/// Opens a page in the default browser (the URL is one argument, never read by a shell).
fn browse(url: &str) {
    #[cfg(windows)]
    let opened = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let opened = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let opened = std::process::Command::new("xdg-open").arg(url).spawn();
    if let Err(error) = opened {
        eprintln!("open {url}: {error}");
    }
}

/// More than one home of an earlier name, and none chosen: the app starts with a home of its own, which looks as if
/// the data were gone. Said in the log, in a notice and in a file beside the log, with the folders.
fn tell_several(app: &AppHandle, log_path: &std::path::Path, found: &home::Found) {
    if found.several.is_empty() {
        return;
    }
    let folders: Vec<String> = found
        .several
        .iter()
        .map(|f| f.display().to_string())
        .collect();
    log(
        log_path,
        &format!(
            "several homes of an earlier name, none used: {}",
            folders.join(" | ")
        ),
    );
    let note = format!(
        "以前の名前のデータフォルダが{}つ見つかり、どれがこのアプリのものか決められないため、新しい場所で始めています。以前のデータが見えないときは、フォルダの名前を app.log で確かめてください。",
        folders.len()
    );
    if let Some(dir) = log_path.parent()
        && let Err(error) = home::write_several(dir, &note, &folders)
    {
        log(log_path, &format!("several-homes.txt not written: {error}"));
    }
    let _ = app
        .notification()
        .builder()
        .title("Quants Dig Studio: 以前のデータの場所が決められません")
        .body(note)
        .show();
}

/// Appends a line to the app's own log (what the window did), for finding why it did not.
fn log(path: &std::path::Path, text: &str) {
    use std::io::Write;
    // The folder of the app's own data is not there on a first start (the Service makes it later).
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{text}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_of_a_failed_start_says_the_reason_as_text() {
        let page = failed_page("port <8000> & more");
        assert!(page.contains("port &lt;8000&gt; &amp; more"));
        assert!(!page.contains("<8000>"));
    }
}
