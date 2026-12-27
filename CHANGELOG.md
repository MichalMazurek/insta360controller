# Changelog

All notable changes to this project are documented in this file.

Starting with `2026.12.27`, releases use **CalVer** (`YYYY.MM.DD`, tagged as `vYYYY.MM.DD`).

## [2026.12.27] - 2026-12-27

### Added
- **Linux system tray & minimize-to-tray** (`src/tray.rs`) using Rune's native StatusNotifierItem (SNI) and `com.canonical.dbusmenu` backend (compatible with `quickshell`, KDE, Waybar, etc.):
  - Live-status 44×44 camera-lens tray icon: emerald when Virtual Camera is live, red with diagonal slash when Privacy Mode is on, off-white otherwise.
  - Left-click toggles showing/hiding the window (passing the Wayland XDG activation token when restoring focus).
  - Right-click menu synced before open with `Show/Hide Controller`, `Virtual Camera`, `Privacy Mode`, `Mute Microphone`, `Background` submenu (`None`, `Blur`, `Bokeh`, `Studio`, `Green`), and `Quit`.
  - **Minimize to Tray** button in the top-right header bar with hover tooltip.
- **Keep-running background lifecycle** in `src/main.rs` (`App::new(spec).keep_running().on_close(...)`) so closing the window hides it to the tray while camera capture, GPU background effects, and the virtual camera remain active. Headless `--snap` / `--video` runs skip tray creation.
- Switched versioning scheme to **CalVer** (`YYYY.MM.DD`).

## [0.1.0] - 2026-12-22

### Added
- **Native Rune GPU-rendered UI** for the Insta360 Link 2 (`2e1a:4c04`) on Linux without root access.
- **Low-latency live preview** via GStreamer `NV12` MJPEG pipeline (`queue max-size-buffers=1 leaky=downstream`) with `ffmpeg` fallback, floating resolution & FPS switcher (`4K`, `1080p60`, `720p60`), and PNG snapshot capture.
- **Hardware controls**: gimbal pan/tilt D-pad, center/home reset, zoom slider/pill, local JSON scene presets, Exposure EV, Auto/Manual Focus & White Balance (Kelvin), Brightness/Contrast/Saturation/Sharpness/Hue, Power-line frequency (50/60 Hz), HDR, filters, and PipeWire/PulseAudio microphone controls via `pactl`.
- **Camera modes**: AI Tracking, Whiteboard, Smart Whiteboard, DeskView (preserves 61-byte `XU1:0x02` record, waits past `0xff` transitions, explicitly tilts downward and restores PTZ on exit), Auto Framing, and Overhead.
- **GPU background matting** using embedded Robust Video Matting (`rvm_mobilenetv3_fp32.onnx`, 512×288) over `ort` WebGPU/Vulkan with `PreferredLayout::NCHW` (matching CPU FP32 reference at `MAE = 0.0000`), async inference thread, and parallel integer NV12 compositing (~3.4 ms/frame at 1080p).
- **Direct `v4l2loopback` virtual camera output** (`src/vcam.rs`) streaming post-effect `YUYV` (with `NV12` fallback) frames for Meet, Zoom, Slack, Discord, Firefox, and OBS, plus one-click `pkexec modprobe` setup.
- **Read-only USB / UVC debug tab** scanning Extension Units 9–11 with command log.
- **Hover tooltips** above the bottom-right toolbar buttons (`Virtual Camera`, `Privacy`, `Snapshot`, `USB Debug`).
- **Demo video & screenshots** in `docs/screenshots/` and the `v0.1.0` GitHub release.

### Fixed
- **Privacy mode toggle-off** on Link 2 FW `v3.2.7.8_build2`: `XU2:0x0f` is write-only (stale `GET_CUR` readbacks) and previously left `byte[0] = 0x02` set when turning privacy off; now sends `[0x00, 0x00]` and restores saved `(pan, tilt, zoom, video_mode)`.

[2026.12.27]: https://github.com/MichalMazurek/insta360controller/compare/v0.1.0...v2026.12.27
[0.1.0]: https://github.com/MichalMazurek/insta360controller/releases/tag/v0.1.0
