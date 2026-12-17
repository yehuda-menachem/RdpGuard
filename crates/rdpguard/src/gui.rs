//! Desktop UI host: one Tauri window (static HTML in ui/), a tray icon, and thin commands that
//! forward to the service over the named pipe or drive the service lifecycle.

use rdpguard_core::ipc::{self, Request};
use rdpguard_core::service::{self, ServiceStatus};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WindowEvent};

const MAIN: &str = "main";

/// Run blocking work (pipe I/O, SCM calls) off the async runtime and flatten errors into strings
/// the frontend can display.
async fn blocking<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| format!("internal error: {e}"))?
        .map_err(|e| format!("{e:#}"))
}

/// Forward one protocol request (`{"cmd":...,"args":...}`) to the service; returns the raw Response JSON.
#[tauri::command]
async fn ipc(req: serde_json::Value) -> Result<serde_json::Value, String> {
    let req: Request = serde_json::from_value(req).map_err(|e| format!("bad request: {e}"))?;
    blocking(move || {
        let resp = ipc::call(&req)?;
        Ok(serde_json::to_value(resp)?)
    })
    .await
}

#[tauri::command]
async fn service_status() -> Result<ServiceStatus, String> {
    blocking(|| Ok(service::query())).await
}

#[tauri::command]
async fn service_install() -> Result<(), String> {
    blocking(service::install).await
}

#[tauri::command]
async fn service_start() -> Result<(), String> {
    blocking(service::start).await
}

#[tauri::command]
async fn service_uninstall() -> Result<(), String> {
    blocking(service::uninstall).await
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "Show RdpGuard / הצג", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit / יציאה", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;

    let mut tray = TrayIconBuilder::with_id("main-tray")
        .tooltip("RdpGuard")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_main(app),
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
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

pub fn run() {
    let result = tauri::Builder::default()
        .setup(|app| {
            build_tray(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window keeps the app alive in the tray; "Quit" in the tray menu exits.
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == MAIN {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            ipc,
            service_status,
            service_install,
            service_start,
            service_uninstall
        ])
        .run(tauri::generate_context!());

    if let Err(e) = result {
        // No console in release builds, so also record it in the shared log.
        let msg = format!("UI failed to start: {e}");
        rdpguard_core::log::write("ERROR", &msg);
        eprintln!("RdpGuard {msg}");
        std::process::exit(1);
    }
}

