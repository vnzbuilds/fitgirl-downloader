#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;

use app::Shared;
use tauri::{Manager, WindowEvent};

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

fn main() {
    tauri::Builder::default()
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
            app::clear_alert,
            app::delete_info,
            app::delete_files,
        ])
        .setup(|tauri_app| {
            #[cfg(windows)]
            if let Some(w) = tauri_app.get_webview_window("main") {
                black_caption(&w);
            }
            let _ = tauri_app;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { .. } = event {
                window.state::<Shared>().shutdown();
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running FitGirl Downloader");
}
