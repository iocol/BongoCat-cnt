<div align="center">

# BongoCat-cnt

**Lightweight Pure-Rust + GPUI Desktop Companion for Windows**

[简体中文](README.md) | English

<p>
  <a href="https://github.com/iocol/BongoCat-cnt/releases/latest"><img alt="Windows x64" src="https://img.shields.io/badge/platform-Windows%20x64-blue?style=flat-square" /></a>
  <a href="./LICENSE"><img alt="License" src="https://img.shields.io/github/license/iocol/BongoCat-cnt?style=flat-square" /></a>
  <a href="https://github.com/iocol/BongoCat-cnt/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/iocol/BongoCat-cnt?label=release&style=flat-square" /></a>
  <a href="https://github.com/iocol/BongoCat-cnt/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/iocol/BongoCat-cnt/total?style=flat-square" /></a>
</p>

</div>

`BongoCat-cnt` is a Windows-focused fork of [`ayangweb/BongoCat`](https://github.com/ayangweb/BongoCat) (**`v2.4.2`**, pure Rust + GPUI), inspired by [`Bongo-Cat-Mver`](https://github.com/MMmmmoko/Bongo-Cat-Mver). It preserves native Live2D rendering, custom models, and the plugin center while adding **Windows low-overhead optimizations, key/mouse/gamepad stats, a 42-cell keycap calendar, buddy relay reactions, an emoji tray, and in-app auto-updates**.

---

## Features

- **Native Pure-Rust + GPUI Runtime**: Single process, **no WebView2, no admin UAC, zero external DLLs**, with DirectWrite + D3D11 rendering and **0-FPS idle frame skipping** for low CPU/GPU usage and instant wake-up.
- **Pet Stats Pill & Intuitive HUD**:
  - Low-latency keyboard/mouse/gamepad counters with 4-corner placement and visibility toggle.
  - **Follow Pet Size + Custom Scaling**: Scales proportionally with the pet window by default (using geometric mean so square custom models stay balanced), with a snapping slider (`50%–180%`) to tune the ratio or unlock a fixed size.
  - **Intuitive Controls**: Left-click pill to toggle details, `Today | Buddies N` segmented tabs with wheel switching, whole-row buddy selection, clear hover highlights, and hand cursor feedback.
- **Stats & 42-Cell Keycap Calendar**:
  - Local SQLite WAL storage fully compatible with `%APPDATA%\com.ayangweb.BongoCat`.
  - 6×7 monthly heatmap calendar with spring-animated keycap hover effects, JSON export, safe backup restore, and two-step reset confirmation.
- **Buddy Relay & Emoji Reactions**:
  - Ed25519 WebSocket v2 protocol with heartbeat watchdog and immediate persisted blocking.
  - Bundled 3,333-emoji OpenMoji catalog across 9 categories, management/drag-reorder/batch-delete, card-shuffle pill notifications, `×N` rhythm combos, and a rounded floating emoji tray beneath the pet.
- **In-App Auto-Update**:
  - Checks `iocol/BongoCat-cnt` Releases directly (while keeping the official plugin catalog), supports 3- and 4-part versions and proxy fallback.
  - Streams the installer, verifies **SHA-256**, and upgrades silently via NSIS `/S /R` with automatic relaunch (plus a direct Release page link).
- **Custom Models & Plugins**: Supports Live2D `.moc3` model import (including upstream `v2.4.2` cross-hand key artwork binding) and the official plugin catalog.

---

## Download & Install

Grab the latest build from **[Releases](https://github.com/iocol/BongoCat-cnt/releases/latest)**:

- **`BongoCat-cnt_<version>_x64.exe` (recommended)**: Per-user zero-UAC installer; preserves `%APPDATA%\com.ayangweb.BongoCat` across upgrades and uninstalls.
- **`BongoCat-cnt_<version>_windows-x64.zip`**: Portable archive — extract and run.
- **`latest.json`**: In-app updater manifest with SHA-256 checksum.

> Requirements: Windows 10 / 11 (64-bit; ARM64 runs x64 under emulation).

---

## Self-Hosted Buddy Relay Server

The `server/` directory includes the matching v2 WebSocket relay server (Ed25519 challenge-response auth, friends/block sync, rhythm combo forwarding, and systemd scripts). See [`server/README.md`](server/README.md).

---

## Development & CI

- **Default branch**: `main` (`master` is kept as the legacy 2.x archive).
- **Versioning**: Follows upstream major/minor/patch with a 4th digit (e.g. `v2.4.2.1` on top of upstream `2.4.2`) to prevent tag collisions.
- **GitHub Actions (`.github/workflows/cnt-windows-ci.yml`)**:
  - `pull_request` (docs-only skipped): Runs unit tests and `clippy -D warnings`.
  - `workflow_dispatch`: Manual `fast-test` or full Fat LTO `release` build with uploaded artifacts.
  - `push` `v*` tag: Runs tests, builds `release`, generates `latest.json`, and publishes the GitHub Release.
- See [`FORK_ARCHITECTURE.md`](FORK_ARCHITECTURE.md) for crate isolation and upstream rebase notes.

---

## More Models

Browse and download community Live2D models at [`Awesome-BongoCat`](https://github.com/ayangweb/Awesome-BongoCat).

---

## Acknowledgements & License

- Built on [`ayangweb/BongoCat`](https://github.com/ayangweb/BongoCat).
- Inspired by [`MMmmmoko/Bongo-Cat-Mver`](https://github.com/MMmmmoko/Bongo-Cat-Mver).
- Licensed under the [Apache License 2.0](LICENSE).
