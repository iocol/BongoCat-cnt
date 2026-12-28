use rdev::{Event, EventType, listen};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Runtime, command};

use crate::core::stats::{record_key_press, record_mouse_click};

#[derive(Debug, Clone, Serialize)]
pub enum DeviceEventKind {
    MousePress,
    MouseRelease,
    MouseMove,
    KeyboardPress,
    KeyboardRelease,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceEvent {
    kind: DeviceEventKind,
    value: Value,
}

#[derive(Clone)]
struct MouseSnapshot {
    position: Value,
    revision: u64,
}

static IS_LISTENING: AtomicBool = AtomicBool::new(false);
static MAX_INPUT_FPS: AtomicU32 = AtomicU32::new(30);
static AUTO_RELEASE_DELAY_MS: AtomicU64 = AtomicU64::new(0);
static LATEST_MOUSE: LazyLock<Mutex<Option<MouseSnapshot>>> = LazyLock::new(|| Mutex::new(None));
static PRESSED_KEYS: LazyLock<Mutex<HashMap<String, Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static PRESSED_MOUSE_BUTTONS: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

pub(crate) fn input_frame_delay() -> Duration {
    let fps = MAX_INPUT_FPS.load(Ordering::Relaxed).clamp(1, 250);
    let interval_ms = (1000 + u64::from(fps) - 1) / u64::from(fps);
    Duration::from_millis(interval_ms.max(4))
}

#[command]
pub async fn configure_input_runtime(max_fps: u32, auto_release_delay_ms: u64) {
    MAX_INPUT_FPS.store(max_fps.clamp(1, 250), Ordering::Relaxed);
    AUTO_RELEASE_DELAY_MS.store(auto_release_delay_ms, Ordering::Relaxed);
}

fn emit_device_event<R: Runtime>(app_handle: &AppHandle<R>, kind: DeviceEventKind, value: Value) {
    let _ = app_handle.emit("device-changed", DeviceEvent { kind, value });
}

fn spawn_mouse_emitter<R: Runtime>(app_handle: AppHandle<R>) {
    thread::spawn(move || {
        let mut last_revision = 0;

        while IS_LISTENING.load(Ordering::Relaxed) {
            thread::sleep(input_frame_delay());

            let snapshot = LATEST_MOUSE.lock().ok().and_then(|mouse| mouse.clone());

            let Some(snapshot) = snapshot else {
                continue;
            };

            if snapshot.revision == last_revision {
                continue;
            }

            last_revision = snapshot.revision;
            emit_device_event(&app_handle, DeviceEventKind::MouseMove, snapshot.position);
        }
    });
}

fn spawn_auto_release<R: Runtime>(app_handle: AppHandle<R>) {
    thread::spawn(move || {
        while IS_LISTENING.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(50));

            let configured_delay = AUTO_RELEASE_DELAY_MS.load(Ordering::Relaxed);
            let now = Instant::now();
            let expired = {
                let Ok(mut pressed) = PRESSED_KEYS.lock() else {
                    continue;
                };

                let expired = pressed
                    .iter()
                    .filter_map(|(key, last_press)| {
                        let delay = if key == "CapsLock" {
                            100
                        } else if configured_delay > 0 {
                            configured_delay
                        } else {
                            return None;
                        };

                        (now.duration_since(*last_press) >= Duration::from_millis(delay))
                            .then(|| key.clone())
                    })
                    .collect::<Vec<_>>();

                for key in &expired {
                    pressed.remove(key);
                }

                expired
            };

            for key in expired {
                emit_device_event(&app_handle, DeviceEventKind::KeyboardRelease, json!(key));
            }
        }
    });
}

fn handle_keyboard_event<R: Runtime>(app_handle: &AppHandle<R>, event_type: &EventType) {
    match event_type {
        EventType::KeyPress(key) => {
            let key = format!("{key:?}");
            let Ok(mut pressed) = PRESSED_KEYS.lock() else {
                return;
            };

            if let Some(last_press) = pressed.get_mut(&key) {
                *last_press = Instant::now();
                return;
            }

            pressed.insert(key.clone(), Instant::now());
            drop(pressed);

            record_key_press(app_handle);
            emit_device_event(app_handle, DeviceEventKind::KeyboardPress, json!(key));
        }
        EventType::KeyRelease(key) => {
            let key = format!("{key:?}");
            let Ok(mut pressed) = PRESSED_KEYS.lock() else {
                return;
            };

            if pressed.remove(&key).is_none() {
                return;
            }

            drop(pressed);

            emit_device_event(app_handle, DeviceEventKind::KeyboardRelease, json!(key));
        }
        _ => {}
    }
}

fn handle_mouse_button_event<R: Runtime>(app_handle: &AppHandle<R>, event_type: &EventType) {
    let (kind, value, pressed) = match event_type {
        EventType::ButtonPress(button) => {
            (DeviceEventKind::MousePress, format!("{button:?}"), true)
        }
        EventType::ButtonRelease(button) => {
            (DeviceEventKind::MouseRelease, format!("{button:?}"), false)
        }
        _ => return,
    };

    let Ok(mut buttons) = PRESSED_MOUSE_BUTTONS.lock() else {
        return;
    };

    let changed = if pressed {
        buttons.insert(value.clone())
    } else {
        buttons.remove(&value)
    };

    if !changed {
        return;
    }

    drop(buttons);
    if pressed {
        record_mouse_click(app_handle);
    }
    emit_device_event(app_handle, kind, json!(value));
}

#[command]
pub async fn start_device_listening<R: Runtime>(app_handle: AppHandle<R>) -> Result<(), String> {
    if IS_LISTENING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }

    spawn_mouse_emitter(app_handle.clone());
    spawn_auto_release(app_handle.clone());

    let listen_handle = app_handle.clone();

    thread::spawn(move || {
        let callback = move |event: Event| match &event.event_type {
            EventType::ButtonPress(_) | EventType::ButtonRelease(_) => {
                handle_mouse_button_event(&listen_handle, &event.event_type);
            }
            EventType::KeyPress(_) | EventType::KeyRelease(_) => {
                handle_keyboard_event(&listen_handle, &event.event_type);
            }
            EventType::MouseMove { x, y } => {
                if let Ok(mut latest) = LATEST_MOUSE.lock() {
                    let revision = latest
                        .as_ref()
                        .map(|snapshot| snapshot.revision)
                        .unwrap_or_default()
                        .wrapping_add(1);

                    *latest = Some(MouseSnapshot {
                        position: json!({ "x": x, "y": y }),
                        revision,
                    });
                }
            }
            _ => {}
        };

        if let Err(error) = listen(callback) {
            IS_LISTENING.store(false, Ordering::SeqCst);
            eprintln!("Failed to listen device: {error:?}");
        }
    });

    Ok(())
}
