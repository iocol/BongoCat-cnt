use gilrs::{EventType, Gilrs};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::thread;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Runtime, command};

use crate::core::device::input_frame_delay;
use crate::core::stats::{record_gamepad_axis, record_gamepad_press};

#[derive(Debug, Clone, Serialize)]
pub enum GamepadEventKind {
    ButtonChanged,
    AxisChanged,
}

#[derive(Debug, Clone, Serialize)]
pub struct GamepadEvent {
    kind: GamepadEventKind,
    name: String,
    value: f32,
}

#[derive(Clone)]
struct AxisSnapshot {
    value: f32,
    revision: u64,
}

static IS_LISTENING: AtomicBool = AtomicBool::new(false);
static PRESSED_BUTTONS: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));
static LATEST_AXES: LazyLock<Mutex<HashMap<String, AxisSnapshot>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn emit_gamepad_event<R: Runtime>(
    app_handle: &AppHandle<R>,
    kind: GamepadEventKind,
    name: String,
    value: f32,
) {
    let _ = app_handle.emit("gamepad-changed", GamepadEvent { kind, name, value });
}

fn spawn_axis_emitter<R: Runtime>(app_handle: AppHandle<R>) {
    thread::spawn(move || {
        let mut last_revisions = HashMap::<String, u64>::new();

        while IS_LISTENING.load(Ordering::Relaxed) {
            thread::sleep(input_frame_delay());

            let changed = {
                let Ok(axes) = LATEST_AXES.lock() else {
                    continue;
                };

                axes.iter()
                    .filter_map(|(name, snapshot)| {
                        (last_revisions.get(name).copied() != Some(snapshot.revision))
                            .then(|| (name.clone(), snapshot.value, snapshot.revision))
                    })
                    .collect::<Vec<_>>()
            };

            for (name, value, revision) in changed {
                last_revisions.insert(name.clone(), revision);
                emit_gamepad_event(&app_handle, GamepadEventKind::AxisChanged, name, value);
            }
        }
    });
}

#[command]
pub async fn start_gamepad_listing<R: Runtime>(app_handle: AppHandle<R>) -> Result<(), String> {
    if IS_LISTENING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }

    let mut gilrs = Gilrs::new().map_err(|error| {
        IS_LISTENING.store(false, Ordering::SeqCst);
        error.to_string()
    })?;

    if let Ok(mut pressed) = PRESSED_BUTTONS.lock() {
        pressed.clear();
    }
    if let Ok(mut axes) = LATEST_AXES.lock() {
        axes.clear();
    }

    spawn_axis_emitter(app_handle.clone());

    while IS_LISTENING.load(Ordering::Relaxed) {
        let mut handled_event = false;

        while let Some(event) = gilrs.next_event() {
            handled_event = true;

            match event.event {
                EventType::ButtonChanged(button, value, ..) => {
                    let key = format!("{:?}:{button:?}", event.id);
                    let pressed = value > 0.0;
                    let Ok(mut buttons) = PRESSED_BUTTONS.lock() else {
                        continue;
                    };

                    let changed = if pressed {
                        buttons.insert(key)
                    } else {
                        buttons.remove(&key)
                    };

                    if !changed {
                        continue;
                    }

                    drop(buttons);
                    if pressed {
                        record_gamepad_press(&app_handle);
                    }
                    emit_gamepad_event(
                        &app_handle,
                        GamepadEventKind::ButtonChanged,
                        format!("{button:?}"),
                        value,
                    );
                }
                EventType::AxisChanged(axis, value, ..) => {
                    let name = format!("{axis:?}");
                    record_gamepad_axis(&app_handle, &name, value);
                    let Ok(mut axes) = LATEST_AXES.lock() else {
                        continue;
                    };

                    let revision = axes
                        .get(&name)
                        .map(|snapshot| snapshot.revision)
                        .unwrap_or_default()
                        .wrapping_add(1);

                    axes.insert(name, AxisSnapshot { value, revision });
                }
                _ => {}
            }
        }

        if !handled_event {
            thread::sleep(Duration::from_millis(4));
        }
    }

    Ok(())
}

#[command]
pub async fn stop_gamepad_listing() {
    IS_LISTENING.store(false, Ordering::SeqCst);
}
