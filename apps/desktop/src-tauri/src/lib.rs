mod clipboard;
mod extra;
mod input;
mod net;
mod notes;
mod phones;
mod saved;
mod sharing;
mod transfers;
mod update;
mod web;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};

#[tauri::command]
fn core_version() -> &'static str {
    mdesk_core::version()
}

/// Shows the main window, creating it again if it was closed (closing destroys the webview to save RAM).
fn open_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.set_focus();
        return;
    }
    let _ = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .title("mDesk")
        .inner_size(960.0, 640.0)
        .build();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(transfers::Transfers::default())
        .manage(phones::Phones::default())
        .invoke_handler(tauri::generate_handler![
            core_version,
            clipboard::share_clipboard,
            extra::stop_extra,
            input::input_permissions,
            input::input_test_start,
            input::input_test_stop,
            net::device_info,
            net::rename_device,
            net::devices,
            net::open_pairing,
            net::close_pairing,
            net::pair,
            net::unpair,
            phones::answer_notice,
            phones::asked_answer,
            phones::notices,
            phones::open_screen,
            phones::touch_screen,
            phones::watch_screen,
            sharing::set_side,
            transfers::pick_files,
            transfers::send_files,
            transfers::stop_transfers,
            update::find_update,
            update::install_update
        ])
        .setup(|app| {
            notes::start(app.handle());
            net::start(app.handle());
            clipboard::start(app.handle());
            let open = MenuItem::with_id(app, "open", "Open mDesk", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit mDesk", true, None::<&str>)?;
            TrayIconBuilder::with_id("tray")
                .icon(app.default_window_icon().expect("bundle icon").clone())
                .tooltip("mDesk")
                .menu(&Menu::with_items(app, &[&open, &quit])?)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => open_window(app),
                    "quit" => net::quit(app),
                    _ => {}
                })
                .build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            // A pairing code left showing in a closed window would keep accepting guesses.
            if let WindowEvent::Destroyed = event {
                if window.label() == "main" {
                    let _ = net::close_pairing(window.app_handle().clone(), window.state());
                } else {
                    window.state::<phones::Phones>().closed(window.app_handle(), window.label());
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building mDesk")
        .run(|_app, event| {
            // Closing the last window sends no exit code: keep running in the tray. "Quit" sends Some(0).
            if let RunEvent::ExitRequested { code: None, api, .. } = event {
                api.prevent_exit();
            }
        });
}
