#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod efficiency;
mod jira;
mod policy;
mod timers;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, State, WebviewWindow};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tauri_plugin_window_state::StateFlags;
use tauri_plugin_updater::{Update, UpdaterExt};

fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// A board name is also its file name, so keep it to something every file
/// system accepts and that can't point outside the boards folder.
fn valid_name(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty()
        && n == name
        && n.chars().count() <= 40
        && !n.starts_with('.')
        && !n.chars().any(|c| c.is_control() || r#"/\:*?"<>|"#.contains(c))
        && !reserved(n)
}

/// Names Windows keeps for devices, with any extension: "con.json" is the console.
fn reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_lowercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && n != "0" && n.chars().all(|c| c.is_ascii_digit()));
    ["con", "prn", "aux", "nul"].contains(&stem.as_str()) || numbered("com") || numbered("lpt")
}

/// The main board is board.json, as before; other boards are boards/<name>.json.
fn board_path(app: &AppHandle, board: &str) -> Result<PathBuf, String> {
    let dir = data_dir(app)?;
    if board.is_empty() {
        return Ok(dir.join("board.json"));
    }
    if !valid_name(board) {
        return Err("Not a valid board name".into());
    }
    let dir = dir.join("boards");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join(format!("{board}.json")))
}

fn is_json(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text).is_ok()
}

/// The other boards: every .json file in the boards folder, sorted by name.
#[tauri::command]
fn boards(app: AppHandle) -> Vec<String> {
    let Ok(dir) = data_dir(&app) else { return vec![] };
    let mut names: Vec<String> = fs::read_dir(dir.join("boards"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json").map(str::to_owned))
        .filter(|n| valid_name(n))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Loads a board and returns [name, json, error]. An error means the file is
/// there but couldn't be read; the page then leaves it alone. Without a name it opens the board
/// that was open last (the main board if that file is gone); with one, that
/// board becomes the one to open next time. A damaged file (cut short by a
/// power cut, or edited by hand) is never overwritten: it's kept as
/// <file>.corrupt-<unix time> and the daily backup is used instead, if there
/// is one. A good file is copied to <file>.bak at most once a day.
#[tauri::command]
fn load(app: AppHandle, board: Option<String>) -> (String, String, Option<String>) {
    let dir = match data_dir(&app) {
        Ok(d) => d,
        Err(e) => return (board.unwrap_or_default(), String::new(), Some(e)),
    };
    let last = dir.join("last-board");
    let board = match board {
        Some(b) => {
            let _ = fs::write(&last, &b);
            b
        }
        None => fs::read_to_string(&last)
            .ok()
            .filter(|b| board_path(&app, b).is_ok_and(|p| p.exists()))
            .unwrap_or_default(),
    };
    match board_path(&app, &board).and_then(|p| read_board(&p)) {
        Ok(text) => (board, text, None),
        Err(e) => (board, String::new(), Some(e)),
    }
}

fn read_board(path: &Path) -> Result<String, String> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()), // a new board
        Err(e) => return Err(e.to_string()), // locked by another program, no permission…
    };
    // Not text at all counts as damaged too.
    let text = String::from_utf8(bytes).unwrap_or_default();
    let backup = path.with_extension("json.bak");
    if !is_json(&text) {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        fs::rename(path, path.with_file_name(format!("{name}.corrupt-{secs}"))).map_err(|e| e.to_string())?;
        return Ok(fs::read_to_string(&backup).ok().filter(|b| is_json(b)).unwrap_or_default());
    }
    let stale = fs::metadata(&backup)
        .and_then(|m| m.modified())
        .map(|t| t.elapsed().map_or(true, |age| age > Duration::from_secs(24 * 3600)))
        .unwrap_or(true);
    if stale {
        let _ = fs::copy(path, &backup);
    }
    Ok(text)
}

/// Writes atomically: to a temporary file, flushed to disk, then renamed over
/// the board, so a crash or power cut leaves either the old or the new board.
#[tauri::command]
fn save(app: AppHandle, data: String, board: Option<String>) -> Result<(), String> {
    use std::io::Write;
    let path = board_path(&app, board.as_deref().unwrap_or(""))?;
    let tmp = path.with_extension("tmp");
    let mut f = fs::File::create(&tmp).map_err(|e| e.to_string())?;
    f.write_all(data.as_bytes()).and_then(|_| f.sync_all()).map_err(|e| e.to_string())?;
    drop(f);
    fs::rename(tmp, path).map_err(|e| e.to_string())
}

/// Renames a named board (the main board keeps its name). Its backup moves too.
#[tauri::command]
fn rename_board(app: AppHandle, from: String, to: String) -> Result<(), String> {
    if from.is_empty() || to.is_empty() {
        return Err("The main board can't be renamed".into());
    }
    let (old, new) = (board_path(&app, &from)?, board_path(&app, &to)?);
    // "work" to "Work" is the same file on Windows and macOS
    if new.exists() && from.to_lowercase() != to.to_lowercase() {
        return Err("There's already a board with that name".into());
    }
    fs::rename(&old, &new).map_err(|e| e.to_string())?;
    let _ = fs::rename(old.with_extension("json.bak"), new.with_extension("json.bak"));
    let _ = fs::write(data_dir(&app)?.join("last-board"), &to);
    Ok(())
}

/// Deletes a named board. Nothing is lost for good: the file is renamed to
/// <name>.json.deleted-<unix time>, which drops it from the list.
#[tauri::command]
fn delete_board(app: AppHandle, board: String) -> Result<(), String> {
    if board.is_empty() {
        return Err("The main board can't be deleted".into());
    }
    let path = board_path(&app, &board)?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    for p in [path.clone(), path.with_extension("json.bak")] {
        if p.exists() {
            let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            fs::rename(&p, p.with_file_name(format!("{name}.deleted-{secs}"))).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

// ---- Auto-update ---------------------------------------------------------

struct Pending(Mutex<Option<Update>>);

/// The Jira version is separate from the regular app: the releases on GitHub
/// are the regular one, and updating from them would replace this version.
const SELF_UPDATES: bool = false;

/// Key into latest.json for the way this copy was installed, e.g.
/// "windows-x86_64-msi", so updates use the same installer type.
/// None means this copy can't update itself: .rpm installs (the updater
/// only knows dpkg), or a binary that was copied out of a package by hand.
fn update_target() -> Option<String> {
    use tauri::utils::{config::BundleType, platform::bundle_type};
    let kind = match bundle_type()? {
        BundleType::Nsis => "nsis",
        BundleType::Msi => "msi",
        BundleType::App => "app",
        BundleType::Deb if fs::metadata("/var/lib/dpkg/info/tiny-kanban.list").is_ok() => "deb",
        _ => return None,
    };
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        os => os,
    };
    Some(format!("{os}-{}-{kind}", std::env::consts::ARCH))
}

/// Returns the new version if one is available (and remembers it for install).
#[tauri::command]
async fn check_update(app: AppHandle, pending: State<'_, Pending>) -> Result<Option<String>, String> {
    if !SELF_UPDATES || policy::updates_disabled() {
        return Ok(None); // managed by IT
    }
    let Some(target) = update_target() else { return Ok(None) };
    let update = app
        .updater_builder()
        .target(target)
        .build()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;
    let version = update.as_ref().map(|u| u.version.clone());
    *pending.0.lock().unwrap() = update;
    Ok(version)
}

#[tauri::command]
async fn install_update(app: AppHandle, pending: State<'_, Pending>) -> Result<(), String> {
    if policy::updates_disabled() {
        return Err("Updates are managed by your organisation".into());
    }
    // Kept, so a failed download can be tried again.
    let update = pending.0.lock().unwrap().clone().ok_or("No update available")?;
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| e.to_string())?;
    app.restart()
}

/// True when IT has turned self-updates off (see policy.rs).
#[tauri::command]
fn updates_disabled() -> bool {
    policy::updates_disabled()
}

// ---- Window modes ----------------------------------------------------------

#[tauri::command]
fn set_on_top(window: WebviewWindow, on: bool) -> Result<(), String> {
    window.set_always_on_top(on).map_err(|e| e.to_string())
}

/// Lock state shared with the watcher thread.
#[derive(Default)]
struct Passthrough {
    /// Generation counter (each call starts a fresh watcher and retires the
    /// old one) and the area that must stay clickable.
    lock: Arc<Mutex<(u64, Option<[f64; 4]>)>>,
    /// Window moved, resized or changed screens: re-read position and scale.
    stale: Arc<AtomicBool>,
    /// Window minimised: stop checking until it's back.
    hidden: Arc<AtomicBool>,
    /// The current watcher, to wake it early (unlock, restore, move).
    thread: Mutex<Option<std::thread::Thread>>,
}

impl Passthrough {
    fn wake(&self) {
        if let Some(t) = &*self.thread.lock().unwrap() {
            t.unpark();
        }
    }
}

/// Keeps the watcher's cached geometry current; called from window events.
fn passthrough_event(app: &AppHandle, event: &tauri::WindowEvent) {
    use tauri::WindowEvent::*;
    if !matches!(event, Moved(_) | Resized(_) | ScaleFactorChanged { .. }) {
        return;
    }
    let pt = app.state::<Passthrough>();
    pt.stale.store(true, Ordering::Relaxed);
    if let (Resized(_), Some(w)) = (event, app.get_webview_window("main")) {
        pt.hidden.store(w.is_minimized().unwrap_or(false), Ordering::Relaxed);
    }
    pt.wake();
}

/// Click-through while locked. `keep` is the lock button's rect in CSS pixels
/// (x, y, w, h); clicks everywhere else go to the windows behind. The OS can
/// only make the whole window click-through, so a watcher thread follows the
/// cursor and makes the window clickable again while it's over the button.
/// To stay cheap it asks only for the cursor position (window position, size
/// and scale are cached and refreshed on window events), checks 4x a second
/// while the cursor is away from the window and ~30x a second over it, and
/// sleeps while the window is minimised.
/// Returns false where the cursor can't be tracked outside the window
/// (Wayland), and the caller then keeps a plain, non-click-through lock.
#[tauri::command]
fn passthrough(window: WebviewWindow, state: State<'_, Passthrough>, keep: Option<[f64; 4]>) -> bool {
    let gen = {
        let mut s = state.lock.lock().unwrap();
        s.0 += 1;
        s.1 = keep;
        s.0
    };
    state.wake(); // let a previous watcher notice it's retired
    let wayland = cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some();
    if keep.is_none() || wayland || window.cursor_position().is_err() {
        state.lock.lock().unwrap().1 = None;
        let _ = window.set_ignore_cursor_events(false);
        return keep.is_none();
    }
    let (shared, stale, hidden) = (state.lock.clone(), state.stale.clone(), state.hidden.clone());
    stale.store(true, Ordering::Relaxed);
    let handle = std::thread::spawn(move || {
        let mut ignoring = None;
        let (mut origin, mut size, mut sf) = (PhysicalPosition::new(0, 0), PhysicalSize::new(0, 0), 1.0);
        loop {
            let rect = match *shared.lock().unwrap() {
                (g, Some(r)) if g == gen => r,
                _ => break,
            };
            if hidden.load(Ordering::Relaxed) {
                std::thread::park_timeout(Duration::from_secs(5)); // woken on restore
                continue;
            }
            if stale.swap(false, Ordering::Relaxed) {
                if let (Ok(p), Ok(s), Ok(f)) = (window.inner_position(), window.inner_size(), window.scale_factor()) {
                    (origin, size, sf) = (p, s, f);
                }
            }
            let mut near = false;
            if let Ok(c) = window.cursor_position() {
                let (px, py) = (c.x - origin.x as f64, c.y - origin.y as f64);
                near = px >= 0.0 && py >= 0.0 && px < size.width as f64 && py < size.height as f64;
                let (x, y) = (px / sf, py / sf);
                let over = x >= rect[0] && x < rect[0] + rect[2] && y >= rect[1] && y < rect[1] + rect[3];
                if ignoring != Some(!over) {
                    let _ = window.set_ignore_cursor_events(!over);
                    ignoring = Some(!over);
                    // Unlocked meanwhile? Never leave the window click-through.
                    if shared.lock().unwrap().0 != gen {
                        let _ = window.set_ignore_cursor_events(false);
                        break;
                    }
                }
            }
            // A 26px button can't be reached from outside the window in under
            // 250ms, so a slow check while away is just as reliable.
            std::thread::park_timeout(Duration::from_millis(if near { 30 } else { 250 }));
        }
    });
    *state.thread.lock().unwrap() = Some(handle.thread().clone());
    true
}

// ---- Links in cards -------------------------------------------------------

/// Opens a web link from a card in the default browser. Only http(s), so card
/// text can't be used to launch files or other programs.
#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    let ok = (url.starts_with("https://") || url.starts_with("http://")) && !url.chars().any(|c| c.is_whitespace() || c == '"');
    if !ok {
        return Err("not a web link".into());
    }
    // Windows: the shell's own "open", as Explorer does. (Not rundll32
    // url.dll, which security tools rightly treat as suspicious.)
    #[cfg(windows)]
    {
        use windows::core::{w, HSTRING, PCWSTR};
        use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let r = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url.as_str()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
        return if r.0 as isize > 32 { Ok(()) } else { Err(format!("couldn't open the link (error {})", r.0 as isize)) };
    }
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(&url);
        c
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(&url);
        c
    };
    #[cfg(not(windows))]
    return cmd.spawn().map(|_| ()).map_err(|e| e.to_string());
}

// ---- Launch on login --------------------------------------------------------

/// Reads (and with `on`, first changes) whether the app starts at login.
#[tauri::command]
fn autostart(app: AppHandle, on: Option<bool>) -> Result<bool, String> {
    let m = app.autolaunch();
    if let Some(on) = on {
        if on { m.enable() } else { m.disable() }.map_err(|e| e.to_string())?;
    }
    m.is_enabled().map_err(|e| e.to_string())
}

// ---- Global shortcuts ---------------------------------------------------------

/// (Re)registers the system-wide shortcuts, e.g. "CmdOrCtrl+Alt+KeyL"; an empty
/// string turns that one off. Errors name the shortcuts that couldn't be taken
/// (usually because another app already uses them).
#[tauri::command]
fn set_shortcuts(app: AppHandle, lock: String, mv: String) -> Result<(), String> {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    let mut errs = Vec::new();
    for (keys, what) in [(lock, "lock"), (mv, "move")] {
        if keys.is_empty() {
            continue;
        }
        let r = gs.on_shortcut(keys.as_str(), move |app, _, ev| {
            if ev.state != ShortcutState::Pressed {
                return;
            }
            let Some(w) = app.get_webview_window("main") else { return };
            if what == "move" {
                move_to_cursor(&w);
            } else {
                let _ = w.emit("shortcut", what); // the page owns the lock state
            }
        });
        if let Err(e) = r {
            errs.push(format!("{what}: {e}"));
        }
    }
    if errs.is_empty() { Ok(()) } else { Err(errs.join("; ")) }
}

/// Puts the window's top strip under the mouse, kept on the mouse's screen, and
/// gives it keyboard focus.
fn move_to_cursor(w: &WebviewWindow) {
    // inner == outer for this borderless window, and outer_size can read 0 on Linux
    let (Ok(c), Ok(size)) = (w.cursor_position(), w.inner_size()) else { return };
    let sf = w.scale_factor().unwrap_or(1.0);
    let (ww, wh) = (size.width as f64, size.height as f64);
    let (mut x, mut y) = (c.x - ww / 2.0, c.y - 11.0 * sf);
    let monitor = w.monitor_from_point(c.x, c.y).ok().flatten().or_else(|| w.current_monitor().ok().flatten());
    if let Some(m) = monitor {
        let (p, s) = (m.position(), m.size());
        x = x.min(p.x as f64 + s.width as f64 - ww).max(p.x as f64);
        y = y.min(p.y as f64 + s.height as f64 - wh).max(p.y as f64);
    }
    let _ = w.unminimize();
    let _ = w.set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32));
    // Take keyboard focus too, so the keyboard controls work right away (even
    // while locked). Windows allows this because it follows our own hotkey.
    let _ = w.show();
    let _ = w.set_focus();
}

// ---- App -----------------------------------------------------------------

fn main() {
    tauri::Builder::default()
        // A second launch focuses the running window instead of opening another
        // copy that would save over the same board.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, None))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        // Remembers window position and size, saved on close and on exit.
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED)
                .build(),
        )
        .manage(Pending(Mutex::new(None)))
        .manage(Passthrough::default())
        .manage(timers::Timers::default())
        .setup(|_app| {
            jira::adopt_test_data(_app.handle());
            if let Some(win) = _app.get_webview_window("main") {
                let _ = win.set_title("Tiny Kanban Jira");
            }
            if let Some(win) = _app.get_webview_window("main") {
                efficiency::trim_after_start(win);
            }
            // macOS and Windows webviews spell-check out of the box; WebKitGTK
            // needs it switched on and told which language to use.
            #[cfg(target_os = "linux")]
            if let Some(win) = _app.get_webview_window("main") {
                let _ = win.with_webview(|wv| {
                    use webkit2gtk::{WebContextExt, WebViewExt};
                    if let Some(ctx) = wv.inner().context() {
                        let lang = std::env::var("LANG")
                            .ok()
                            .and_then(|l| l.split('.').next().map(str::to_owned))
                            .filter(|l| l.len() >= 2 && l != "C" && l != "POSIX")
                            .unwrap_or_else(|| "en_US".into());
                        ctx.set_spell_checking_languages(&[lang.as_str()]);
                        ctx.set_spell_checking_enabled(true);
                        // One small page: keep WebKit's caches minimal.
                        ctx.set_cache_model(webkit2gtk::CacheModel::DocumentViewer);
                    }
                });
            }
            Ok(())
        })
        // Save power while the window isn't focused; full speed when it is.
        .on_window_event(|window, event| {
            passthrough_event(window.app_handle(), event);
            if let tauri::WindowEvent::Focused(focused) = event {
                if let Some(w) = window.app_handle().get_webview_window("main") {
                    efficiency::set(&w, !*focused);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            boards,
            rename_board,
            delete_board,
            load,
            save,
            check_update,
            install_update,
            set_on_top,
            passthrough,
            autostart,
            set_shortcuts,
            timers::set_timers,
            open_url,
            jira::jira,
            jira::jira_connect,
            jira::jira_account,
            jira::jira_disconnect,
            updates_disabled
        ])
        .run(tauri::generate_context!())
        .expect("failed to run tiny-kanban");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_names() {
        for ok in ["Work", "Q1 plan", "café ☕", "console", "com", "com10", "v1.2"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", " x", "../x", "a/b", "a\\b", ".hidden", "a:b", "con", "NUL", "com1", "Lpt9.old", "aux.txt"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn reading_boards() {
        let dir = std::env::temp_dir().join(format!("tiny-kanban-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("board.json");
        assert_eq!(read_board(&p), Ok(String::new())); // no file yet: a new board
        fs::write(&p, "{\"cols\":[]}").unwrap();
        assert_eq!(read_board(&p).as_deref(), Ok("{\"cols\":[]}")); // and makes the backup
        fs::write(&p, [0xff, 0xfe, 0x00]).unwrap();
        assert_eq!(read_board(&p).as_deref(), Ok("{\"cols\":[]}")); // damaged: the backup…
        assert!(!p.exists()); // …and the damaged file is set aside
        assert!(fs::read_dir(&dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains(".corrupt-")));
        fs::create_dir(&p).unwrap(); // there, but can't be read
        assert!(read_board(&p).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
