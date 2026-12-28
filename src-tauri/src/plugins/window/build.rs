const COMMANDS: &[&str] = &[
    "show_window",
    "hide_window",
    "set_always_on_top",
    "set_taskbar_visibility",
    "open_preference_window",
    "toggle_preference_window",
];

fn main() {
    tauri_plugin::Builder::new(COMMANDS).build();
}
