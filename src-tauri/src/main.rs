#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;

use app::Shared;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WindowEvent};

/// Black title bar on Windows 11 (the dark theme flag already covers Windows 10).
#[cfg(windows)]
fn black_caption(window: &tauri::WebviewWindow) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    if let Ok(hwnd) = window.hwnd() {
        for attr in [35u32, 34u32] {
            // DWMWA_CAPTION_COLOR, DWMWA_BORDER_COLOR: 0x00BBGGRR, the top bar colour #16181e
            let color: u32 = 0x001E_1816;
            unsafe {
                DwmSetWindowAttribute(hwnd.0 as _, attr as _, &color as *const u32 as *const _, 4);
            }
        }
    }
}

/// Brings the main window back from the tray (or from behind other windows).
fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn main() {
    let mut builder = tauri::Builder::default();
    // A second launch (for example from the Start Menu while the app sits in the tray) just shows the window.
    // FGD_MULTI_INSTANCE=1 turns this off, so a test copy can run beside the installed app.
    if std::env::var("FGD_MULTI_INSTANCE").map(|v| v != "1").unwrap_or(true) {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)));
    }
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(Shared::new())
        .invoke_handler(tauri::generate_handler![
            app::bootstrap,
            app::save_settings,
            app::paste,
            app::browse,
            app::open_folder,
            app::get_state,
            app::start,
            app::stop,
            app::extract_now,
            app::new_download,
            app::open_security,
            app::get_files,
            app::app_info,
            app::run_setup,
            app::bring_to_front,
            app::check_updates,
            app::open_project_page,
            app::recheck_files,
            app::clear_alert,
            app::delete_info,
            app::delete_files,
        ])
        .setup(|tauri_app| {
            #[cfg(windows)]
            if let Some(w) = tauri_app.get_webview_window("main") {
                black_caption(&w);
            }
            let open = MenuItem::with_id(tauri_app, "show", "Open FitGirl Downloader", true, None::<&str>)?;
            let quit = MenuItem::with_id(tauri_app, "quit", "Quit (stops downloads)", true, None::<&str>)?;
            let menu = Menu::with_items(tauri_app, &[&open, &quit])?;
            let mut tray = TrayIconBuilder::with_id("main")
                .tooltip("FitGirl Downloader")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => show_main(app),
                    "quit" => {
                        app.state::<Shared>().shutdown();
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                        show_main(tray.app_handle());
                    }
                });
            if let Some(icon) = tauri_app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(tauri_app)?;

            // Keep the tray tooltip current so progress is visible while the window is hidden.
            let handle = tauri_app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    let text = handle.state::<Shared>().tray_text();
                    if let Some(t) = handle.tray_by_id("main") {
                        let _ = t.set_tooltip(Some(text));
                    }
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let shared = window.state::<Shared>();
                if shared.is_busy() {
                    // Work is running: hide to the tray and keep going. Quit from the tray menu stops it.
                    api.prevent_close();
                    let _ = window.hide();
                } else {
                    shared.shutdown();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running FitGirl Downloader");
}
