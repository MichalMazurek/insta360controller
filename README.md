# insta360controller

A native, GPU-rendered Linux desktop controller for the **Insta360 Link 2** webcam, built in Rust with [`anomalyco/rune`](https://github.com/anomalyco/rune) and direct V4L2 + UVC Extension Unit (`UVCIOC_CTRL_QUERY`) control — no root required (just standard `video` group access).

## Demo Video

[![Watch the insta360controller demo video](docs/screenshots/promo-poster.png)](https://github.com/MichalMazurek/insta360controller/releases/download/v0.1.0/insta360controller-promo.mp4)

[▶ Watch / Download `insta360controller-promo.mp4`](https://github.com/MichalMazurek/insta360controller/releases/download/v0.1.0/insta360controller-promo.mp4) (1080p, 24s, 4.5 MB — hosted on the [`v0.1.0` release](https://github.com/MichalMazurek/insta360controller/releases/tag/v0.1.0)).

## Screenshots

### View Controls, Presets & Resolution Popup
![View controls and resolution popup](docs/screenshots/view-controls.png)

### Effects, Focus/WB & GPU Background Matting
![Effects, focus, white balance, and GPU background controls](docs/screenshots/effects-and-background.png)

### USB / UVC Read-Only Debug Inspector
![USB/UVC read-only debug inspector](docs/screenshots/usb-debug.png)

## Features

- **Low-latency live preview** — GStreamer `NV12` MJPEG pipeline (`queue max-size-buffers=1 leaky=downstream`) with an `ffmpeg` fallback, floating resolution & FPS switcher (`4K`, `1080p60`, `720p60`), and PNG snapshot capture.
- **Gimbal, zoom & presets** — Pan/tilt D-pad, center/home reset, zoom pill/slider, and local scene presets stored in `~/.config/insta360controller/presets.json`.
- **Camera modes** — AI Tracking, Whiteboard, Smart Whiteboard, DeskView, Auto Framing, and Overhead.
  - DeskView handles firmware `v3.2.7.8_build2` quirks cleanly: preserves the 61-byte `XU1:0x02` record, waits past `0xff` transition states, explicitly tilts `V4L2_CID_TILT_ABSOLUTE` (selectable `-30°` / `-45°` / `-60°` / `-75°`), and restores the previous pan/tilt/zoom on exit.
- **GPU background effects** — Hair-accurate temporal matting using [Robust Video Matting](https://github.com/PeterL1n/RobustVideoMatting) (`rvm_mobilenetv3_fp32.onnx`, 512×288) on `ort` WebGPU/Vulkan (`PreferredLayout::NCHW`):
  - Modes: `None`, `Blur`, `Bokeh`, `Studio`, `Green`, and custom `Image +` (via `zenity` + `ffmpeg`).
  - Runs inference asynchronously on a dedicated thread so 1080p60 preview never stalls on GPU readback.
  - Parallel integer bilinear NV12 compositing with L1-resident 1/8-res blur planes (~3.4 ms/frame at 1080p).
  - Automatically disabled if no supported WebGPU/Vulkan GPU is available.
- **Virtual camera (`v4l2loopback`)** — Streams the processed feed (including background effects) directly to a `v4l2loopback` output device (`YUYV`, with `NV12` fallback) so Meet, Zoom, Slack, Discord, Firefox, and OBS can use it while the controller is running.
  - Auto-starts on launch if a `v4l2loopback` device is already present; otherwise offers a one-click `pkexec modprobe` setup button in the **Effects** tab / bottom toolbar.
- **Image, focus, white balance & filters** — Exposure EV, Auto/Manual Focus slider, Auto/Manual White Balance (Kelvin slider), Brightness, Contrast, Saturation, Sharpness, Hue, Power-line frequency (50/60 Hz), HDR toggle, and filter grid.
- **Microphone & audio** — PipeWire/PulseAudio mute and volume control via `pactl`, plus camera audio capture mode & noise reduction controls.
- **USB / UVC debug tab** — Read-only Extension Unit scanner (`GET_LEN`, `GET_INFO`, `GET_CUR` for units 9–11) and command log.
- **System tray & minimize-to-tray** — Native Linux StatusNotifierItem (`com.canonical.dbusmenu`) tray icon with live color indicator (emerald when Virtual Camera is live, red when Privacy Mode is on), click-to-toggle window, quick-toggle menu, and a **Minimize to Tray** header button. Closing the window hides it while camera, background effects, and virtual camera keep running.

## Safety

This app intentionally avoids risky camera operations:
- No firmware flashing, DFU, MSC mode switching, or factory reboots.
- Never writes to `XU2:0x1c` (contains device ID metadata).
- The USB/UVC debug inspector is strictly read-only.

## Requirements (Linux)

- **Rust** `1.99.1` (pinned via `rust-toolchain.toml`)
- **Runtime tools**
  - `gstreamer` (`gst-launch-1.0` with `v4l2src`, `jpegdec`, `videoconvert`) — recommended for lowest latency
  - `ffmpeg` — used as capture fallback and to decode custom background images
  - `pactl` (PipeWire/PulseAudio) — microphone mute/volume control
  - `zenity` — file dialog for custom background images
  - `v4l2loopback` kernel module (optional) — required for virtual camera output
  - Vulkan / WebGPU-capable GPU driver — required for background effects
- **Permissions** — read/write access to your camera's `/dev/video*` node (typically by being in the `video` group).

## Build & Run

```bash
cargo build --release
./target/release/insta360controller
```

`build.rs` sets `-Wl,-rpath,$ORIGIN` on Linux so the binary automatically loads `libwebgpu_dawn.so` copied next to `target/release/insta360controller`.

### Virtual Camera Setup (optional)

```bash
sudo modprobe v4l2loopback video_nr=10 card_label="Insta360 Link 2 Virtual" exclusive_caps=1
```

To persist across reboots, add `v4l2loopback` to `/etc/modules-load.d/v4l2loopback.conf` and:

```text
options v4l2loopback video_nr=10 card_label="Insta360 Link 2 Virtual" exclusive_caps=1
```

to `/etc/modprobe.d/v4l2loopback.conf`. When loaded, select **`Insta360 Link 2 Virtual`** as the camera in your video app.

### Tests

```bash
# Runs WebGPU NCHW RVM warmup and 1080p compositing benchmark (requires a supported GPU)
cargo test --release rvm_gpu_1080p_works_and_is_fast -- --nocapture

# Runs NV12 -> YUYV virtual camera conversion tests
cargo test --release vcam
```

### UI Demo Scenes

You can preview individual tabs without a camera attached using Rune's scene support (`view-popup`, `effects`, `debug` defined in `src/main.rs`).

## Architecture

| File | Responsibility |
| --- | --- |
| `src/main.rs` | Rune app entry point and demo scene definitions |
| `src/ui.rs` | UI layout, state management, floating popups, and controls |
| `src/theme.rs` / `src/icons.rs` | Dark charcoal palette and custom SVG icons |
| `src/camera.rs` | V4L2 & `UVCIOC_CTRL_QUERY` driver thread, DeskView PTZ save/restore, read-only XU inspector |
| `src/video.rs` | Low-latency GStreamer/ffmpeg `NV12` capture loop and persistent GPU frame pusher |
| `src/background.rs` | Async `ort` WebGPU (`PreferredLayout::NCHW`) RVM engine and parallel integer NV12 compositor |
| `src/vcam.rs` | Direct `v4l2loopback` V4L2 output writer (`YUYV` / `NV12`) and device discovery |
| `src/tray.rs` | Native Linux StatusNotifierItem tray icon, live menu sync, and window hide/show |
| `src/audio.rs` | PipeWire/PulseAudio Insta360 microphone discovery and control |
| `src/presets.rs` | Local JSON preset persistence |
| `src/types.rs` | Shared enums, structs, and worker commands/events |

## Technical Notes

- **WebGPU `NHWC` vs `NCHW`:** On Linux Dawn/Vulkan, ONNX Runtime (`ort 2.0.0-rc.15`) defaults the WebGPU execution provider to `NHWC`, which produced corrupted/inverted masks (`MAE ≈ 0.50`, `max_err = 1.0`) for both RVM and MODNet. Setting `PreferredLayout::NCHW` matches the CPU FP32 reference (`MAE = 0.0000`, `max_err = 0.0000`).
- **Hardware tested:** Insta360 Link 2 (`2e1a:4c04`, firmware `v3.2.7.8_build2`) on Linux (NVIDIA RTX 5090, Vulkan 1.4).

## Versioning & Changelog

This project uses **CalVer** (`YYYY.MM.DD`, tagged as `vYYYY.MM.DD`). See [CHANGELOG.md](CHANGELOG.md) for release notes.

## License & Credits

- Application source code: **MIT** (see `Cargo.toml`).
- Bundled matting model [`assets/models/rvm_mobilenetv3_fp32.onnx`](assets/models/rvm_mobilenetv3_fp32.onnx): from **[PeterL1n/RobustVideoMatting](https://github.com/PeterL1n/RobustVideoMatting)**, licensed under **GPL-3.0**. Note the GPL-3.0 terms if redistributing builds that embed the model weights.
- Built with **[anomalyco/rune](https://github.com/anomalyco/rune)** and **[pykeio/ort](https://github.com/pykeio/ort)**.
