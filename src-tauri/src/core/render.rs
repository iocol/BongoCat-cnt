use serde::Serialize;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, Runtime, command};
use tauri_plugin_custom_window::MAIN_WINDOW_LABEL;

#[cfg(target_os = "windows")]
use std::{ffi::c_void, mem::size_of};
#[cfg(target_os = "windows")]
use webview2_com::{Microsoft::Web::WebView2::Win32::ICoreWebView2_3, TrySuspendCompletedHandler};
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::{HWND, RECT};
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
#[cfg(target_os = "windows")]
use windows::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTSFreeMemory,
    WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx,
};
#[cfg(target_os = "windows")]
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDNEXT, GWL_EXSTYLE, GetLayeredWindowAttributes, GetTopWindow, GetWindow,
    GetWindowLongPtrW, GetWindowRect, IsIconic, IsWindowVisible,
    LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, LWA_COLORKEY, WS_EX_LAYERED,
};
#[cfg(target_os = "windows")]
use windows::core::Interface;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct RenderWindowState {
    visible: bool,
    minimized: bool,
    occluded: bool,
    locked: bool,
    renderable: bool,
    webview_suspended: bool,
}

static MONITOR_RUNNING: AtomicBool = AtomicBool::new(false);
const OCCLUSION_STABLE_SAMPLES: u8 = 2;

#[cfg(target_os = "windows")]
fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0_u32;

    let result = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast::<c_void>(),
            size_of::<u32>() as u32,
        )
    };

    result.is_ok() && cloaked != 0
}

#[cfg(target_os = "windows")]
fn can_fully_occlude(hwnd: HWND) -> bool {
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;

    if ex_style & WS_EX_LAYERED.0 == 0 {
        return true;
    }

    let mut alpha = 0_u8;
    let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS::default();

    if unsafe { GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)) }
        .is_err()
    {
        return false;
    }

    flags.0 & LWA_ALPHA.0 != 0 && flags.0 & LWA_COLORKEY.0 == 0 && alpha == u8::MAX
}

#[cfg(target_os = "windows")]
fn is_session_locked() -> bool {
    let mut buffer = windows::core::PWSTR::null();
    let mut byte_count = 0_u32;

    let result = unsafe {
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut byte_count,
        )
    };

    if result.is_err() || buffer.is_null() || byte_count < size_of::<WTSINFOEXW>() as u32 {
        if !buffer.is_null() {
            unsafe { WTSFreeMemory(buffer.0.cast()) };
        }
        return false;
    }

    let info = unsafe { &*(buffer.0 as *const WTSINFOEXW) };
    let locked = info.Level == 1
        && unsafe { info.Data.WTSInfoExLevel1.SessionFlags as u32 } == WTS_SESSIONSTATE_LOCK;

    unsafe { WTSFreeMemory(buffer.0.cast()) };
    locked
}

#[cfg(not(target_os = "windows"))]
fn is_session_locked() -> bool {
    false
}

#[cfg(target_os = "windows")]
fn is_occluded<R: Runtime>(window: &tauri::WebviewWindow<R>) -> bool {
    const GRID_SIZE: usize = 6;

    let Ok(target) = window.hwnd() else {
        return false;
    };

    if is_cloaked(target) {
        return true;
    }

    let mut target_rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };

    if unsafe { GetWindowRect(target, &mut target_rect) }.is_err() {
        return false;
    }

    let width = target_rect.right - target_rect.left;
    let height = target_rect.bottom - target_rect.top;

    if width <= 0 || height <= 0 {
        return false;
    }

    let mut covered = [[false; GRID_SIZE]; GRID_SIZE];
    let Ok(mut current) = (unsafe { GetTopWindow(None) }) else {
        return false;
    };

    loop {
        if current == target {
            break;
        }

        let visible = unsafe { IsWindowVisible(current).as_bool() };
        let minimized = unsafe { IsIconic(current).as_bool() };

        if visible && !minimized && !is_cloaked(current) && can_fully_occlude(current) {
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };

            if unsafe { GetWindowRect(current, &mut rect) }.is_ok() {
                for (row, covered_row) in covered.iter_mut().enumerate() {
                    let y =
                        target_rect.top + height * (row as i32 * 2 + 1) / (GRID_SIZE as i32 * 2);

                    for (column, covered_point) in covered_row.iter_mut().enumerate() {
                        if *covered_point {
                            continue;
                        }

                        let x = target_rect.left
                            + width * (column as i32 * 2 + 1) / (GRID_SIZE as i32 * 2);

                        *covered_point =
                            x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom;
                    }
                }
            }
        }

        match unsafe { GetWindow(current, GW_HWNDNEXT) } {
            Ok(next) => current = next,
            Err(_) => return false,
        }
    }

    covered.iter().flatten().all(|point| *point)
}

#[cfg(not(target_os = "windows"))]
fn is_occluded<R: Runtime>(_window: &tauri::WebviewWindow<R>) -> bool {
    false
}

#[cfg(target_os = "windows")]
fn set_webview_visible<R: Runtime>(window: &tauri::WebviewWindow<R>, visible: bool) {
    let _ = window.with_webview(move |webview| unsafe {
        let _ = webview.controller().SetIsVisible(visible);
    });
}

#[cfg(target_os = "windows")]
fn set_webview_suspended<R: Runtime>(
    window: &tauri::WebviewWindow<R>,
    suspended: bool,
    suspend_requested: Arc<AtomicBool>,
    webview_suspended: Arc<AtomicBool>,
) {
    suspend_requested.store(suspended, Ordering::SeqCst);

    let _ = window.with_webview(move |webview| unsafe {
        let Ok(core) = webview.controller().CoreWebView2() else {
            webview_suspended.store(false, Ordering::SeqCst);
            return;
        };

        let Ok(webview3) = core.cast::<ICoreWebView2_3>() else {
            webview_suspended.store(false, Ordering::SeqCst);
            return;
        };

        if !suspended {
            let _ = webview3.Resume();
            webview_suspended.store(false, Ordering::SeqCst);
            return;
        }

        let resume_webview = webview3.clone();
        let suspended_result = webview_suspended.clone();
        let handler = TrySuspendCompletedHandler::create(Box::new(move |result, successful| {
            if result.is_ok() && successful && suspend_requested.load(Ordering::SeqCst) {
                suspended_result.store(true, Ordering::SeqCst);
            } else {
                if result.is_ok() && successful {
                    let _ = resume_webview.Resume();
                }
                suspended_result.store(false, Ordering::SeqCst);
            }

            Ok(())
        }));

        if webview3.TrySuspend(&handler).is_err() {
            webview_suspended.store(false, Ordering::SeqCst);
        }
    });
}

#[command]
pub async fn start_render_monitor<R: Runtime>(app_handle: AppHandle<R>) {
    if MONITOR_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }

    thread::spawn(move || {
        let mut last_state: Option<RenderWindowState> = None;
        let mut occluded_samples = 0_u8;
        #[cfg(target_os = "windows")]
        let mut last_webview_visible: Option<bool> = None;
        #[cfg(target_os = "windows")]
        let suspend_requested = Arc::new(AtomicBool::new(false));
        #[cfg(target_os = "windows")]
        let webview_suspended = Arc::new(AtomicBool::new(false));

        loop {
            let state = if let Some(window) = app_handle.get_webview_window(MAIN_WINDOW_LABEL) {
                let visible = window.is_visible().unwrap_or(false);
                let minimized = window.is_minimized().unwrap_or(false);
                let locked = if visible && !minimized {
                    is_session_locked()
                } else {
                    false
                };
                let raw_occluded = if visible && !minimized && !locked {
                    is_occluded(&window)
                } else {
                    false
                };
                if raw_occluded {
                    occluded_samples = (occluded_samples + 1).min(OCCLUSION_STABLE_SAMPLES);
                } else {
                    occluded_samples = 0;
                }
                let occluded = occluded_samples >= OCCLUSION_STABLE_SAMPLES;

                RenderWindowState {
                    visible,
                    minimized,
                    occluded,
                    locked,
                    renderable: visible && !minimized && !occluded && !locked,
                    #[cfg(target_os = "windows")]
                    webview_suspended: webview_suspended.load(Ordering::SeqCst),
                    #[cfg(not(target_os = "windows"))]
                    webview_suspended: false,
                }
            } else {
                occluded_samples = 0;
                RenderWindowState {
                    visible: false,
                    minimized: false,
                    occluded: false,
                    locked: false,
                    renderable: false,
                    webview_suspended: false,
                }
            };

            #[cfg(target_os = "windows")]
            {
                let webview_visible = !state.minimized;

                if last_webview_visible != Some(webview_visible) {
                    if let Some(window) = app_handle.get_webview_window(MAIN_WINDOW_LABEL) {
                        if webview_visible {
                            set_webview_suspended(
                                &window,
                                false,
                                suspend_requested.clone(),
                                webview_suspended.clone(),
                            );
                            set_webview_visible(&window, true);
                        } else {
                            set_webview_visible(&window, false);
                            set_webview_suspended(
                                &window,
                                true,
                                suspend_requested.clone(),
                                webview_suspended.clone(),
                            );
                        }
                        last_webview_visible = Some(webview_visible);
                    }
                }
            }

            if last_state.as_ref() != Some(&state) {
                if let Some(window) = app_handle.get_webview_window(MAIN_WINDOW_LABEL) {
                    let _ = window.emit("render-window-state", &state);
                }

                last_state = Some(state);
            }

            thread::sleep(Duration::from_millis(500));
        }
    });
}
