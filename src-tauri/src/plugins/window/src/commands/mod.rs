use tauri::{
    AppHandle, Emitter, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    async_runtime::spawn, command,
};

pub static MAIN_WINDOW_LABEL: &str = "main";
pub static PREFERENCE_WINDOW_LABEL: &str = "preference";
pub const PREFERENCE_CLOSE_REQUESTED_EVENT: &str = "preference:close-requested";

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "windows")]
pub use windows::*;

#[cfg(target_os = "linux")]
pub use linux::*;

pub fn show_main_window(app_handle: &AppHandle) {
    show_window_by_label(app_handle, MAIN_WINDOW_LABEL);
}

pub fn ensure_preference_window<R: Runtime>(
    app_handle: &AppHandle<R>,
) -> Result<WebviewWindow<R>, String> {
    if let Some(window) = app_handle.get_webview_window(PREFERENCE_WINDOW_LABEL) {
        return Ok(window);
    }

    let builder = WebviewWindowBuilder::new(
        app_handle,
        PREFERENCE_WINDOW_LABEL,
        WebviewUrl::App("index.html".into()),
    )
    .title("BongoCat")
    .inner_size(800.0, 600.0)
    .min_inner_size(800.0, 600.0)
    .skip_taskbar(true)
    .visible(false);

    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true);

    builder.build().map_err(|error| error.to_string())
}

pub fn show_preference_window<R: Runtime>(app_handle: &AppHandle<R>) {
    let Ok(window) = ensure_preference_window(app_handle) else {
        return;
    };

    let app_handle = app_handle.clone();

    spawn(async move {
        show_window(app_handle, window).await;
    });
}

fn show_window_by_label<R: Runtime>(app_handle: &AppHandle<R>, label: &str) {
    let Some(window) = app_handle.get_webview_window(label) else {
        return;
    };

    let app_handle = app_handle.clone();

    spawn(async move {
        show_window(app_handle, window).await;
    });
}

#[command]
pub async fn open_preference_window<R: Runtime>(app_handle: AppHandle<R>) -> Result<(), String> {
    let window = ensure_preference_window(&app_handle)?;

    show_window(app_handle, window).await;

    Ok(())
}

#[command]
pub async fn toggle_preference_window<R: Runtime>(app_handle: AppHandle<R>) -> Result<(), String> {
    let window = ensure_preference_window(&app_handle)?;

    if window.is_visible().unwrap_or(false) {
        window
            .emit(PREFERENCE_CLOSE_REQUESTED_EVENT, ())
            .map_err(|error| error.to_string())?;

        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let _ = window.destroy();
        });

        return Ok(());
    }

    show_window(app_handle, window).await;

    Ok(())
}
