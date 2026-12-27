use crate::camera::CameraHandle;
use crate::icons;
use crate::presets;
use crate::theme::{self, c, ts, ts_mono};
use crate::tray::{TrayHandle, TraySnapshot};
use crate::types::*;
use crate::vcam::{MODPROBE_HINT, VcamStatus};
use crate::video::VideoCapture;
use rune::{Align, Cx, El, Icon, ScrollSpec, Side, SurfaceFit, Waker, col, el, icon, row, text};

const W_REG: f32 = 400.0;
const W_MED: f32 = 500.0;
const W_SEMI: f32 = 600.0;
const W_BOLD: f32 = 700.0;
use rune_kit::{ControlSize, Placement, Slider, Tooltip};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct AppState {
    pub cam: CameraSnapshot,
    pub video: VideoCapture,
    pub worker: Option<CameraHandle>,
    pub active_tab: SidebarTab,
    pub show_format_popup: bool,
    pub show_more_image: bool,
    pub selected_width: u32,
    pub selected_height: u32,
    pub selected_fps: u32,
    pub presets: Vec<Preset>,
    pub xu_scan_unit: u8,
    pub xu_entries: Vec<XuScanEntry>,
    pub logs: Vec<LogEntry>,
    pub status_toast: Option<String>,
    pub headless_mode: bool,
    pub bg_effect: BackgroundEffect,
    pub bg_image_name: Option<String>,
    pub gpu_available: bool,
    pub gpu_label: String,
    pub vcam: VcamStatus,
    pub hovered_btn: Option<&'static str>,
    pub app_handle: Option<rune::AppHandle<AppState>>,
    pub tray: Option<TrayHandle>,
    pub pending_bg_image: std::sync::Arc<std::sync::Mutex<Option<Option<std::path::PathBuf>>>>,
    pub waker: Option<Waker>,
}

impl AppState {
    pub fn new() -> Self {
        let headless_mode = std::env::args().any(|a| {
            matches!(a.as_str(), "--snap" | "--frames" | "--tree" | "--strip" | "--trace" | "--video")
        });
        Self {
            cam: CameraSnapshot::default(),
            video: VideoCapture::new(),
            worker: None,
            active_tab: SidebarTab::View,
            show_format_popup: false,
            show_more_image: false,
            selected_width: 1920,
            selected_height: 1080,
            selected_fps: 30,
            presets: presets::load_presets(),
            xu_scan_unit: 9,
            xu_entries: Vec::new(),
            logs: Vec::new(),
            status_toast: None,
            headless_mode,
            bg_effect: BackgroundEffect::None,
            bg_image_name: None,
            gpu_available: false,
            gpu_label: "Checking GPU…".into(),
            vcam: VcamStatus::default(),
            hovered_btn: None,
            app_handle: None,
            tray: None,
            pending_bg_image: std::sync::Arc::new(std::sync::Mutex::new(None)),
            waker: None,
        }
    }

    pub fn toggle_vcam(&mut self) {
        let st = self.video.vcam.status();
        if st.active {
            self.video.vcam.stop();
            self.vcam = self.video.vcam.status();
            self.status_toast = Some("Virtual camera stopped".into());
        } else if self.video.vcam.probe() {
            match self.video.vcam.start() {
                Ok(()) => {
                    self.vcam = self.video.vcam.status();
                    let dev = self.vcam.device_path.as_deref().unwrap_or("/dev/video10");
                    self.status_toast = Some(format!("Virtual cam live on {dev}"));
                }
                Err(e) => {
                    self.vcam = self.video.vcam.status();
                    self.status_toast = Some(format!("Virtual cam: {e}"));
                }
            }
        } else if !st.loading_module {
            let waker = self.waker.clone();
            self.status_toast = Some("Requesting permission to load v4l2loopback…".into());
            self.video.vcam.load_module_async(move |_res| {
                if let Some(w) = waker {
                    w();
                }
            });
            self.vcam = self.video.vcam.status();
        }
    }

    pub fn toggle_privacy(&mut self) {
        let next = !self.cam.privacy_mode;
        self.cam.privacy_mode = next;
        self.status_toast = Some(if next { "Privacy enabled" } else { "Privacy disabled" }.into());
        self.send(WorkerCommand::SetPrivacy(next));
        let vis = self.app_handle.as_ref().map(|h| h.is_visible()).unwrap_or(true);
        self.sync_tray(vis);
    }

    pub fn toggle_mic_mute(&mut self) {
        let next = !self.cam.mic_muted;
        self.cam.mic_muted = next;
        self.send(WorkerCommand::SetMicMute(next));
        let vis = self.app_handle.as_ref().map(|h| h.is_visible()).unwrap_or(true);
        self.sync_tray(vis);
    }

    pub fn sync_tray(&self, visible: bool) {
        if let Some(ref tray) = self.tray {
            tray.sync(TraySnapshot {
                visible,
                connected: self.cam.connected,
                vcam_active: self.vcam.active,
                privacy_mode: self.cam.privacy_mode,
                mic_muted: self.cam.mic_muted,
                gpu_available: self.gpu_available,
                bg_effect: self.bg_effect,
            });
        }
    }

    pub fn set_bg_effect(&mut self, effect: BackgroundEffect) {
        if !self.gpu_available {
            return;
        }
        self.bg_effect = effect;
        if let Ok(mut cfg) = self.video.bg_config.lock() {
            cfg.effect = effect;
        }
        self.status_toast = Some(format!("Background: {}", effect.label()));
        let vis = self.app_handle.as_ref().map(|h| h.is_visible()).unwrap_or(true);
        self.sync_tray(vis);
    }

    pub fn send(&self, cmd: WorkerCommand) {
        if let Some(ref w) = self.worker {
            w.send(cmd);
        }
    }

    pub fn available_formats(&self) -> Vec<CaptureFormat> {
        self.cam
            .info
            .as_ref()
            .map(|i| i.formats.clone())
            .filter(|f| !f.is_empty())
            .unwrap_or_else(|| {
                vec![
                    CaptureFormat { width: 3840, height: 2160, fps_options: vec![30, 25, 24] },
                    CaptureFormat { width: 1920, height: 1080, fps_options: vec![60, 50, 30, 25, 24] },
                    CaptureFormat { width: 1280, height: 720, fps_options: vec![60, 50, 30, 25, 24] },
                ]
            })
    }

    pub fn current_format_label(&self) -> String {
        let short = match (self.selected_width, self.selected_height) {
            (3840, 2160) => "4K".to_string(),
            (1920, 1080) => "1080p".to_string(),
            (1920, 1440) => "1440p".to_string(),
            (1280, 720) => "720p".to_string(),
            (1280, 960) => "960p".to_string(),
            (w, h) => format!("{w}×{h}"),
        };
        format!("{short}{}", self.selected_fps)
    }

    pub fn start_stream_if_ready(&mut self) {
        if self.headless_mode {
            return;
        }
        if let Some(ref info) = self.cam.info {
            let path = info.video_path.clone();
            self.video.start(&path, self.selected_width, self.selected_height, self.selected_fps);
        }
    }

    pub fn set_resolution(&mut self, w: u32, h: u32) {
        let fmts = self.available_formats();
        let fps = fmts
            .iter()
            .find(|f| f.width == w && f.height == h)
            .map(|f| {
                if f.fps_options.contains(&self.selected_fps) {
                    self.selected_fps
                } else {
                    f.fps_options.first().copied().unwrap_or(30)
                }
            })
            .unwrap_or(30);
        self.selected_width = w;
        self.selected_height = h;
        self.selected_fps = fps;
        self.status_toast = Some(format!("Switched to {}", self.current_format_label()));
        self.start_stream_if_ready();
    }

    pub fn set_fps(&mut self, fps: u32) {
        self.selected_fps = fps;
        self.status_toast = Some(format!("Switched to {}", self.current_format_label()));
        self.start_stream_if_ready();
    }

    pub fn save_preset(&mut self) {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(self.presets.len() as u64 + 1);
        let idx = self.presets.len() + 1;
        let preset = Preset {
            id,
            name: format!("Scene {idx}"),
            pan: self.cam.pan,
            tilt: self.cam.tilt,
            zoom: self.cam.zoom,
            video_mode: self.cam.video_mode,
            auto_focus: self.cam.auto_focus,
            focus: self.cam.focus,
            auto_wb: self.cam.auto_wb,
            wb_temp: self.cam.wb_temp,
        };
        self.presets.push(preset);
        presets::save_presets(&self.presets);
        self.status_toast = Some(format!("Saved Scene {idx}"));
    }

    pub fn delete_preset(&mut self, id: u64) {
        self.presets.retain(|p| p.id != id);
        presets::save_presets(&self.presets);
    }

    pub fn setup_demo_scene(&mut self, tab: SidebarTab, show_popup: bool) {
        self.active_tab = tab;
        self.show_format_popup = show_popup;
        self.cam.connected = true;
        self.cam.info = Some(CameraInfo {
            video_path: "/dev/video0".to_string(),
            vendor_id: 0x2e1a,
            product_id: 0x4c04,
            product_name: "Insta360 Link 2".to_string(),
            firmware: "v3.2.7.8_build2".to_string(),
            serial: "DEMO00000000".to_string(),
            unit_ids: UvcUnitIds::default(),
            formats: vec![
                CaptureFormat { width: 3840, height: 2160, fps_options: vec![30, 25, 24] },
                CaptureFormat { width: 1920, height: 1080, fps_options: vec![60, 50, 30, 25, 24] },
                CaptureFormat { width: 1280, height: 720, fps_options: vec![60, 50, 30, 25, 24] },
            ],
        });
        self.cam.pan = -56160;
        self.cam.tilt = -21960;
        self.cam.zoom = 100;
        self.cam.extend_bits = 1 << (ExtendFunction::Hdr as u8);
        self.cam.video_mode = VideoMode::AutoTracking;
        self.cam.mic_source = Some("alsa_input.usb-Insta360_Insta360_Link_2-02.mono-fallback".into());
        self.cam.mic_muted = false;
        self.cam.mic_volume_pct = 85;
        self.presets = vec![
            Preset {
                id: 1,
                name: "Desk Front".into(),
                pan: 0,
                tilt: 0,
                zoom: 100,
                video_mode: VideoMode::Normal,
                auto_focus: true,
                focus: 50,
                auto_wb: true,
                wb_temp: 5500,
            },
            Preset {
                id: 2,
                name: "Close-up".into(),
                pan: 0,
                tilt: -7200,
                zoom: 180,
                video_mode: VideoMode::Normal,
                auto_focus: false,
                focus: 72,
                auto_wb: false,
                wb_temp: 4800,
            },
        ];
        self.xu_entries = vec![
            XuScanEntry {
                unit: 9,
                selector: 0x02,
                len: 61,
                info: Some(0x03),
                hex_preview: "00 00 00 00 00 00 00 00 …".into(),
                ascii_preview: "VideoMode (RW)".into(),
            },
            XuScanEntry {
                unit: 9,
                selector: 0x09,
                len: 2,
                info: Some(0x03),
                hex_preview: "00 00".into(),
                ascii_preview: "EV Compensation".into(),
            },
            XuScanEntry {
                unit: 9,
                selector: 0x1a,
                len: 8,
                info: Some(0x03),
                hex_preview: "38 aa ff ff a0 24 ff ff".into(),
                ascii_preview: "PanTilt Abs".into(),
            },
            XuScanEntry {
                unit: 9,
                selector: 0x1b,
                len: 2,
                info: Some(0x03),
                hex_preview: "d4 0b".into(),
                ascii_preview: "ExtendFuncs".into(),
            },
        ];
        self.logs = vec![
            LogEntry {
                timestamp: "23:45:01".into(),
                target: "USB".into(),
                message: "Connected Insta360 Link 2 (2e1a:4c04) FW v3.2.7.8_build2".into(),
                is_error: false,
            },
            LogEntry {
                timestamp: "23:45:02".into(),
                target: "XU1:02".into(),
                message: "OK  mode=AI Tracking".into(),
                is_error: false,
            },
        ];
        self.video.push_headless_preview(true);
        self.gpu_available = true;
        self.gpu_label = "GPU (WebGPU / Vulkan)".into();
        self.bg_effect = BackgroundEffect::SoftBlur;
        self.vcam = VcamStatus {
            device_found: true,
            active: true,
            loading_module: false,
            device_path: Some("/dev/video10".into()),
            card_label: Some("Insta360 Link 2 Virtual".into()),
            pixel_fmt: "YUYV".into(),
            width: 1920,
            height: 1080,
            error: None,
        };
    }
}

pub fn setup(s: &mut AppState, waker: Waker) {
    s.video.set_waker(waker.clone());
    s.waker = Some(waker.clone());
    if s.headless_mode {
        return;
    }
    s.video.vcam.try_auto_start();
    s.vcam = s.video.vcam.status();
    let worker = CameraHandle::spawn(waker);
    s.worker = Some(worker);
}

pub fn poll(s: &mut AppState, _dt: f64, _tx: &mut rune::Tx) -> bool {
    let mut changed = false;
    if !s.headless_mode {
        if let Ok(st) = s.video.gpu_status.lock() {
            if st.available != s.gpu_available || st.label != s.gpu_label {
                s.gpu_available = st.available;
                s.gpu_label = st.label.clone();
                changed = true;
            }
        }
        let vst = s.video.vcam.status();
        if vst.active != s.vcam.active
            || vst.device_found != s.vcam.device_found
            || vst.loading_module != s.vcam.loading_module
            || vst.device_path != s.vcam.device_path
            || vst.card_label != s.vcam.card_label
            || vst.pixel_fmt != s.vcam.pixel_fmt
            || vst.width != s.vcam.width
            || vst.height != s.vcam.height
            || vst.error != s.vcam.error
        {
            if vst.active && !s.vcam.active {
                let dev = vst.device_path.as_deref().unwrap_or("/dev/video10");
                s.status_toast = Some(format!("Virtual cam live on {dev}"));
            } else if let Some(ref e) = vst.error {
                if s.vcam.error.as_deref() != Some(e.as_str()) {
                    s.status_toast = Some(format!("Virtual cam: {e}"));
                }
            }
            s.vcam = vst;
            changed = true;
        }
    }
    let picked_opt = s
        .pending_bg_image
        .lock()
        .ok()
        .and_then(|mut g| g.take());
    if let Some(Some(path)) = picked_opt {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "image".into());
        if let Ok(mut cfg) = s.video.bg_config.lock() {
            cfg.custom_image = Some(path);
            cfg.effect = BackgroundEffect::CustomImage;
        }
        s.bg_image_name = Some(name.clone());
        s.bg_effect = BackgroundEffect::CustomImage;
        s.status_toast = Some(format!("Background: {name}"));
        changed = true;
    }
    let events = s.worker.as_ref().map(|w| w.drain_events()).unwrap_or_default();
    for evt in events {
        changed = true;
        match evt {
            WorkerEvent::State(snap) => {
                let was_connected = s.cam.connected;
                let prev_mode = s.cam.video_mode;
                let prev_dv_tilt = s.cam.deskview_tilt_deg;
                s.cam = snap;
                if prev_dv_tilt != -45 && s.cam.deskview_tilt_deg == -45 {
                    s.cam.deskview_tilt_deg = prev_dv_tilt;
                }
                if s.cam.video_mode != prev_mode {
                    s.status_toast = Some(format!("Mode: {}", s.cam.video_mode.label()));
                }
                if s.cam.connected && !was_connected {
                    s.start_stream_if_ready();
                }
            }
            WorkerEvent::XuScan { unit, entries } => {
                s.xu_scan_unit = unit;
                s.xu_entries = entries;
            }
            WorkerEvent::Log(entry) => {
                if entry.is_error && entry.target == "XU1:02" {
                    s.status_toast = Some(entry.message.clone());
                }
                s.logs.insert(0, entry);
                s.logs.truncate(80);
            }
        }
    }
    if !s.headless_mode {
        let vis = s.app_handle.as_ref().map(|h| h.is_visible()).unwrap_or(true);
        s.sync_tray(vis);
    }
    changed
}

pub fn view(s: &AppState, _cx: &mut Cx<AppState>) -> El {
    let p = theme::palette();
    let k = theme::kit();

    let main_col = col()
        .key("main-col")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .fill(p.bg)
        .child(header_bar(s, &p))
        .child(video_stage(s, &p))
        .child(bottom_bar(s, &p));

    let sidebar = sidebar_panel(s, &p, &k);

    let mut root = row()
        .key("app-root")
        .w_full()
        .h_full()
        .fill(p.bg)
        .child(main_col)
        .child(el().w(1.0).h_full().fill(p.border))
        .child(sidebar);

    if s.show_format_popup {
        root = root.child(
            el().key("format-popup-backdrop")
                .w_full()
                .h_full()
                .absolute(0.0, 0.0)
                .on_press(|s: &mut AppState| s.show_format_popup = false),
        );
        root = root.child(format_popup(s, &p));
    }

    if let Some(key) = s.hovered_btn {
        let tip_text = match key {
            "vcam-btn" => {
                if s.vcam.active {
                    "Stop Virtual Camera"
                } else if s.vcam.device_found {
                    "Start Virtual Camera"
                } else {
                    "Enable Virtual Camera"
                }
            }
            "privacy-btn" => {
                if s.cam.privacy_mode {
                    "Disable Privacy Mode"
                } else {
                    "Enable Privacy Mode"
                }
            }
            "snapshot-btn" => "Save Snapshot (PNG)",
            "usb-debug-btn" => "USB / UVC Debug",
            "tray-hide-btn" => "Minimize to Tray",
            _ => "",
        };
        if !tip_text.is_empty() {
            let placement = if key == "tray-hide-btn" {
                Placement::Bottom
            } else {
                Placement::Top
            };
            let mut tip_layer = Vec::new();
            Tooltip::new(format!("{key}-tip"))
                .anchor_key(key)
                .placement(placement)
                .gutter(8.0)
                .open(true)
                .label(tip_text)
                .build_overlay(&k, &mut tip_layer);
            root = root.children(tip_layer);
        }
    }

    root
}

fn header_bar(s: &AppState, p: &theme::Palette) -> El {
    let status_dot_color = if s.cam.connected { p.accent } else { p.danger };
    let status_label = if s.cam.connected { "Connected" } else { "Disconnected" };
    let fw = s
        .cam
        .info
        .as_ref()
        .map(|i| i.firmware.as_str())
        .unwrap_or("—");

    let mut left = row()
        .items_center()
        .gap(10.0)
        .child(text("Insta360 Link Controller").font(ts(13.0, W_SEMI)).color(p.text))
        .child(
            row()
                .items_center()
                .gap(5.0)
                .px(8.0)
                .py(2.0)
                .radius(10.0)
                .fill(p.card)
                .border(1.0, p.border)
                .child(el().size(6.0, 6.0).radius(3.0).fill(status_dot_color))
                .child(text(status_label).font(ts(10.5, W_MED)).color(p.text_dim)),
        );

    if s.cam.connected {
        left = left.child(
            text(fw)
                .font(ts_mono(10.0))
                .color(p.text_muted),
        );
    }

    let mut right = row().items_center().gap(8.0);
    if let Some(ref toast) = s.status_toast {
        right = right.child(
            el().px(9.0)
                .py(3.0)
                .radius(8.0)
                .fill(p.accent_soft)
                .border(1.0, p.accent)
                .child(text(toast.as_str()).font(ts(10.5, W_MED)).color(p.accent)),
        );
    }

    if s.tray.is_some() || s.headless_mode {
        right = right.child(
            el().key("tray-hide-btn")
                .role("button")
                .label("Minimize to tray")
                .focusable(true)
                .size(28.0, 28.0)
                .radius(7.0)
                .fill(p.card)
                .border(1.0, p.border)
                .center()
                .on_hover_change(|s: &mut AppState, on, _| {
                    if on {
                        s.hovered_btn = Some("tray-hide-btn");
                    } else if s.hovered_btn == Some("tray-hide-btn") {
                        s.hovered_btn = None;
                    }
                })
                .on_press(|s: &mut AppState| {
                    if let Some(ref h) = s.app_handle {
                        h.hide();
                        s.sync_tray(false);
                    }
                })
                .child(icon(&icons::TRAY_HIDE, 14.0).color(p.text_dim)),
        );
    }

    row()
        .key("header-bar")
        .w_full()
        .h(40.0)
        .px(16.0)
        .items_center()
        .justify_between()
        .fill(p.panel)
        .child(left)
        .child(right)
}

fn video_stage(s: &AppState, p: &theme::Palette) -> El {
    let hdr_on = s.cam.ext_enabled(ExtendFunction::Hdr);
    let mut badges_left = row().items_center().gap(6.0);
    if hdr_on {
        badges_left = badges_left.child(
            el().px(6.0)
                .py(2.0)
                .radius(4.0)
                .fill(c("#FFFFFF"))
                .child(text("HDR").font(ts(9.5, W_BOLD)).color(c("#111315"))),
        );
    }
    if s.cam.video_mode != VideoMode::Normal {
        badges_left = badges_left.child(
            el().px(8.0)
                .py(2.0)
                .radius(4.0)
                .fill(p.accent_soft)
                .border(1.0, p.accent)
                .child(
                    text(s.cam.video_mode.label())
                        .font(ts(10.0, W_SEMI))
                        .color(p.accent),
                ),
        );
    }
    if s.cam.privacy_mode {
        badges_left = badges_left.child(
            el().px(8.0)
                .py(2.0)
                .radius(4.0)
                .fill(p.danger_soft)
                .border(1.0, p.danger)
                .child(text("Privacy On").font(ts(10.0, W_SEMI)).color(p.danger)),
        );
    }
    if s.vcam.active {
        let dev_tag = s
            .vcam
            .device_path
            .as_deref()
            .and_then(|d| d.rsplit('/').next())
            .unwrap_or("VCam");
        badges_left = badges_left.child(
            el().px(8.0)
                .py(2.0)
                .radius(4.0)
                .fill(p.accent_soft)
                .border(1.0, p.accent)
                .child(
                    text(format!("VCam · {dev_tag}"))
                        .font(ts(10.0, W_SEMI))
                        .color(p.accent),
                ),
        );
    }

    let badge_right = el()
        .px(8.0)
        .py(3.0)
        .radius(6.0)
        .fill(c("#141517CC"))
        .child(
            text(format!(
                "{}×{} · {} fps",
                s.selected_width, s.selected_height, s.selected_fps
            ))
            .font(ts_mono(10.0))
            .color(p.text_dim),
        );

    let video_frame = el()
        .key("video-viewport")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .radius(10.0)
        .clip_rounded(10.0)
        .fill(p.black)
        .border(1.0, p.border)
        .child(el().w_full().h_full().native_surface(&s.video.surface, SurfaceFit::Fit))
        .child(
            row()
                .w_full()
                .px(12.0)
                .pt(12.0)
                .justify_between()
                .items_center()
                .absolute(0.0, 0.0)
                .child(badges_left)
                .child(badge_right),
        );

    col()
        .key("video-stage")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(14.0)
        .pt(12.0)
        .pb(6.0)
        .child(video_frame)
}

fn bottom_bar(s: &AppState, p: &theme::Palette) -> El {
    let mic_muted = s.cam.mic_muted;
    let mic_btn = el()
        .key("mic-toggle")
        .role("button")
        .label(if mic_muted { "Unmute microphone" } else { "Mute microphone" })
        .focusable(true)
        .h(38.0)
        .px(12.0)
        .radius(10.0)
        .fill(if mic_muted { p.danger_soft } else { p.card })
        .border(1.0, if mic_muted { p.danger } else { p.border })
        .center()
        .gap(6.0)
        .on_press(|s: &mut AppState| {
            let next = !s.cam.mic_muted;
            s.cam.mic_muted = next;
            s.status_toast = Some(if next { "Mic muted" } else { "Mic unmuted" }.into());
            s.send(WorkerCommand::SetMicMute(next));
        })
        .child(
            icon(if mic_muted { &icons::MIC_OFF } else { &icons::MIC_ON }, 17.0)
                .color(if mic_muted { p.danger } else { p.accent }),
        )
        .child(
            text(if mic_muted { "Muted" } else { "Mic On" })
                .font(ts(11.0, W_MED))
                .color(if mic_muted { p.danger } else { p.text }),
        );

    let res_btn = el()
        .key("format-btn")
        .role("button")
        .label("Change resolution and frame rate")
        .focusable(true)
        .h(38.0)
        .px(12.0)
        .radius(10.0)
        .fill(if s.show_format_popup { p.accent_soft } else { p.card })
        .border(1.0, if s.show_format_popup { p.accent } else { p.border })
        .center()
        .gap(7.0)
        .on_press(|s: &mut AppState| {
            s.show_format_popup = !s.show_format_popup;
        })
        .child(
            icon(&icons::VIDEO_CAM, 16.0)
                .color(if s.show_format_popup { p.accent } else { p.text_dim }),
        )
        .child(text(s.current_format_label()).font(ts(11.5, W_MED)).color(p.text))
        .child(icon(&icons::CHEV_UP, 12.0).color(p.text_muted));

    let left_group = row().items_center().gap(8.0).child(mic_btn).child(res_btn);

    let center_modes = row()
        .items_center()
        .gap(18.0)
        .child(mode_circle_btn(
            "mode-ai",
            "AI Tracking",
            &icons::AI_TRACK,
            s.cam.video_mode == VideoMode::AutoTracking,
            VideoMode::AutoTracking,
            p,
        ))
        .child(mode_circle_btn(
            "mode-wb",
            "Whiteboard",
            &icons::WHITEBOARD,
            s.cam.video_mode == VideoMode::WhiteBoard,
            VideoMode::WhiteBoard,
            p,
        ))
        .child(mode_circle_btn(
            "mode-swb",
            "Smart WB",
            &icons::SMART_WB,
            s.cam.video_mode == VideoMode::SmartWhiteBoard,
            VideoMode::SmartWhiteBoard,
            p,
        ))
        .child(mode_circle_btn(
            "mode-desk",
            "DeskView",
            &icons::DESK_VIEW,
            s.cam.video_mode == VideoMode::DeskView,
            VideoMode::DeskView,
            p,
        ));

    let privacy_btn = el()
        .key("privacy-btn")
        .role("button")
        .label("Toggle privacy mode")
        .focusable(true)
        .size(36.0, 36.0)
        .radius(18.0)
        .fill(if s.cam.privacy_mode { p.danger_soft } else { p.card })
        .border(1.0, if s.cam.privacy_mode { p.danger } else { p.border })
        .center()
        .on_hover_change(|s: &mut AppState, on, _| {
            if on {
                s.hovered_btn = Some("privacy-btn");
            } else if s.hovered_btn == Some("privacy-btn") {
                s.hovered_btn = None;
            }
        })
        .on_press(|s: &mut AppState| s.toggle_privacy())
        .child(
            icon(&icons::PRIVACY, 16.0)
                .color(if s.cam.privacy_mode { p.danger } else { p.text_dim }),
        );

    let snap_btn = el()
        .key("snapshot-btn")
        .role("button")
        .label("Save snapshot")
        .focusable(true)
        .size(36.0, 36.0)
        .radius(18.0)
        .fill(p.card)
        .border(1.0, p.border)
        .center()
        .on_hover_change(|s: &mut AppState, on, _| {
            if on {
                s.hovered_btn = Some("snapshot-btn");
            } else if s.hovered_btn == Some("snapshot-btn") {
                s.hovered_btn = None;
            }
        })
        .on_press(|s: &mut AppState| {
            match s.video.save_snapshot() {
                Ok(path) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "snapshot.png".into());
                    s.status_toast = Some(format!("Saved {name}"));
                }
                Err(e) => {
                    s.status_toast = Some(format!("Snapshot failed: {e}"));
                }
            }
        })
        .child(icon(&icons::SNAPSHOT, 16.0).color(p.text));

    let usb_btn = el()
        .key("usb-debug-btn")
        .role("button")
        .label("Open USB Debug")
        .focusable(true)
        .size(36.0, 36.0)
        .radius(18.0)
        .fill(if s.active_tab == SidebarTab::More { p.accent_soft } else { p.card })
        .border(1.0, if s.active_tab == SidebarTab::More { p.accent } else { p.border })
        .center()
        .on_hover_change(|s: &mut AppState, on, _| {
            if on {
                s.hovered_btn = Some("usb-debug-btn");
            } else if s.hovered_btn == Some("usb-debug-btn") {
                s.hovered_btn = None;
            }
        })
        .on_press(|s: &mut AppState| {
            s.active_tab = SidebarTab::More;
            if s.xu_entries.is_empty() {
                s.send(WorkerCommand::ScanXu { unit: s.xu_scan_unit });
            }
        })
        .child(
            icon(&icons::USB, 16.0)
                .color(if s.active_tab == SidebarTab::More { p.accent } else { p.text_dim }),
        );

    let vcam_btn = el()
        .key("vcam-btn")
        .role("button")
        .label("Toggle virtual camera")
        .checked(s.vcam.active)
        .focusable(true)
        .size(36.0, 36.0)
        .radius(18.0)
        .fill(if s.vcam.active { p.accent_soft } else { p.card })
        .border(1.0, if s.vcam.active { p.accent } else { p.border })
        .center()
        .on_hover_change(|s: &mut AppState, on, _| {
            if on {
                s.hovered_btn = Some("vcam-btn");
            } else if s.hovered_btn == Some("vcam-btn") {
                s.hovered_btn = None;
            }
        })
        .on_press(|s: &mut AppState| s.toggle_vcam())
        .child(
            icon(&icons::VIRTUAL_CAM, 16.0)
                .color(if s.vcam.active { p.accent } else { p.text_dim }),
        );

    let right_group = row()
        .items_center()
        .gap(8.0)
        .child(vcam_btn)
        .child(privacy_btn)
        .child(snap_btn)
        .child(usb_btn);

    row()
        .key("bottom-bar")
        .w_full()
        .h(80.0)
        .px(16.0)
        .items_center()
        .justify_between()
        .fill(p.panel)
        .child(left_group)
        .child(center_modes)
        .child(right_group)
}

fn mode_circle_btn(
    key: &'static str,
    label_text: &'static str,
    glyph: &'static Icon,
    active: bool,
    target_mode: VideoMode,
    p: &theme::Palette,
) -> El {
    let circle = el()
        .size(44.0, 44.0)
        .radius(22.0)
        .fill(if active { p.accent_soft } else { p.control })
        .border(if active { 2.0 } else { 1.0 }, if active { p.accent } else { p.border })
        .center()
        .child(icon(glyph, 20.0).color(if active { p.accent } else { p.text }));

    col()
        .key(key)
        .role("button")
        .label(label_text)
        .checked(active)
        .focusable(true)
        .items_center()
        .gap(4.0)
        .on_press(move |s: &mut AppState| {
            let next = if s.cam.video_mode == target_mode {
                VideoMode::Normal
            } else {
                target_mode
            };
            s.cam.video_mode = next;
            s.status_toast = Some(format!("Switching to {}…", next.label()));
            s.send(WorkerCommand::SetVideoMode(next));
        })
        .child(circle)
        .child(
            text(label_text)
                .font(ts(10.0, if active { W_SEMI } else { W_REG }))
                .color(if active { p.accent } else { p.text_dim }),
        )
}

fn format_popup(s: &AppState, p: &theme::Palette) -> El {
    let fmts = s.available_formats();
    let fps_list = fmts
        .iter()
        .find(|f| f.width == s.selected_width && f.height == s.selected_height)
        .map(|f| f.fps_options.clone())
        .unwrap_or_else(|| vec![30, 25, 24]);

    let mut res_col = col().gap(4.0).w(108.0).child(
        text("Resolution")
            .font(ts(10.0, W_SEMI))
            .color(p.text_muted)
            .px(8.0)
            .pb(2.0),
    );
    for fmt in &fmts {
        let active = fmt.width == s.selected_width && fmt.height == s.selected_height;
        let w = fmt.width;
        let h = fmt.height;
        res_col = res_col.child(
            el().key(format!("res-{w}x{h}"))
                .role("button")
                .label(fmt.short_label())
                .checked(active)
                .focusable(true)
                .w_full()
                .h(30.0)
                .radius(6.0)
                .fill(if active { p.accent_soft } else { c("#00000000") })
                .center()
                .on_press(move |s: &mut AppState| s.set_resolution(w, h))
                .child(
                    text(fmt.short_label())
                        .font(ts(11.5, if active { W_SEMI } else { W_REG }))
                        .color(if active { p.accent } else { p.text }),
                ),
        );
    }

    let mut fps_col = col().gap(4.0).w(76.0).child(
        text("Frame")
            .font(ts(10.0, W_SEMI))
            .color(p.text_muted)
            .px(8.0)
            .pb(2.0),
    );
    for fps in fps_list {
        let active = fps == s.selected_fps;
        fps_col = fps_col.child(
            el().key(format!("fps-{fps}"))
                .role("button")
                .label(format!("{fps} fps"))
                .checked(active)
                .focusable(true)
                .w_full()
                .h(30.0)
                .radius(6.0)
                .fill(if active { p.accent_soft } else { c("#00000000") })
                .center()
                .on_press(move |s: &mut AppState| s.set_fps(fps))
                .child(
                    text(format!("{fps}"))
                        .font(ts(11.5, if active { W_SEMI } else { W_REG }))
                        .color(if active { p.accent } else { p.text }),
                ),
        );
    }

    row()
        .key("format-popup")
        .anchored("format-btn", Side::Top, Align::Start, 10.0)
        .padding(10.0)
        .gap(8.0)
        .radius(12.0)
        .fill(c("#25282CF2"))
        .border(1.0, p.border)
        .child(res_col)
        .child(el().w(1.0).h(176.0).fill(p.border))
        .child(fps_col)
}

fn sidebar_panel(s: &AppState, p: &theme::Palette, k: &rune_kit::Kit) -> El {
    let device_header = device_card(s, p);
    let tabs = sidebar_tabs(s, p);

    let body = match s.active_tab {
        SidebarTab::View => tab_view(s, p, k),
        SidebarTab::Effects => tab_effects(s, p, k),
        SidebarTab::More => tab_more(s, p),
    };

    col()
        .key("sidebar")
        .w(308.0)
        .h_full()
        .fill(p.panel)
        .child(device_header)
        .child(el().w_full().h(1.0).fill(p.border))
        .child(tabs)
        .child(el().w_full().h(1.0).fill(p.border))
        .child(
            col()
                .key("sidebar-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .padding(14.0)
                .pb(24.0)
                .gap(12.0)
                .child(body),
        )
}

fn device_card(s: &AppState, p: &theme::Palette) -> El {
    let serial_short = s
        .cam
        .info
        .as_ref()
        .map(|i| {
            let len = i.serial.len();
            if len > 6 { &i.serial[len - 6..] } else { &i.serial }
        })
        .unwrap_or("—");

    let title = format!("Link 2-{serial_short}");

    let status_pills = row()
        .items_center()
        .gap(6.0)
        .child(
            el().size(7.0, 7.0)
                .radius(3.5)
                .fill(if s.cam.connected { p.accent } else { p.danger }),
        )
        .child(
            text(if s.cam.video_mode != VideoMode::Normal {
                s.cam.video_mode.label()
            } else {
                "Ready"
            })
            .font(ts(10.5, W_REG))
            .color(p.text_dim),
        );

    let refresh_btn = el()
        .key("refresh-btn")
        .role("button")
        .label("Refresh camera state")
        .focusable(true)
        .size(30.0, 30.0)
        .radius(8.0)
        .fill(p.card)
        .border(1.0, p.border)
        .center()
        .on_press(|s: &mut AppState| {
            s.send(WorkerCommand::Refresh);
            s.status_toast = Some("Refreshing camera…".into());
        })
        .child(icon(&icons::REFRESH, 14.0).color(p.text_dim));

    row()
        .key("device-header")
        .w_full()
        .h(62.0)
        .px(14.0)
        .items_center()
        .justify_between()
        .child(
            row()
                .items_center()
                .gap(10.0)
                .child(
                    el().size(36.0, 36.0)
                        .radius(9.0)
                        .fill(p.card)
                        .border(1.0, p.border)
                        .center()
                        .child(icon(&icons::VIDEO_CAM, 18.0).color(p.accent)),
                )
                .child(
                    col()
                        .gap(2.0)
                        .child(text(title).font(ts(13.0, W_SEMI)).color(p.text))
                        .child(status_pills),
                ),
        )
        .child(refresh_btn)
}

fn sidebar_tabs(s: &AppState, p: &theme::Palette) -> El {
    let tab_btn = |key: &'static str, label: &'static str, target: SidebarTab| {
        let active = s.active_tab == target;
        col()
            .key(key)
            .role("tab")
            .label(label)
            .checked(active)
            .focusable(true)
            .grow(1.0)
            .h(40.0)
            .items_center()
            .justify_between()
            .on_press(move |s: &mut AppState| {
                s.active_tab = target;
                if target == SidebarTab::More && s.xu_entries.is_empty() {
                    s.send(WorkerCommand::ScanXu { unit: s.xu_scan_unit });
                }
            })
            .child(el().h(2.0))
            .child(
                text(label)
                    .font(ts(12.0, if active { W_SEMI } else { W_MED }))
                    .color(if active { p.accent } else { p.text_dim }),
            )
            .child(
                el().w(42.0)
                    .h(2.0)
                    .radius(1.0)
                    .fill(if active { p.accent } else { c("#00000000") }),
            )
    };

    row()
        .key("sidebar-tabs")
        .w_full()
        .h(40.0)
        .px(8.0)
        .child(tab_btn("tab-view", "View", SidebarTab::View))
        .child(tab_btn("tab-effects", "Effects", SidebarTab::Effects))
        .child(tab_btn("tab-more", "More", SidebarTab::More))
}

fn section_card(title: &str, right: Option<El>, content: El, p: &theme::Palette) -> El {
    let mut header = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(text(title).font(ts(12.0, W_SEMI)).color(p.text));
    if let Some(r) = right {
        header = header.child(r);
    }
    col()
        .w_full()
        .padding(12.0)
        .gap(10.0)
        .radius(10.0)
        .fill(p.card)
        .border(1.0, p.border)
        .child(header)
        .child(content)
}

fn tab_view(s: &AppState, p: &theme::Palette, k: &rune_kit::Kit) -> El {
    // 1. Presets card
    let add_preset_btn = el()
        .key("add-preset")
        .role("button")
        .label("Save current preset")
        .focusable(true)
        .size(24.0, 24.0)
        .radius(6.0)
        .fill(p.control)
        .center()
        .on_press(|s: &mut AppState| s.save_preset())
        .child(icon(&icons::PLUS, 13.0).color(p.text));

    let presets_body = if s.presets.is_empty() {
        text("Save pan, tilt, zoom, focus & WB scenes.")
            .font(ts(10.5, W_REG))
            .color(p.text_muted)
            .wrap()
    } else {
        let mut grid = col().w_full().gap(6.0);
        for preset in &s.presets {
            let p_apply = preset.clone();
            let pid = preset.id;
            let row_el = row()
                .w_full()
                .items_center()
                .justify_between()
                .h(30.0)
                .px(8.0)
                .radius(7.0)
                .fill(p.control)
                .child(
                    el().key(format!("preset-{pid}"))
                        .role("button")
                        .label(format!("Apply {}", preset.name))
                        .focusable(true)
                        .grow(1.0)
                        .h_full()
                        .items_center()
                        .on_press(move |s: &mut AppState| {
                            s.status_toast = Some(format!("Applied {}", p_apply.name));
                            s.send(WorkerCommand::ApplyPreset(p_apply.clone()));
                        })
                        .child(
                            text(format!(
                                "{}  ({:.1}x)",
                                preset.name,
                                preset.zoom as f32 / 100.0
                            ))
                            .font(ts(11.0, W_MED))
                            .color(p.text),
                        ),
                )
                .child(
                    el().key(format!("preset-del-{pid}"))
                        .role("button")
                        .label(format!("Delete {}", preset.name))
                        .focusable(true)
                        .size(20.0, 20.0)
                        .radius(4.0)
                        .center()
                        .on_press(move |s: &mut AppState| s.delete_preset(pid))
                        .child(text("×").font(ts(13.0, W_MED)).color(p.text_muted)),
                );
            grid = grid.child(row_el);
        }
        grid
    };

    // 2. Gimbal D-Pad + Vertical Zoom Pill (matching Screenshot 1!)
    let reset_btn = el()
        .key("gimbal-reset-top")
        .role("button")
        .label("Reset gimbal")
        .focusable(true)
        .size(24.0, 24.0)
        .radius(6.0)
        .fill(p.control)
        .center()
        .on_press(|s: &mut AppState| {
            s.cam.pan = 0;
            s.cam.tilt = 0;
            s.cam.zoom = 100;
            s.cam.video_mode = VideoMode::Normal;
            s.status_toast = Some("Gimbal centered".into());
            s.send(WorkerCommand::ResetGimbal);
        })
        .child(icon(&icons::RESET, 13.0).color(p.text_dim));

    let step_arcsec = 18000; // 5° per click
    let dpad_btn = |key: &'static str, lbl: &'static str, ic: &'static Icon, dp: i32, dt: i32| {
        el().key(key)
            .role("button")
            .label(lbl)
            .focusable(true)
            .size(34.0, 34.0)
            .radius(17.0)
            .center()
            .on_press(move |s: &mut AppState| {
                s.send(WorkerCommand::StepPanTilt { d_pan: dp, d_tilt: dt });
            })
            .child(icon(ic, 16.0).color(p.text_dim))
    };

    let dpad_center = el()
        .key("gimbal-home")
        .role("button")
        .label("Center gimbal")
        .focusable(true)
        .size(36.0, 36.0)
        .radius(18.0)
        .fill(p.control_hover)
        .border(1.0, p.border)
        .center()
        .on_press(|s: &mut AppState| {
            s.send(WorkerCommand::ResetGimbal);
        })
        .child(icon(&icons::HOME_GRID, 15.0).color(p.text));

    let dpad = col()
        .key("gimbal-dpad")
        .size(126.0, 126.0)
        .radius(63.0)
        .fill(p.control)
        .border(1.0, p.border)
        .items_center()
        .justify_between()
        .padding(8.0)
        .child(dpad_btn("ptz-up", "Tilt up", &icons::CHEV_UP, 0, step_arcsec))
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(dpad_btn("ptz-left", "Pan left", &icons::CHEV_LEFT, -step_arcsec, 0))
                .child(dpad_center)
                .child(dpad_btn("ptz-right", "Pan right", &icons::CHEV_RIGHT, step_arcsec, 0)),
        )
        .child(dpad_btn("ptz-down", "Tilt down", &icons::CHEV_DOWN, 0, -step_arcsec));

    let zoom_label = format!("{:.1}x", s.cam.zoom as f32 / 100.0);
    let zoom_pill = col()
        .key("zoom-pill")
        .w(46.0)
        .h(126.0)
        .radius(23.0)
        .fill(p.control)
        .border(1.0, p.border)
        .items_center()
        .justify_between()
        .py(8.0)
        .child(
            el().key("zoom-in")
                .role("button")
                .label("Zoom in")
                .focusable(true)
                .size(30.0, 30.0)
                .radius(15.0)
                .center()
                .on_press(|s: &mut AppState| {
                    let next = (s.cam.zoom + 20).clamp(s.cam.zoom_range.min, s.cam.zoom_range.max);
                    s.cam.zoom = next;
                    s.send(WorkerCommand::SetZoom(next));
                })
                .child(icon(&icons::PLUS, 15.0).color(p.text)),
        )
        .child(text(zoom_label).font(ts(11.0, W_SEMI)).color(p.text))
        .child(
            el().key("zoom-out")
                .role("button")
                .label("Zoom out")
                .focusable(true)
                .size(30.0, 30.0)
                .radius(15.0)
                .center()
                .on_press(|s: &mut AppState| {
                    let next = (s.cam.zoom - 20).clamp(s.cam.zoom_range.min, s.cam.zoom_range.max);
                    s.cam.zoom = next;
                    s.send(WorkerCommand::SetZoom(next));
                })
                .child(icon(&icons::MINUS, 15.0).color(p.text)),
        );

    let ptz_readout = row()
        .w_full()
        .justify_between()
        .child(
            text(format!("Pan {:.1}°", s.cam.pan as f32 / 3600.0))
                .font(ts_mono(10.0))
                .color(p.text_muted),
        )
        .child(
            text(format!("Tilt {:.1}°", s.cam.tilt as f32 / 3600.0))
                .font(ts_mono(10.0))
                .color(p.text_muted),
        )
        .child(
            text(format!("{:.2}×", s.cam.zoom as f32 / 100.0))
                .font(ts_mono(10.0))
                .color(p.accent),
        );

    let zoom_slider = Slider::new("zoom-slider", s.cam.zoom as f32)
        .range(s.cam.zoom_range.min as f32..=s.cam.zoom_range.max as f32)
        .step(5.0)
        .control_size(ControlSize::Small)
        .fill()
        .label("Zoom")
        .hide_label()
        .on_change(|s: &mut AppState, val: f32, done: bool| {
            let z = val.round() as i32;
            s.cam.zoom = z;
            if done || (z % 10 == 0) {
                s.send(WorkerCommand::SetZoom(z));
            }
        })
        .build(k);

    let gimbal_content = col()
        .w_full()
        .gap(10.0)
        .child(row().w_full().center().gap(22.0).child(dpad).child(zoom_pill))
        .child(ptz_readout)
        .child(zoom_slider);

    // 3. AI Tracking Options
    let framing_row = row().w_full().gap(6.0).children([
        pill_choice("frame-head", "Head", s.cam.composition_style == CompositionStyle::Head, p, |s| {
            s.cam.composition_style = CompositionStyle::Head;
            s.send(WorkerCommand::SetCompositionStyle(CompositionStyle::Head));
        }),
        pill_choice("frame-half", "Half Body", s.cam.composition_style == CompositionStyle::HalfBody, p, |s| {
            s.cam.composition_style = CompositionStyle::HalfBody;
            s.send(WorkerCommand::SetCompositionStyle(CompositionStyle::HalfBody));
        }),
        pill_choice("frame-full", "Full Body", s.cam.composition_style == CompositionStyle::WholeBody, p, |s| {
            s.cam.composition_style = CompositionStyle::WholeBody;
            s.send(WorkerCommand::SetCompositionStyle(CompositionStyle::WholeBody));
        }),
    ]);

    let speed_row = row().w_full().gap(6.0).children([
        pill_choice("spd-fast", "Fast", s.cam.track_speed == TrackSpeed::Fast, p, |s| {
            s.cam.track_speed = TrackSpeed::Fast;
            s.send(WorkerCommand::SetTrackSpeed(TrackSpeed::Fast));
        }),
        pill_choice("spd-norm", "Normal", s.cam.track_speed == TrackSpeed::Normal, p, |s| {
            s.cam.track_speed = TrackSpeed::Normal;
            s.send(WorkerCommand::SetTrackSpeed(TrackSpeed::Normal));
        }),
        pill_choice("spd-slow", "Slow", s.cam.track_speed == TrackSpeed::Slow, p, |s| {
            s.cam.track_speed = TrackSpeed::Slow;
            s.send(WorkerCommand::SetTrackSpeed(TrackSpeed::Slow));
        }),
    ]);

    let tracking_content = col()
        .w_full()
        .gap(8.0)
        .child(text("Framing").font(ts(10.5, W_MED)).color(p.text_dim))
        .child(framing_row)
        .child(text("Tracking Speed").font(ts(10.5, W_MED)).color(p.text_dim))
        .child(speed_row)
        .child(toggle_row("ai-zoom-tog", "AI Zoom", s.cam.ext_enabled(ExtendFunction::AiZoom), p, |s| {
            let next = !s.cam.ext_enabled(ExtendFunction::AiZoom);
            s.send(WorkerCommand::SetExtendFunc { func: ExtendFunction::AiZoom, enable: next });
        }))
        .child(toggle_row("auto-frame-tog", "Auto Framing", s.cam.video_mode == VideoMode::AutoFraming, p, |s| {
            let next = if s.cam.video_mode == VideoMode::AutoFraming {
                VideoMode::Normal
            } else {
                VideoMode::AutoFraming
            };
            s.cam.video_mode = next;
            s.send(WorkerCommand::SetVideoMode(next));
        }));

    // 4. DeskView Tilt & Orientation
    let dv_tilt_row = row().w_full().gap(6.0).children([
        pill_choice("dv-30", "-30°", s.cam.deskview_tilt_deg == -30, p, |s| {
            s.cam.deskview_tilt_deg = -30;
            s.send(WorkerCommand::SetDeskViewTilt(-30));
        }),
        pill_choice("dv-45", "-45°", s.cam.deskview_tilt_deg == -45, p, |s| {
            s.cam.deskview_tilt_deg = -45;
            s.send(WorkerCommand::SetDeskViewTilt(-45));
        }),
        pill_choice("dv-60", "-60°", s.cam.deskview_tilt_deg == -60, p, |s| {
            s.cam.deskview_tilt_deg = -60;
            s.send(WorkerCommand::SetDeskViewTilt(-60));
        }),
        pill_choice("dv-75", "-75°", s.cam.deskview_tilt_deg == -75, p, |s| {
            s.cam.deskview_tilt_deg = -75;
            s.send(WorkerCommand::SetDeskViewTilt(-75));
        }),
    ]);

    let orient_content = col()
        .w_full()
        .gap(8.0)
        .child(text("DeskView Tilt").font(ts(10.5, W_MED)).color(p.text_dim))
        .child(dv_tilt_row)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .child(pill_choice(
                    "mirror-h",
                    "Mirror H",
                    s.cam.ext_enabled(ExtendFunction::HorizontalMirror),
                    p,
                    |s| {
                        let next = !s.cam.ext_enabled(ExtendFunction::HorizontalMirror);
                        s.send(WorkerCommand::SetExtendFunc {
                            func: ExtendFunction::HorizontalMirror,
                            enable: next,
                        });
                    },
                ))
                .child(pill_choice(
                    "flip-v",
                    "Flip V",
                    s.cam.ext_enabled(ExtendFunction::VerticalMirror),
                    p,
                    |s| {
                        let next = !s.cam.ext_enabled(ExtendFunction::VerticalMirror);
                        s.send(WorkerCommand::SetExtendFunc {
                            func: ExtendFunction::VerticalMirror,
                            enable: next,
                        });
                    },
                ))
                .child(pill_choice(
                    "mode-overhead",
                    "Overhead",
                    s.cam.video_mode == VideoMode::OverheadShot,
                    p,
                    |s| {
                        let next = if s.cam.video_mode == VideoMode::OverheadShot {
                            VideoMode::Normal
                        } else {
                            VideoMode::OverheadShot
                        };
                        s.cam.video_mode = next;
                        s.send(WorkerCommand::SetVideoMode(next));
                    },
                )),
        )
        .child(toggle_row("gestures-tog", "Hand Gestures", s.cam.ext_enabled(ExtendFunction::AllGestures), p, |s| {
            let next = !s.cam.ext_enabled(ExtendFunction::AllGestures);
            s.send(WorkerCommand::SetExtendFunc { func: ExtendFunction::AllGestures, enable: next });
        }));

    col()
        .key("tab-view-body")
        .w_full()
        .gap(12.0)
        .child(section_card("Scene Presets", Some(add_preset_btn), presets_body, p))
        .child(section_card("View", Some(reset_btn), gimbal_content, p))
        .child(section_card("AI Tracking", None, tracking_content, p))
        .child(section_card("Orientation", None, orient_content, p))
}

fn tab_effects(s: &AppState, p: &theme::Palette, k: &rune_kit::Kit) -> El {
    // 1. Exposure + Auto Focus + Temperature card (matching Screenshot 2!)
    let ev_row = row()
        .w_full()
        .items_center()
        .gap(10.0)
        .child(
            el().grow(1.0).min_w(0.0).child(
                Slider::new("ev-slider", s.cam.ev_comp)
                    .range(-3.0..=3.0)
                    .step(0.1)
                    .control_size(ControlSize::Small)
                    .fill()
                    .label("Exposure Compensation")
                    .hide_label()
                    .on_change(|s: &mut AppState, val: f32, done: bool| {
                        s.cam.ev_comp = val;
                        if done {
                            s.send(WorkerCommand::SetEvComp(val));
                        }
                    })
                    .build(k),
            ),
        )
        .child(
            el().px(7.0)
                .py(3.0)
                .radius(6.0)
                .fill(p.control)
                .border(1.0, p.border)
                .child(
                    text(format!("{:+.1}EV", s.cam.ev_comp))
                        .font(ts_mono(10.5))
                        .color(p.text),
                ),
        );

    let af_row = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(text("Auto Focus").font(ts(12.0, W_MED)).color(p.text))
        .child(auto_manual_toggle("af", s.cam.auto_focus, p, |s, is_auto| {
            s.cam.auto_focus = is_auto;
            s.send(WorkerCommand::SetAutoFocus(is_auto));
        }));

    let mut focus_block = col().w_full().gap(6.0).child(af_row);
    if !s.cam.auto_focus {
        focus_block = focus_block.child(slider_row(
            "focus-slider",
            "Focus",
            s.cam.focus as f32,
            s.cam.focus_range.min as f32..=s.cam.focus_range.max as f32,
            1.0,
            format!("{}", s.cam.focus),
            k,
            p,
            |s, val, done| {
                s.cam.focus = val.round() as i32;
                if done {
                    s.send(WorkerCommand::SetFocus(s.cam.focus));
                }
            },
        ));
    }

    let wb_row = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(text("Temperature").font(ts(12.0, W_MED)).color(p.text))
        .child(auto_manual_toggle("wb", s.cam.auto_wb, p, |s, is_auto| {
            s.cam.auto_wb = is_auto;
            s.send(WorkerCommand::SetAutoWb(is_auto));
        }));

    let mut wb_block = col().w_full().gap(6.0).child(wb_row);
    if !s.cam.auto_wb {
        wb_block = wb_block.child(slider_row(
            "wb-slider",
            "Kelvin",
            s.cam.wb_temp as f32,
            s.cam.wb_range.min as f32..=s.cam.wb_range.max as f32,
            50.0,
            format!("{}K", s.cam.wb_temp),
            k,
            p,
            |s, val, done| {
                s.cam.wb_temp = val.round() as i32;
                if done {
                    s.send(WorkerCommand::SetWbTemp(s.cam.wb_temp));
                }
            },
        ));
    }

    let view_more_btn = el()
        .key("view-more-btn")
        .role("button")
        .label("Toggle more image controls")
        .focusable(true)
        .w_full()
        .h(26.0)
        .center()
        .gap(5.0)
        .on_press(|s: &mut AppState| {
            s.show_more_image = !s.show_more_image;
        })
        .child(
            text(if s.show_more_image { "Hide more" } else { "View more" })
                .font(ts(11.0, W_MED))
                .color(p.text_dim),
        )
        .child(
            icon(if s.show_more_image { &icons::CHEV_UP } else { &icons::CHEV_DOWN }, 12.0)
                .color(p.text_muted),
        );

    let mut main_effects = col()
        .w_full()
        .gap(12.0)
        .child(ev_row)
        .child(focus_block)
        .child(wb_block)
        .child(view_more_btn);

    if s.show_more_image {
        main_effects = main_effects
            .child(el().w_full().h(1.0).fill(p.border))
            .child(slider_row(
                "brightness",
                "Brightness",
                s.cam.brightness as f32,
                0.0..=100.0,
                1.0,
                format!("{}", s.cam.brightness),
                k,
                p,
                |s, v, done| {
                    s.cam.brightness = v.round() as i32;
                    if done { s.send(WorkerCommand::SetBrightness(s.cam.brightness)); }
                },
            ))
            .child(slider_row(
                "contrast",
                "Contrast",
                s.cam.contrast as f32,
                0.0..=100.0,
                1.0,
                format!("{}", s.cam.contrast),
                k,
                p,
                |s, v, done| {
                    s.cam.contrast = v.round() as i32;
                    if done { s.send(WorkerCommand::SetContrast(s.cam.contrast)); }
                },
            ))
            .child(slider_row(
                "saturation",
                "Saturation",
                s.cam.saturation as f32,
                0.0..=100.0,
                1.0,
                format!("{}", s.cam.saturation),
                k,
                p,
                |s, v, done| {
                    s.cam.saturation = v.round() as i32;
                    if done { s.send(WorkerCommand::SetSaturation(s.cam.saturation)); }
                },
            ))
            .child(slider_row(
                "sharpness",
                "Sharpness",
                s.cam.sharpness as f32,
                0.0..=100.0,
                1.0,
                format!("{}", s.cam.sharpness),
                k,
                p,
                |s, v, done| {
                    s.cam.sharpness = v.round() as i32;
                    if done { s.send(WorkerCommand::SetSharpness(s.cam.sharpness)); }
                },
            ))
            .child(slider_row(
                "hue",
                "Hue",
                s.cam.hue as f32,
                -15.0..=15.0,
                1.0,
                format!("{}", s.cam.hue),
                k,
                p,
                |s, v, done| {
                    s.cam.hue = v.round() as i32;
                    if done { s.send(WorkerCommand::SetHue(s.cam.hue)); }
                },
            ))
            .child(
                row().w_full().gap(6.0).children([
                    pill_choice("pl-off", "Off", s.cam.power_line == PowerLineFrequency::Disabled, p, |s| {
                        s.cam.power_line = PowerLineFrequency::Disabled;
                        s.send(WorkerCommand::SetPowerLine(PowerLineFrequency::Disabled));
                    }),
                    pill_choice("pl-50", "50 Hz", s.cam.power_line == PowerLineFrequency::Hz50, p, |s| {
                        s.cam.power_line = PowerLineFrequency::Hz50;
                        s.send(WorkerCommand::SetPowerLine(PowerLineFrequency::Hz50));
                    }),
                    pill_choice("pl-60", "60 Hz", s.cam.power_line == PowerLineFrequency::Hz60, p, |s| {
                        s.cam.power_line = PowerLineFrequency::Hz60;
                        s.send(WorkerCommand::SetPowerLine(PowerLineFrequency::Hz60));
                    }),
                ]),
            )
            .child(toggle_row("hdr-tog", "HDR", s.cam.ext_enabled(ExtendFunction::Hdr), p, |s| {
                let next = !s.cam.ext_enabled(ExtendFunction::Hdr);
                s.send(WorkerCommand::SetExtendFunc { func: ExtendFunction::Hdr, enable: next });
            }));
    }

    // 2. Background Effects card (GPU-only WebGPU/Vulkan segmentation)
    let gpu_badge = el()
        .px(6.0)
        .py(2.0)
        .radius(4.0)
        .fill(if s.gpu_available { p.accent_soft } else { p.control })
        .border(1.0, if s.gpu_available { p.accent } else { p.border })
        .child(
            text(if s.gpu_available { "GPU Ready" } else { "GPU Required" })
                .font(ts(9.0, W_SEMI))
                .color(if s.gpu_available { p.accent } else { p.text_muted }),
        );

    let bg_content = if s.gpu_available {
        let bg_tile = |key: &'static str, eff: BackgroundEffect| {
            let active = s.bg_effect == eff;
            el().key(key)
                .role("button")
                .label(format!("Background {}", eff.label()))
                .checked(active)
                .focusable(true)
                .grow(1.0)
                .h(30.0)
                .radius(6.0)
                .fill(if active { p.accent_soft } else { p.control })
                .border(1.0, if active { p.accent } else { p.border })
                .center()
                .on_press(move |s: &mut AppState| s.set_bg_effect(eff))
                .child(
                    text(eff.label())
                        .font(ts(10.5, if active { W_SEMI } else { W_REG }))
                        .color(if active { p.accent } else { p.text_dim }),
                )
        };

        let pick_btn = el()
            .key("bg-pick-image")
            .role("button")
            .label("Choose custom background image")
            .checked(s.bg_effect == BackgroundEffect::CustomImage)
            .focusable(true)
            .grow(1.0)
            .h(30.0)
            .radius(6.0)
            .fill(if s.bg_effect == BackgroundEffect::CustomImage {
                p.accent_soft
            } else {
                p.control
            })
            .border(
                1.0,
                if s.bg_effect == BackgroundEffect::CustomImage {
                    p.accent
                } else {
                    p.border
                },
            )
            .center()
            .on_press(|s: &mut AppState| {
                let slot = s.pending_bg_image.clone();
                let waker = s.waker.clone();
                crate::background::pick_image_async(move |picked| {
                    if let Ok(mut g) = slot.lock() {
                        *g = Some(picked);
                    }
                    if let Some(w) = waker {
                        w();
                    }
                });
            })
            .child(
                text(if let Some(ref name) = s.bg_image_name {
                    name.as_str()
                } else {
                    "Image +"
                })
                .font(ts(
                    10.5,
                    if s.bg_effect == BackgroundEffect::CustomImage {
                        W_SEMI
                    } else {
                        W_REG
                    },
                ))
                .color(if s.bg_effect == BackgroundEffect::CustomImage {
                    p.accent
                } else {
                    p.text_dim
                })
                .truncate(),
            );

        col()
            .w_full()
            .gap(6.0)
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .child(bg_tile("bg-none", BackgroundEffect::None))
                    .child(bg_tile("bg-blur", BackgroundEffect::SoftBlur))
                    .child(bg_tile("bg-bokeh", BackgroundEffect::StrongBlur)),
            )
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .child(bg_tile("bg-studio", BackgroundEffect::StudioDark))
                    .child(bg_tile("bg-green", BackgroundEffect::ChromaGreen))
                    .child(pick_btn),
            )
            .child(
                text(s.gpu_label.as_str())
                    .font(ts_mono(9.0))
                    .color(p.text_muted),
            )
    } else {
        col()
            .w_full()
            .gap(4.0)
            .child(
                text("Disabled — no supported GPU (WebGPU / Vulkan) detected.")
                    .font(ts(10.5, W_REG))
                    .color(p.text_muted)
                    .wrap(),
            )
            .child(
                text(s.gpu_label.as_str())
                    .font(ts_mono(9.0))
                    .color(p.text_muted)
                    .wrap(),
            )
    };

    // 3. Filter grid card
    let mut filter_grid = col().w_full().gap(6.0);
    for chunk in FilterMode::ALL.chunks(3) {
        let mut r = row().w_full().gap(6.0);
        for &mode in chunk {
            let active = s.cam.filter_mode == mode;
            r = r.child(pill_choice(
                match mode {
                    FilterMode::None => "flt-none",
                    FilterMode::Style1 => "flt-s1",
                    FilterMode::Style2 => "flt-s2",
                    FilterMode::Fresh => "flt-fresh",
                    FilterMode::Amber => "flt-amber",
                    FilterMode::Film1 => "flt-f1",
                    FilterMode::Film2 => "flt-f2",
                    FilterMode::Cool => "flt-cool",
                    FilterMode::Warm => "flt-warm",
                },
                mode.label(),
                active,
                p,
                move |s| {
                    s.cam.filter_mode = mode;
                    s.send(WorkerCommand::SetFilter(mode));
                },
            ));
        }
        filter_grid = filter_grid.child(r);
    }

    // 3. Audio card
    let mut audio_modes = col().w_full().gap(6.0);
    for chunk in AudioCaptureMode::ALL.chunks(2) {
        let mut r = row().w_full().gap(6.0);
        for &mode in chunk {
            let active = s.cam.audio_mode == mode;
            r = r.child(pill_choice(
                match mode {
                    AudioCaptureMode::VoiceFocus => "aud-vf",
                    AudioCaptureMode::VoiceSuppression => "aud-ns",
                    AudioCaptureMode::MusicBalance => "aud-music",
                    AudioCaptureMode::Original => "aud-orig",
                },
                mode.label(),
                active,
                p,
                move |s| {
                    s.cam.audio_mode = mode;
                    s.send(WorkerCommand::SetAudioMode(mode));
                },
            ));
        }
        audio_modes = audio_modes.child(r);
    }

    let audio_content = col()
        .w_full()
        .gap(10.0)
        .child(toggle_row("mic-card-tog", "Microphone Active", !s.cam.mic_muted, p, |s| {
            let next = !s.cam.mic_muted;
            s.cam.mic_muted = next;
            s.send(WorkerCommand::SetMicMute(next));
        }))
        .child(slider_row(
            "mic-vol",
            "Mic Volume",
            s.cam.mic_volume_pct as f32,
            0.0..=150.0,
            1.0,
            format!("{}%", s.cam.mic_volume_pct),
            k,
            p,
            |s, val, done| {
                s.cam.mic_volume_pct = val.round() as u32;
                if done {
                    s.send(WorkerCommand::SetMicVolume(s.cam.mic_volume_pct));
                }
            },
        ))
        .child(toggle_row("audio-nr-tog", "AI Noise Reduction", s.cam.audio_nr, p, |s| {
            let next = !s.cam.audio_nr;
            s.cam.audio_nr = next;
            s.send(WorkerCommand::SetAudioNr(next));
        }))
        .child(audio_modes);

    // 2b. Virtual Camera card (v4l2loopback output with live effects)
    let vcam_badge = el()
        .px(6.0)
        .py(2.0)
        .radius(4.0)
        .fill(if s.vcam.active { p.accent_soft } else { p.control })
        .border(1.0, if s.vcam.active { p.accent } else { p.border })
        .child(
            text(if s.vcam.active {
                "Live"
            } else if s.vcam.loading_module {
                "Loading…"
            } else if s.vcam.device_found {
                "Ready"
            } else {
                "Setup"
            })
            .font(ts(9.0, W_SEMI))
            .color(if s.vcam.active { p.accent } else { p.text_muted }),
        );

    let vcam_action_label = if s.vcam.active {
        "Stop Virtual Camera"
    } else if s.vcam.loading_module {
        "Loading v4l2loopback…"
    } else if s.vcam.device_found {
        "Start Virtual Camera"
    } else {
        "Enable Virtual Camera"
    };

    let vcam_btn_card = el()
        .key("vcam-card-toggle")
        .role("button")
        .label(vcam_action_label)
        .focusable(true)
        .w_full()
        .h(30.0)
        .radius(6.0)
        .fill(if s.vcam.active { p.accent_soft } else { p.control })
        .border(1.0, if s.vcam.active { p.accent } else { p.border })
        .center()
        .on_press(|s: &mut AppState| s.toggle_vcam())
        .child(
            text(vcam_action_label)
                .font(ts(10.5, W_SEMI))
                .color(if s.vcam.active { p.accent } else { p.text }),
        );

    let mut vcam_body = col().w_full().gap(6.0).child(vcam_btn_card);
    if s.vcam.device_found || s.vcam.active {
        let dev = s.vcam.device_path.as_deref().unwrap_or("/dev/video10");
        let lbl = s.vcam.card_label.as_deref().unwrap_or("Virtual Camera");
        let meta = if s.vcam.active && s.vcam.width > 0 {
            format!("{dev} · {lbl} · {}×{} {}", s.vcam.width, s.vcam.height, s.vcam.pixel_fmt)
        } else {
            format!("{dev} · {lbl}")
        };
        vcam_body = vcam_body.child(
            text(meta)
                .font(ts_mono(9.0))
                .color(p.text_muted)
                .wrap(),
        );
    } else {
        vcam_body = vcam_body
            .child(
                text("Exposes this feed (with background effects) to Meet, Zoom, OBS & Slack via v4l2loopback.")
                    .font(ts(9.5, W_REG))
                    .color(p.text_muted)
                    .wrap(),
            )
            .child(
                el().w_full()
                    .padding(6.0)
                    .radius(5.0)
                    .fill(p.panel)
                    .border(1.0, p.border)
                    .child(text(MODPROBE_HINT).font(ts_mono(8.5)).color(p.text_dim).wrap()),
            );
    }
    if let Some(ref err) = s.vcam.error {
        vcam_body = vcam_body.child(
            text(err.as_str())
                .font(ts(9.0, W_REG))
                .color(p.danger)
                .wrap(),
        );
    }

    col()
        .key("tab-effects-body")
        .w_full()
        .gap(12.0)
        .child(section_card("Image & Exposure", None, main_effects, p))
        .child(section_card("Background", Some(gpu_badge), bg_content, p))
        .child(section_card("Virtual Camera", Some(vcam_badge), vcam_body, p))
        .child(section_card("Filter", None, filter_grid, p))
        .child(section_card("Audio & Microphone", None, audio_content, p))
}

fn tab_more(s: &AppState, p: &theme::Palette) -> El {
    let info_rows = if let Some(ref info) = s.cam.info {
        let u = info.unit_ids;
        col()
            .w_full()
            .gap(5.0)
            .child(kv_row("Model", &info.product_name, p))
            .child(kv_row("USB ID", &format!("{:04x}:{:04x}", info.vendor_id, info.product_id), p))
            .child(kv_row("Device", &info.video_path, p))
            .child(kv_row("Firmware", &info.firmware, p))
            .child(kv_row("Serial", &info.serial, p))
            .child(kv_row(
                "Units",
                &format!(
                    "IF={} CT={} PU={} XU1={} XU2={}",
                    u.control_interface,
                    u.input_terminal_id,
                    u.processing_unit_id,
                    u.extension_unit_id,
                    u.extension_unit2_id
                ),
                p,
            ))
    } else {
        col().child(text("No camera detected").font(ts(11.0, W_REG)).color(p.danger))
    };

    let unit_row = row().w_full().gap(6.0).children([
        pill_choice("xu-9", "XU1 (9)", s.xu_scan_unit == 9, p, |s| {
            s.xu_scan_unit = 9;
            s.send(WorkerCommand::ScanXu { unit: 9 });
        }),
        pill_choice("xu-10", "XU2 (10)", s.xu_scan_unit == 10, p, |s| {
            s.xu_scan_unit = 10;
            s.send(WorkerCommand::ScanXu { unit: 10 });
        }),
        pill_choice("xu-11", "XU3 (11)", s.xu_scan_unit == 11, p, |s| {
            s.xu_scan_unit = 11;
            s.send(WorkerCommand::ScanXu { unit: 11 });
        }),
    ]);

    let scan_btn = el()
        .key("xu-scan-btn")
        .role("button")
        .label("Read-only XU selector scan")
        .focusable(true)
        .w_full()
        .h(30.0)
        .radius(7.0)
        .fill(p.accent_soft)
        .border(1.0, p.accent)
        .center()
        .on_press(|s: &mut AppState| {
            s.send(WorkerCommand::ScanXu { unit: s.xu_scan_unit });
        })
        .child(
            text("Run Safe Read-Only Scan")
                .font(ts(11.0, W_SEMI))
                .color(p.accent),
        );

    let mut scan_list = col().w_full().gap(4.0);
    if s.xu_entries.is_empty() {
        scan_list = scan_list.child(
            text("No scan data yet. Uses GET_LEN / GET_INFO / GET_CUR only.")
                .font(ts(10.0, W_REG))
                .color(p.text_muted)
                .wrap(),
        );
    } else {
        for entry in &s.xu_entries {
            scan_list = scan_list.child(
                col()
                    .w_full()
                    .px(7.0)
                    .py(5.0)
                    .radius(5.0)
                    .fill(p.bg)
                    .gap(2.0)
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .child(
                                text(format!("U{} sel 0x{:02x}", entry.unit, entry.selector))
                                    .font(ts_mono(9.5))
                                    .color(p.accent),
                            )
                            .child(
                                text(format!(
                                    "{}B  info={}",
                                    entry.len,
                                    entry.info.map(|b| format!("0x{b:02x}")).unwrap_or_else(|| "—".into())
                                ))
                                .font(ts_mono(9.0))
                                .color(p.text_muted),
                            ),
                    )
                    .child(text(&entry.hex_preview).font(ts_mono(9.0)).color(p.text_dim))
                    .child(
                        text(if entry.ascii_preview.is_empty() {
                            "—"
                        } else {
                            entry.ascii_preview.as_str()
                        })
                        .font(ts_mono(8.5))
                        .color(p.text_muted),
                    ),
            );
        }
    }

    let scanner_content = col().w_full().gap(8.0).child(unit_row).child(scan_btn).child(scan_list);

    let mut log_list = col().w_full().gap(3.0);
    for entry in s.logs.iter().take(18) {
        log_list = log_list.child(
            row()
                .w_full()
                .gap(6.0)
                .child(text(&entry.timestamp).font(ts_mono(9.0)).color(p.text_muted))
                .child(
                    text(&entry.target)
                        .font(ts_mono(9.0))
                        .color(if entry.is_error { p.danger } else { p.accent }),
                )
                .child(
                    text(&entry.message)
                        .font(ts_mono(9.0))
                        .color(if entry.is_error { p.danger } else { p.text_dim })
                        .truncate(),
                ),
        );
    }

    col()
        .key("tab-more-body")
        .w_full()
        .gap(12.0)
        .child(section_card("USB Device Info", None, info_rows, p))
        .child(section_card("USB / UVC Debug (Read-Only)", None, scanner_content, p))
        .child(section_card("Command Log", None, log_list, p))
}

fn auto_manual_toggle(
    key_prefix: &'static str,
    is_auto: bool,
    p: &theme::Palette,
    on_set: impl Fn(&mut AppState, bool) + Copy + 'static,
) -> El {
    let seg = |suffix: &'static str, label: &'static str, active: bool, val: bool| {
        el().key(format!("{key_prefix}-{suffix}"))
            .role("button")
            .label(format!("{key_prefix} {label}"))
            .checked(active)
            .focusable(true)
            .h(24.0)
            .px(10.0)
            .radius(5.0)
            .fill(if active { p.accent } else { c("#00000000") })
            .center()
            .on_press(move |s: &mut AppState| on_set(s, val))
            .child(
                text(label)
                    .font(ts(10.5, W_SEMI))
                    .color(if active { c("#0C1612") } else { p.text_dim }),
            )
    };

    row()
        .padding(2.0)
        .gap(2.0)
        .radius(7.0)
        .fill(p.control)
        .border(1.0, p.border)
        .child(seg("auto", "Auto", is_auto, true))
        .child(seg("manual", "M", !is_auto, false))
}

fn pill_choice(
    key: &'static str,
    label: &'static str,
    active: bool,
    p: &theme::Palette,
    on_press: impl Fn(&mut AppState) + 'static,
) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .checked(active)
        .focusable(true)
        .grow(1.0)
        .h(28.0)
        .radius(6.0)
        .fill(if active { p.accent_soft } else { p.control })
        .border(1.0, if active { p.accent } else { p.border })
        .center()
        .on_press(on_press)
        .child(
            text(label)
                .font(ts(10.5, if active { W_SEMI } else { W_REG }))
                .color(if active { p.accent } else { p.text_dim }),
        )
}

fn toggle_row(
    key: &'static str,
    label: &'static str,
    checked: bool,
    p: &theme::Palette,
    on_press: impl Fn(&mut AppState) + 'static,
) -> El {
    let knob = el()
        .size(16.0, 16.0)
        .radius(8.0)
        .fill(if checked { c("#FFFFFF") } else { c("#9AA3AD") })
        .absolute(if checked { 18.0 } else { 2.0 }, 2.0);
    let sw = el()
        .size(36.0, 20.0)
        .radius(10.0)
        .fill(if checked { p.accent } else { c("#181A1D") })
        .border(1.0, if checked { p.accent } else { c("#3A3F45") })
        .child(knob);

    row()
        .key(key)
        .role("switch")
        .label(label)
        .checked(checked)
        .focusable(true)
        .w_full()
        .h(28.0)
        .items_center()
        .justify_between()
        .on_press(on_press)
        .child(text(label).font(ts(11.5, W_REG)).color(p.text))
        .child(sw)
}

fn slider_row(
    key: &'static str,
    label: &'static str,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    step: f32,
    readout: String,
    k: &rune_kit::Kit,
    p: &theme::Palette,
    on_change: impl Fn(&mut AppState, f32, bool) + 'static,
) -> El {
    col()
        .w_full()
        .gap(3.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .child(text(label).font(ts(10.5, W_MED)).color(p.text_dim))
                .child(text(readout).font(ts_mono(10.0)).color(p.text)),
        )
        .child(
            Slider::new(key, value)
                .range(range)
                .step(step)
                .control_size(ControlSize::Small)
                .fill()
                .label(label)
                .hide_label()
                .on_change(on_change)
                .build(k),
        )
}

fn kv_row(key: &str, value: &str, p: &theme::Palette) -> El {
    row()
        .w_full()
        .justify_between()
        .gap(8.0)
        .child(text(key).font(ts(10.5, W_REG)).color(p.text_muted))
        .child(text(value).font(ts_mono(10.0)).color(p.text).truncate())
}
