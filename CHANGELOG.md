# Changelog

## 2.4.2.2 - 2026-12-30

### ✨ UX & Animations

- **Scrollable buddy list & HUD animations**: Mouse wheel now scrolls the online buddy list vertically instead of flipping tabs (switching stays on the top `Today | Buddies N` segmented control). Supports more than 3 online buddies with true rank badges and a right-side scrollbar. Added 180ms scale/fade open/close animation and a container size-morph + sliding tab indicator + in-place cross-fade transition between Today and Buddies, returning to 0-FPS idle once settled.
- **Redesigned floating emoji tray**: Removed the redundant recipient name chip; shows a clean single row of pinned emojis with a right-side `▾` button that expands into a multi-row grid (up to 4 visible rows with vertical wheel scrolling and scrollbar). Includes 180ms open/close/expand animations and monitor work-area clamping.

### 🐛 Bug Fixes

- **Settings emoji library scroll & height jump**: Locked the emoji library scroll container to a fixed `280px` height and reset scroll to top on category changes so the page never jumps. Stopped scroll wheel events from bubbling to the outer settings page and added a vertical scrollbar.

### 📚 Docs & CI Speedup

- Rewrote `README`, `CHANGELOG`, and `FORK_ARCHITECTURE` for `iocol/BongoCat-cnt`.
- Optimized `cnt-windows-ci.yml` with Thin LTO + 4 codegen units, parallel `check` and `build` jobs, Defender exclusions + automatic `lld-link`, and upgraded Actions to eliminate Node.js 20 deprecation warnings.

## 2.4.2.1 - 2026-12-30

> First `BongoCat-cnt` Windows release built on upstream `ayangweb/BongoCat v2.4.2` (pure Rust + GPUI): zero WebView2, zero UAC, and full compatibility with `%APPDATA%\com.ayangweb.BongoCat` user data.

### ✨ Features

- **In-app auto-update & silent upgrade**: Checks `iocol/BongoCat-cnt` Releases (while keeping the official plugin catalog), supports 3- and 4-part versions, proxy fallback, GitHub Releases API fallback, SHA-256 verification, and silent NSIS `/S /R` upgrade with automatic relaunch.
- **Customizable pill & HUD scaling**: Added "Follow Pet Size" toggle and snapping slider + numeric input (`50%–180%`) in Stats & Calendar. Tunes ratio while following or unlocks a fixed size when disabled; switched default scaling to geometric mean for balanced square custom models.
- **Full pure-Rust custom feature suite**: Real-time stats pill with `Today | Buddies N` tabs, hover highlights & hand cursor, 42-cell keycap calendar with backup/restore, Ed25519 WebSocket v2 buddy relay with instant persisted blocking, 3,333-emoji OpenMoji catalog, card-shuffle notifications, and rounded floating emoji tray with `×N` rhythm combos.

### 🔄 Upstream Sync (`v2.4.2`)

- Fixed imported keyboard models ignoring keys whose artwork belongs to the other hand.
- Fixed the "Hold a modifier key to interact" recorder overflowing the settings window edge.
- Clarified shortcut group and switch labels, plus macOS sleep/wake rendering recovery fixes.

### ⚡ Performance & CI

- DirectWrite grayscale HUD text, 0-FPS idle frame skipping, dirty-skip D3D11 redraws, dynamic timers, and working-set trimming.
- Consolidated CI into `cnt-windows-ci.yml` (lightweight PR compliance checks, manual `fast-test`/`release` dispatch, and tag-triggered Releases with `latest.json`).

## 2.4.2 - 2026-12-29

### 🐛 Bug Fixes

- Prevented temporary macOS rendering errors during sleep and wake transitions from leaving the model window frozen.
- Fixed the recorder for "Hold a modifier key to interact" extending past the edge of the settings window.
- Fixed imported keyboard models ignoring keys whose artwork belongs to the other hand.

### 🎨 Interface

- Renamed the shortcut groups and their switches to clearly describe the window, input, motion, and expression shortcuts they control.

## 2.4.1 - 2026-10-28

### 🎨 Interface

- Changed the model library delete button to red to make it easier to recognize.

### 🌍 Localization

- Added Russian localization.

## 2.4.0 - 2026-10-26

### ✨ Features

- Added "Settings → Plugin Center" to manage and use plugins.
- Added three plugins: Pomodoro Timer, Key Sounds, and Input Method Status.

### 🐛 Bug Fixes

- Fixed startup not working correctly on Windows when the app runs as administrator.
- Fixed the model window occasionally being covered by other topmost windows on Windows when always-on-top was enabled.

### 🎨 Interface

- Added a standard macOS application menu with keyboard shortcuts for closing windows, quitting the app, opening settings, minimizing windows, and hiding the app.

## 2.3.1 - 2026-10-13

### 🐛 Bug Fixes

- Fixed "Hide on mouse hover" only working in some cases while "Force mouse movement" was on.
- Fixed the settings window being unexpectedly hidden on macOS after turning off the Dock icon.
- Fixed the model window not being able to move above the menu bar on macOS.

### 🎨 Interface

- Renamed "Show Dock icon" to "Always show Dock icon".
- Improved the descriptions on the About page.

## 2.3.0 - 2026-10-12

### ✨ Features

- Model folders containing multiple levels of nested directories can now be imported.
- The Windows installer now asks which language to use.
- Added a "Model behavior → Allow overlapping motions" setting.
- Added a "Model window → Window behavior → Window mode" setting on Windows.
- Added a "Model window → Window appearance → Window background color" setting on Windows.
- Window mode and window background color can be used together, so OBS can capture the model window properly on Windows.

### 🐛 Bug Fixes

- Fixed the cat window missing from OBS's default window list on macOS.
- Fixed model windows losing their aspect ratio in some cases.
- Fixed "The selected model could not be activated" appearing when switching to some models.

### 🌍 Localization

Added French.

## 2.2.0 - 2026-10-07

### ✨ Features

- Added a "Model window → Window behavior → Hide when idle" setting.
- Added a "Model window → Window behavior → Idle hide delay" setting.
- Added a "Model window → Window behavior → Hold a modifier key to interact" setting.
- Added an "Input & interaction → Mouse → Force mouse movement" setting.
- Added a "Model behavior → Turn off an expression when triggered again" setting.
- Added renaming support to "Shortcuts → Model behavior shortcuts".

### 🐛 Bug Fixes

- Fixed noticeable soft fringes around model texture edges.
- Fixed misplaced key images in some converted Bongo-Cat-Mver models.

### 🎨 Interface

- Renamed "App & system → Startup & desktop → Open at login" to "Run at startup".

## 2.1.1 - 2026-10-03

### 🐛 Bug Fixes

- Fixed the app crashing on macOS when opening System Settings from the permission prompt.

## 2.1.0 - 2026-10-03

### ✨ Features

- Added a "Show every held key" setting under Input & interaction → Keyboard.
- Improved the macOS Input Monitoring permission flow with a guided panel that walks you through the authorization.

### 🐛 Bug Fixes

- Fixed some BongoCat Mver models failing to import with an "invalid model package" message.
- Fixed BongoCat freezing and quitting on Windows after clicking "Report an issue".
- Fixed the menu bar icon missing on macOS after updating to a new version and restarting.
- Fixed Xbox-mode controllers going unresponsive on Windows once another window took focus.
- Fixed flickering on Windows when a model uses a gamepad mode.
- Fixed dropdown menus in Settings being too narrow to show their options.

### 🌍 Localization

Added Korean.

## 2.0.1 - 2026-09-29

### 🐛 Bug Fixes

- Fixed some models failing to import with an "invalid model package" message.

### 🌍 Localization

Arabic, Vietnamese, Traditional Chinese, and Portuguese are now available.

## 2.0.0 - 2026-09-29

### ⚠️ Upgrade Notice

- BongoCat 2.0.0 uses a new native Rust architecture.
- Uninstall the previous version first, then download and install the new version manually.
- BongoCat is now licensed under the Apache License 2.0 instead of MIT.

### ✨ Features

- Mouse, keyboard and gamepad input can each be ignored separately, and each has a global shortcut.
- Gamepad stick and trigger dead zones can be adjusted.
- Models can switch automatically when a gamepad connects or disconnects, or you can pin the switch to a specific model.
- Model import captures a cover image automatically.
- BongoCat Mver apps can be imported and converted automatically.
- Built-in and imported models can be renamed and given a new cover.
- Random motions or expressions can be played, choosing expressions only, motions only, or both.
- Each model remembers the expression you last used on it, and restores it on the next launch or when you switch back to that model.
- Mouse tracking can also be flipped vertically.
- Logs have an adjustable level and retention, and old logs are cleaned up automatically.
- Window shortcuts and model-behaviour shortcuts have separate switches.

### 🐛 Bug Fixes

- Held keys and gamepad buttons no longer stay stuck after device, lock, sleep and permission changes.
- Switching models or resizing the window no longer leaves the model window black, transparent or flickering.

### 🗑️ Removals

- The "Key release timeout" setting is removed.
- Traditional Chinese, Portuguese and Vietnamese are no longer available.

### 💻 Support Changes

- Supported platforms are Windows 10 1903+ (x64) and macOS 12+ (Intel/Apple Silicon).
- Windows ARM runs the x64 build through emulation.
- **Windows x86, Windows ARM64 and Linux builds are not provided.**
