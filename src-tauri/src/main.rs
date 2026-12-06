#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accounts;
mod accounts_pi;
mod actions;
mod activity;
mod live;
mod orchestra_log;
mod picker;
mod projects;
mod runs;
mod snapshot;
mod tasks;
mod usage;
mod watch;

use serde_json::Value;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_window_state::{AppHandleExt, StateFlags};

type SharedStore = Arc<watch::Store>;
const WINDOW_STATE: StateFlags =
    StateFlags::POSITION.union(StateFlags::SIZE).union(StateFlags::MAXIMIZED);

#[tauri::command]
async fn get_live(store: tauri::State<'_, Arc<live::Store>>) -> Result<live::Feed, String> {
    Ok(store.0.lock().unwrap().clone())
}

#[tauri::command]
async fn action(kind: String, id: String, store: tauri::State<'_, SharedStore>) -> Result<(), String> {
    let snapshot = store.last_good().ok_or("Waiting for V-Notch")?;
    let field = |pointer: &str| snapshot.pointer(pointer).and_then(Value::as_str).map(str::to_string);
    let url = field("/actions/url").ok_or("V-Notch did not publish actions")?;
    let token = field("/actions/token").ok_or("V-Notch did not publish actions")?;
    tauri::async_runtime::spawn_blocking(move || actions::post(&url, &token, &kind, &id))
        .await
        .map_err(|e| e.to_string())?
}

fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn toggle_main(app: &AppHandle) {
    match app.get_webview_window("main") {
        Some(window) if window.is_visible().unwrap_or(false) && window.is_focused().unwrap_or(false) => {
            let _ = window.hide();
        }
        _ => show_main(app),
    }
}

/// Re-reads the snapshot shortly after the folder changes, and every 5 s as a backstop.
fn watch_snapshot(
    app: AppHandle, store: SharedStore, activity: mpsc::Sender<Value>,
    live: Arc<live::Store>, runs: Arc<runs::Store>,
) {
    let (tx, rx) = mpsc::channel::<()>();
    let path = snapshot::default_path();
    let watcher = path.parent().filter(|dir| dir.is_dir()).and_then(|dir| {
        use notify::Watcher;
        let name = path.file_name().map(|n| n.to_owned());
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if let Ok(event) = event {
                if event.paths.iter().any(|p| p.file_name() == name.as_deref()) {
                    let _ = tx.send(());
                }
            }
        }).ok()?;
        watcher.watch(dir, notify::RecursiveMode::NonRecursive).ok()?;
        Some(watcher)
    });
    std::thread::spawn(move || {
        let _keep_alive = watcher;
        let mut reader = live::Reader::default();
        let mut feed = live::Feed::default();
        let mut last_scan = None::<Instant>;
        loop {
            let mut changed = false;
            if let Some(fresh) = store.refresh() {
                let fresh = snapshot::for_window(fresh);
                let _ = activity.send(fresh.clone());
                feed.snapshot = Some(fresh);
                changed = true;
            }
            if last_scan.is_none_or(|at| at.elapsed() >= Duration::from_secs(2)) {
                last_scan = Some(Instant::now());
                let orchestra = reader.read(&runs.receipts(), feed.snapshot.as_ref());
                changed |= feed.orchestra != orchestra;
                feed.orchestra = orchestra;
            }
            if changed {
                *live.0.lock().unwrap() = feed.clone();
                let _ = app.emit("live-feed", &feed);
            }
            if rx.recv_timeout(Duration::from_secs(5)).is_ok() {
                std::thread::sleep(Duration::from_millis(150));
                while rx.try_recv().is_ok() {}
            }
        }
    });
}

fn main() {
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "--scan-usage") {
        if let Err(error) = usage::scan_once() {
            eprintln!("Usage scan failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    let store: SharedStore = Arc::new(watch::Store::new(snapshot::default_path()));
    let usage_store = Arc::new(usage::Store::default());
    let activity_store = Arc::new(activity::Store::default());
    let runs_store = Arc::new(runs::Store::default());
    let live_store = Arc::new(live::Store::default());
    let projects_store = Arc::new(projects::Store::default());
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(WINDOW_STATE)
                .build(),
        )
        .manage(store.clone())
        .manage(usage_store.clone())
        .manage(activity_store.clone())
        .manage(runs_store.clone())
        .manage(live_store.clone())
        .manage(projects_store.clone())
        .manage(tasks::Store::default())
        .manage(accounts::Store::default())
        .invoke_handler(tauri::generate_handler![
            get_live, action, usage::usage_summary, usage::export::usage_export, activity::activity_dashboard,
            activity::activity_day, activity::activity_open,
            tasks::task_settings, tasks::task_preset_save, tasks::task_preset_delete,
            tasks::task_browse, tasks::task_preview, tasks::task_launch, tasks::task_status,
            tasks::task_follow_up, runs::run_history, runs::run_review,
            projects::project_status, projects::project_desk, projects::project_search,
            projects::project_pin, projects::project_open, projects::project_passages,
            projects::project_handoff, accounts::accounts_dashboard, accounts::accounts_prefer,
            accounts::accounts_manage, accounts::accounts_open_cos, accounts_pi::accounts_pi_status,
            accounts_pi::accounts_pi_configure, accounts_pi::accounts_pi_login
        ])
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.app_handle().save_window_state(WINDOW_STATE);
                let _ = window.hide();
            }
        })
        .setup(move |app| {
            let show = MenuItem::with_id(app, "show", "Show Agents", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &quit])?;
            TrayIconBuilder::with_id("agents")
                .icon(app.default_window_icon().cloned().expect("the app has an icon"))
                .tooltip("Agents")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => show_main(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                        toggle_main(tray.app_handle());
                    }
                })
                .build(app)?;
            let (activity_updates, updates) = mpsc::channel();
            watch_snapshot(app.handle().clone(), store.clone(), activity_updates, live_store, runs_store.clone());
            usage::start(app.handle().clone(), usage_store);
            activity::start(app.handle().clone(), activity_store, store, updates);
            runs::start(app.handle().clone(), runs_store);
            projects::start(app.handle().clone(), projects_store);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("Agents failed to start");
}
