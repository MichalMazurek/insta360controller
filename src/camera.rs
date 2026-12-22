use crate::audio;
use crate::types::*;
use std::fs::{File, OpenOptions};
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const UVCIOC_CTRL_QUERY: libc::c_ulong = 0xc010_7521;
const VIDIOC_ENUM_FMT: libc::c_ulong = 0xc040_5602;
const VIDIOC_ENUM_FRAMESIZES: libc::c_ulong = 0xc02c_564a;
const VIDIOC_ENUM_FRAMEINTERVALS: libc::c_ulong = 0xc034_564b;
const VIDIOC_G_CTRL: libc::c_ulong = 0xc008_561b;
const VIDIOC_S_CTRL: libc::c_ulong = 0xc008_561c;
const VIDIOC_QUERYCTRL: libc::c_ulong = 0xc044_5624;

const V4L2_BUF_TYPE_VIDEO_CAPTURE: u32 = 1;
const V4L2_FRMSIZE_TYPE_DISCRETE: u32 = 1;
const V4L2_FRMIVAL_TYPE_DISCRETE: u32 = 1;
const MJPG_FOURCC: u32 = u32::from_le_bytes(*b"MJPG");

const UVC_SET_CUR: u8 = 0x01;
const UVC_GET_CUR: u8 = 0x81;
const UVC_GET_LEN: u8 = 0x85;
const UVC_GET_INFO: u8 = 0x86;

const V4L2_CID_BRIGHTNESS: u32 = 0x0098_0900;
const V4L2_CID_CONTRAST: u32 = 0x0098_0901;
const V4L2_CID_SATURATION: u32 = 0x0098_0902;
const V4L2_CID_HUE: u32 = 0x0098_0903;
const V4L2_CID_AUTO_WHITE_BALANCE: u32 = 0x0098_090c;
const V4L2_CID_POWER_LINE_FREQUENCY: u32 = 0x0098_0918;
const V4L2_CID_WHITE_BALANCE_TEMPERATURE: u32 = 0x0098_091a;
const V4L2_CID_SHARPNESS: u32 = 0x0098_091b;
const V4L2_CID_PAN_ABSOLUTE: u32 = 0x009a_0908;
const V4L2_CID_TILT_ABSOLUTE: u32 = 0x009a_0909;
const V4L2_CID_FOCUS_ABSOLUTE: u32 = 0x009a_090a;
const V4L2_CID_FOCUS_AUTO: u32 = 0x009a_090c;
const V4L2_CID_ZOOM_ABSOLUTE: u32 = 0x009a_090d;

#[repr(C)]
struct UvcXuControlQuery {
    unit: u8,
    selector: u8,
    query: u8,
    size: u16,
    data: *mut u8,
}

#[repr(C)]
struct V4l2Control {
    id: u32,
    value: i32,
}

#[repr(C)]
struct V4l2QueryCtrl {
    id: u32,
    ctrl_type: u32,
    name: [u8; 32],
    minimum: i32,
    maximum: i32,
    step: i32,
    default_value: i32,
    flags: u32,
    reserved: [u32; 2],
}

#[repr(C)]
struct V4l2FmtDesc {
    index: u32,
    buf_type: u32,
    flags: u32,
    description: [u8; 32],
    pixelformat: u32,
    mbus_code: u32,
    reserved: [u32; 3],
}

#[repr(C)]
struct V4l2FrmSizeEnum {
    index: u32,
    pixel_format: u32,
    size_type: u32,
    width: u32,
    height: u32,
    reserved2: [u32; 4],
    reserved: [u32; 2],
}

#[repr(C)]
struct V4l2FrmIvalEnum {
    index: u32,
    pixel_format: u32,
    width: u32,
    height: u32,
    ival_type: u32,
    numerator: u32,
    denominator: u32,
    reserved_union: [u32; 4],
    reserved: [u32; 2],
}

pub struct CameraHandle {
    tx: Sender<WorkerCommand>,
    rx: Receiver<WorkerEvent>,
}

impl CameraHandle {
    pub fn spawn(waker: rune::Waker) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCommand>();
        let (evt_tx, evt_rx) = mpsc::channel::<WorkerEvent>();

        std::thread::Builder::new()
            .name("insta360-ctrl".into())
            .spawn(move || {
                let mut dev = Insta360Device::discover();
                let mut snap = dev.read_snapshot(None);
                let mut saved_pre_deskview: Option<(i32, i32, i32)> = None;
                let mut saved_pre_privacy: Option<(i32, i32, i32, VideoMode)> = None;
                let _ = evt_tx.send(WorkerEvent::State(snap.clone()));
                if let Some(ref info) = snap.info {
                    let _ = evt_tx.send(WorkerEvent::Log(log_entry(
                        "USB",
                        format!(
                            "Connected {} ({:04x}:{:04x}) on {} FW {}",
                            info.product_name,
                            info.vendor_id,
                            info.product_id,
                            info.video_path,
                            info.firmware
                        ),
                        false,
                    )));
                } else {
                    let _ = evt_tx.send(WorkerEvent::Log(log_entry(
                        "USB",
                        "No Insta360 Link camera found on /dev/video*".to_string(),
                        true,
                    )));
                }
                waker();

                while let Ok(cmd) = cmd_rx.recv() {
                    let mut refresh_after = false;
                    match cmd {
                        WorkerCommand::Refresh => {
                            dev = Insta360Device::discover();
                            refresh_after = true;
                            push_log(&evt_tx, "USB", "Refreshed device & controls", false);
                        }
                        WorkerCommand::StepPanTilt { d_pan, d_tilt } => {
                            let cur_pan = dev.get_ctrl(V4L2_CID_PAN_ABSOLUTE).unwrap_or(snap.pan);
                            let cur_tilt = dev.get_ctrl(V4L2_CID_TILT_ABSOLUTE).unwrap_or(snap.tilt);
                            let next_pan = (cur_pan + d_pan).clamp(snap.pan_range.min, snap.pan_range.max);
                            let next_tilt = (cur_tilt + d_tilt).clamp(snap.tilt_range.min, snap.tilt_range.max);
                            let r = if d_pan != 0 {
                                dev.set_ctrl(V4L2_CID_PAN_ABSOLUTE, next_pan)
                            } else {
                                Ok(())
                            }
                            .and_then(|_| {
                                if d_tilt != 0 {
                                    dev.set_ctrl(V4L2_CID_TILT_ABSOLUTE, next_tilt)
                                } else {
                                    Ok(())
                                }
                            });
                            snap.pan = next_pan;
                            snap.tilt = next_tilt;
                            log_result(
                                &evt_tx,
                                "PTZ",
                                &format!("step -> pan={:.1}°, tilt={:.1}°", next_pan as f32 / 3600.0, next_tilt as f32 / 3600.0),
                                r,
                            );
                        }
                        WorkerCommand::ResetGimbal => {
                            let r1 = dev.set_ctrl(V4L2_CID_PAN_ABSOLUTE, 0);
                            let r2 = dev.set_ctrl(V4L2_CID_TILT_ABSOLUTE, 0);
                            let r3 = dev.set_ctrl(V4L2_CID_ZOOM_ABSOLUTE, 100);
                            let r4 = dev.set_video_mode(VideoMode::Normal).map(|_| ());
                            log_result(&evt_tx, "GIMBAL", "reset home + 1.0x", r1.and(r2).and(r3).and(r4));
                            refresh_after = true;
                        }
                        WorkerCommand::SetZoom(z) => {
                            let clamped = z.clamp(snap.zoom_range.min, snap.zoom_range.max);
                            let r = dev.set_ctrl(V4L2_CID_ZOOM_ABSOLUTE, clamped);
                            snap.zoom = clamped;
                            log_result(&evt_tx, "ZOOM", &format!("{:.2}x", clamped as f32 / 100.0), r);
                        }
                        WorkerCommand::SetAutoFocus(on) => {
                            let r = dev.set_ctrl(V4L2_CID_FOCUS_AUTO, i32::from(on));
                            snap.auto_focus = on;
                            if !on {
                                if let Ok(cur) = dev.get_ctrl(V4L2_CID_FOCUS_ABSOLUTE) {
                                    snap.focus = cur;
                                }
                            }
                            log_result(&evt_tx, "FOCUS", &format!("auto={on}"), r);
                        }
                        WorkerCommand::SetFocus(val) => {
                            let clamped = val.clamp(snap.focus_range.min, snap.focus_range.max);
                            if snap.auto_focus {
                                let _ = dev.set_ctrl(V4L2_CID_FOCUS_AUTO, 0);
                                snap.auto_focus = false;
                            }
                            let r = dev.set_ctrl(V4L2_CID_FOCUS_ABSOLUTE, clamped);
                            snap.focus = clamped;
                            log_result(&evt_tx, "FOCUS", &format!("manual={clamped}"), r);
                        }
                        WorkerCommand::SetAutoWb(on) => {
                            let r = dev.set_ctrl(V4L2_CID_AUTO_WHITE_BALANCE, i32::from(on));
                            snap.auto_wb = on;
                            if !on {
                                if let Ok(cur) = dev.get_ctrl(V4L2_CID_WHITE_BALANCE_TEMPERATURE) {
                                    snap.wb_temp = cur;
                                }
                            }
                            log_result(&evt_tx, "WB", &format!("auto={on}"), r);
                        }
                        WorkerCommand::SetWbTemp(k) => {
                            let clamped = k.clamp(snap.wb_range.min, snap.wb_range.max);
                            if snap.auto_wb {
                                let _ = dev.set_ctrl(V4L2_CID_AUTO_WHITE_BALANCE, 0);
                                snap.auto_wb = false;
                            }
                            let r = dev.set_ctrl(V4L2_CID_WHITE_BALANCE_TEMPERATURE, clamped);
                            snap.wb_temp = clamped;
                            log_result(&evt_tx, "WB", &format!("temp={clamped}K"), r);
                        }
                        WorkerCommand::SetBrightness(v) => {
                            let r = dev.set_ctrl(V4L2_CID_BRIGHTNESS, v.clamp(0, 100));
                            snap.brightness = v.clamp(0, 100);
                            log_result(&evt_tx, "IMG", &format!("brightness={v}"), r);
                        }
                        WorkerCommand::SetContrast(v) => {
                            let r = dev.set_ctrl(V4L2_CID_CONTRAST, v.clamp(0, 100));
                            snap.contrast = v.clamp(0, 100);
                            log_result(&evt_tx, "IMG", &format!("contrast={v}"), r);
                        }
                        WorkerCommand::SetSaturation(v) => {
                            let r = dev.set_ctrl(V4L2_CID_SATURATION, v.clamp(0, 100));
                            snap.saturation = v.clamp(0, 100);
                            log_result(&evt_tx, "IMG", &format!("saturation={v}"), r);
                        }
                        WorkerCommand::SetHue(v) => {
                            let r = dev.set_ctrl(V4L2_CID_HUE, v.clamp(-15, 15));
                            snap.hue = v.clamp(-15, 15);
                            log_result(&evt_tx, "IMG", &format!("hue={v}"), r);
                        }
                        WorkerCommand::SetSharpness(v) => {
                            let r = dev.set_ctrl(V4L2_CID_SHARPNESS, v.clamp(0, 100));
                            snap.sharpness = v.clamp(0, 100);
                            log_result(&evt_tx, "IMG", &format!("sharpness={v}"), r);
                        }
                        WorkerCommand::SetPowerLine(freq) => {
                            let r = dev.set_ctrl(V4L2_CID_POWER_LINE_FREQUENCY, freq as i32);
                            snap.power_line = freq;
                            log_result(&evt_tx, "IMG", &format!("power_line={}", freq.label()), r);
                        }
                        WorkerCommand::SetEvComp(ev) => {
                            let clamped = ev.clamp(-3.0, 3.0);
                            let r = dev.set_ev_comp(clamped);
                            snap.ev_comp = clamped;
                            log_result(&evt_tx, "XU1:09", &format!("EV={clamped:+.1}"), r);
                        }
                        WorkerCommand::SetVideoMode(mode) => {
                            let prev_mode = snap.video_mode;
                            if mode == VideoMode::DeskView && prev_mode != VideoMode::DeskView {
                                let cur_pan = dev.get_ctrl(V4L2_CID_PAN_ABSOLUTE).unwrap_or(snap.pan);
                                let cur_tilt = dev.get_ctrl(V4L2_CID_TILT_ABSOLUTE).unwrap_or(snap.tilt);
                                let cur_zoom = dev.get_ctrl(V4L2_CID_ZOOM_ABSOLUTE).unwrap_or(snap.zoom);
                                saved_pre_deskview = Some((cur_pan, cur_tilt, cur_zoom));
                            }

                            let r = dev.set_video_mode(mode);
                            match r {
                                Ok(settled) => {
                                    snap.video_mode = settled;
                                    if settled == VideoMode::DeskView {
                                        // Link 2 FW v3.2.7.8 enters the DeskView ISP orientation on mode=6
                                        // without moving the gimbal motor; explicitly pitch downward.
                                        let target_tilt = (snap.deskview_tilt_deg * 3600)
                                            .clamp(snap.tilt_range.min, snap.tilt_range.max);
                                        let cur_tilt = dev.get_ctrl(V4L2_CID_TILT_ABSOLUTE).unwrap_or(0);
                                        if cur_tilt > -90_000 {
                                            let _ = dev.set_ctrl(V4L2_CID_TILT_ABSOLUTE, target_tilt);
                                            snap.tilt = target_tilt;
                                        }
                                        push_log(
                                            &evt_tx,
                                            "XU1:02",
                                            &format!("OK  mode=DeskView tilt={}°", snap.deskview_tilt_deg),
                                            false,
                                        );
                                    } else if prev_mode == VideoMode::DeskView && settled == VideoMode::Normal {
                                        if let Some((pan, tilt, zoom)) = saved_pre_deskview.take() {
                                            let _ = dev.set_ctrl(V4L2_CID_PAN_ABSOLUTE, pan);
                                            let _ = dev.set_ctrl(V4L2_CID_TILT_ABSOLUTE, tilt);
                                            let _ = dev.set_ctrl(V4L2_CID_ZOOM_ABSOLUTE, zoom);
                                            snap.pan = pan;
                                            snap.tilt = tilt;
                                            snap.zoom = zoom;
                                        }
                                        push_log(&evt_tx, "XU1:02", "OK  mode=Normal (restored PTZ)", false);
                                    } else if settled == mode {
                                        push_log(&evt_tx, "XU1:02", &format!("OK  mode={}", settled.label()), false);
                                    } else {
                                        push_log(
                                            &evt_tx,
                                            "XU1:02",
                                            &format!("WARN requested {}, camera settled at {}", mode.label(), settled.label()),
                                            true,
                                        );
                                    }
                                    let _ = evt_tx.send(WorkerEvent::State(snap.clone()));
                                    waker();
                                }
                                Err(e) => {
                                    push_log(&evt_tx, "XU1:02", &format!("ERR mode={}: {e}", mode.label()), true);
                                }
                            }
                            refresh_after = false;
                        }
                        WorkerCommand::SetDeskViewTilt(deg) => {
                            let clamped_deg = deg.clamp(-85, -15);
                            snap.deskview_tilt_deg = clamped_deg;
                            if snap.video_mode == VideoMode::DeskView {
                                let target = (clamped_deg * 3600).clamp(snap.tilt_range.min, snap.tilt_range.max);
                                let r = dev.set_ctrl(V4L2_CID_TILT_ABSOLUTE, target);
                                snap.tilt = target;
                                log_result(&evt_tx, "DESK", &format!("tilt={clamped_deg}°"), r);
                            } else {
                                push_log(&evt_tx, "DESK", &format!("default tilt={clamped_deg}°"), false);
                            }
                        }
                        WorkerCommand::SetCompositionStyle(style) => {
                            let r = dev.set_xu1_byte(0x13, style as u8);
                            snap.composition_style = style;
                            log_result(&evt_tx, "XU1:13", &format!("framing={}", style.label()), r);
                        }
                        WorkerCommand::SetTrackSpeed(speed) => {
                            let r = dev.set_xu1_byte(0x12, speed as u8);
                            snap.track_speed = speed;
                            log_result(&evt_tx, "XU1:12", &format!("speed={}", speed.label()), r);
                        }
                        WorkerCommand::SetExtendFunc { func, enable } => {
                            let r = dev.set_extend_func(func, enable);
                            if r.is_ok() {
                                let mask = 1u16 << (func as u8);
                                if enable {
                                    snap.extend_bits |= mask;
                                } else {
                                    snap.extend_bits &= !mask;
                                }
                            }
                            log_result(&evt_tx, "XU1:1B", &format!("{func:?}={enable}"), r);
                        }
                        WorkerCommand::SetAudioNr(enable) => {
                            let r = dev.set_xu1_byte(0x07, u8::from(enable));
                            snap.audio_nr = enable;
                            log_result(&evt_tx, "XU1:07", &format!("audio_nr={enable}"), r);
                        }
                        WorkerCommand::SetAudioMode(mode) => {
                            let r = dev.set_xu2_byte(0x14, mode as u8);
                            snap.audio_mode = mode;
                            log_result(&evt_tx, "XU2:14", &format!("audio_mode={}", mode.label()), r);
                        }
                        WorkerCommand::SetFilter(mode) => {
                            let r = dev.set_xu2_byte(0x16, mode as u8);
                            snap.filter_mode = mode;
                            log_result(&evt_tx, "XU2:16", &format!("filter={}", mode.label()), r);
                        }
                        WorkerCommand::SetPrivacy(enable) => {
                            if enable && !snap.privacy_mode {
                                let cur_pan = dev.get_ctrl(V4L2_CID_PAN_ABSOLUTE).unwrap_or(snap.pan);
                                let cur_tilt = dev.get_ctrl(V4L2_CID_TILT_ABSOLUTE).unwrap_or(snap.tilt);
                                let cur_zoom = dev.get_ctrl(V4L2_CID_ZOOM_ABSOLUTE).unwrap_or(snap.zoom);
                                saved_pre_privacy = Some((cur_pan, cur_tilt, cur_zoom, snap.video_mode));
                            }
                            let r = dev.set_privacy(enable);
                            snap.privacy_mode = enable;
                            if !enable && r.is_ok() {
                                std::thread::sleep(Duration::from_millis(250));
                                let (pan, tilt, zoom, mode) = saved_pre_privacy
                                    .take()
                                    .unwrap_or((0, 0, 100, VideoMode::Normal));
                                if mode != VideoMode::Normal {
                                    if let Ok(settled) = dev.set_video_mode(mode) {
                                        snap.video_mode = settled;
                                    }
                                }
                                let _ = dev.set_ctrl(V4L2_CID_PAN_ABSOLUTE, pan);
                                let _ = dev.set_ctrl(V4L2_CID_TILT_ABSOLUTE, tilt);
                                let _ = dev.set_ctrl(V4L2_CID_ZOOM_ABSOLUTE, zoom);
                                snap.pan = pan;
                                snap.tilt = tilt;
                                snap.zoom = zoom;
                                push_log(&evt_tx, "XU2:0F", "OK  privacy=false (cleared & restored PTZ)", false);
                            } else {
                                log_result(&evt_tx, "XU2:0F", &format!("privacy={enable}"), r);
                            }
                        }
                        WorkerCommand::SetMicMute(muted) => {
                            if let Some(ref src) = snap.mic_source {
                                let r = audio::set_mic_mute(src, muted);
                                if r.is_ok() {
                                    snap.mic_muted = muted;
                                }
                                log_result(&evt_tx, "MIC", &format!("muted={muted}"), r);
                            } else {
                                push_log(&evt_tx, "MIC", "No PipeWire Insta360 source found", true);
                            }
                        }
                        WorkerCommand::SetMicVolume(pct) => {
                            if let Some(ref src) = snap.mic_source {
                                let r = audio::set_mic_volume(src, pct);
                                if r.is_ok() {
                                    snap.mic_volume_pct = pct;
                                }
                                log_result(&evt_tx, "MIC", &format!("volume={pct}%"), r);
                            }
                        }
                        WorkerCommand::ApplyPreset(preset) => {
                            let _ = dev.set_video_mode(preset.video_mode);
                            let _ = dev.set_ctrl(V4L2_CID_PAN_ABSOLUTE, preset.pan);
                            let _ = dev.set_ctrl(V4L2_CID_TILT_ABSOLUTE, preset.tilt);
                            let _ = dev.set_ctrl(V4L2_CID_ZOOM_ABSOLUTE, preset.zoom);
                            let _ = dev.set_ctrl(V4L2_CID_FOCUS_AUTO, i32::from(preset.auto_focus));
                            if !preset.auto_focus {
                                let _ = dev.set_ctrl(V4L2_CID_FOCUS_ABSOLUTE, preset.focus);
                            }
                            let _ = dev.set_ctrl(V4L2_CID_AUTO_WHITE_BALANCE, i32::from(preset.auto_wb));
                            if !preset.auto_wb {
                                let _ = dev.set_ctrl(V4L2_CID_WHITE_BALANCE_TEMPERATURE, preset.wb_temp);
                            }
                            push_log(&evt_tx, "PRESET", &format!("Applied '{}'", preset.name), false);
                            refresh_after = true;
                        }
                        WorkerCommand::ScanXu { unit } => {
                            let entries = dev.scan_xu_readonly(unit);
                            push_log(
                                &evt_tx,
                                "DEBUG",
                                &format!("Read-only scan unit {unit}: {} selectors", entries.len()),
                                false,
                            );
                            let _ = evt_tx.send(WorkerEvent::XuScan { unit, entries });
                        }
                    }

                    if refresh_after {
                        let keep_dv = snap.deskview_tilt_deg;
                        let keep_priv = snap.privacy_mode;
                        std::thread::sleep(Duration::from_millis(120));
                        snap = dev.read_snapshot(Some(snap.video_mode));
                        snap.deskview_tilt_deg = keep_dv;
                        snap.privacy_mode = keep_priv;
                    }
                    let _ = evt_tx.send(WorkerEvent::State(snap.clone()));
                    waker();
                }
            })
            .ok();

        Self { tx: cmd_tx, rx: evt_rx }
    }

    pub fn send(&self, cmd: WorkerCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn drain_events(&self) -> Vec<WorkerEvent> {
        let mut out = Vec::new();
        while let Ok(evt) = self.rx.try_recv() {
            out.push(evt);
        }
        out
    }
}

struct Insta360Device {
    file: Option<File>,
    info: Option<CameraInfo>,
}

impl Insta360Device {
    fn discover() -> Self {
        let Ok(entries) = std::fs::read_dir("/sys/class/video4linux") else {
            return Self { file: None, info: None };
        };
        let mut candidates: Vec<(u32, PathBuf, String)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                let idx = name.strip_prefix("video")?.parse::<u32>().ok()?;
                Some((idx, e.path(), name))
            })
            .collect();
        candidates.sort_by_key(|(idx, _, _)| *idx);

        for (_, sys_path, dev_name) in candidates {
            let Ok(canon) = std::fs::canonicalize(sys_path.join("device")) else {
                continue;
            };
            let Some(usb_dir) = canon.parent() else {
                continue;
            };
            let vid = read_hex_u16(usb_dir.join("idVendor")).unwrap_or(0);
            let pid = read_hex_u16(usb_dir.join("idProduct")).unwrap_or(0);
            if vid != INSTA360_VID || !(0x4c01..=0x4c06).contains(&pid) {
                continue;
            }
            // Skip secondary metadata nodes (`index != 0`).
            let node_idx = std::fs::read_to_string(sys_path.join("index"))
                .unwrap_or_default()
                .trim()
                .to_string();
            if !node_idx.is_empty() && node_idx != "0" {
                continue;
            }

            let video_path = format!("/dev/{dev_name}");
            let Ok(file) = OpenOptions::new().read(true).write(true).open(&video_path) else {
                continue;
            };

            let unit_ids = std::fs::read(usb_dir.join("descriptors"))
                .ok()
                .map(|raw| {
                    let slice = if raw.len() > 18 && raw[0] == 18 && raw[1] == 1 {
                        &raw[18..]
                    } else {
                        &raw[..]
                    };
                    parse_uvc_units(slice)
                })
                .unwrap_or_default();

            let product_name = std::fs::read_to_string(usb_dir.join("product"))
                .unwrap_or_else(|_| "Insta360 Link 2".to_string())
                .trim()
                .to_string();

            let formats = enumerate_mjpeg_formats(&file);
            let (firmware, serial) = read_device_strings(&file, &unit_ids);

            return Self {
                file: Some(file),
                info: Some(CameraInfo {
                    video_path,
                    vendor_id: vid,
                    product_id: pid,
                    product_name,
                    firmware,
                    serial,
                    unit_ids,
                    formats,
                }),
            };
        }

        Self { file: None, info: None }
    }

    fn units(&self) -> UvcUnitIds {
        self.info.as_ref().map(|i| i.unit_ids).unwrap_or_default()
    }

    fn read_snapshot(&self, fallback_mode: Option<VideoMode>) -> CameraSnapshot {
        let mut s = CameraSnapshot::default();
        if let Some(prev) = fallback_mode {
            s.video_mode = prev;
        }
        let mic = audio::query_mic_status();
        s.mic_source = mic.source_name;
        s.mic_muted = mic.muted;
        s.mic_volume_pct = mic.volume_pct;

        let Some(ref info) = self.info else {
            return s;
        };
        s.connected = true;
        s.info = Some(info.clone());

        if let Ok(r) = self.query_ctrl(V4L2_CID_PAN_ABSOLUTE) {
            s.pan_range = r;
        }
        if let Ok(r) = self.query_ctrl(V4L2_CID_TILT_ABSOLUTE) {
            s.tilt_range = r;
        }
        if let Ok(r) = self.query_ctrl(V4L2_CID_ZOOM_ABSOLUTE) {
            s.zoom_range = r;
        }
        if let Ok(r) = self.query_ctrl(V4L2_CID_FOCUS_ABSOLUTE) {
            s.focus_range = r;
        }
        if let Ok(r) = self.query_ctrl(V4L2_CID_WHITE_BALANCE_TEMPERATURE) {
            s.wb_range = r;
        }

        s.pan = self.get_ctrl(V4L2_CID_PAN_ABSOLUTE).unwrap_or(0);
        s.tilt = self.get_ctrl(V4L2_CID_TILT_ABSOLUTE).unwrap_or(0);
        s.zoom = self.get_ctrl(V4L2_CID_ZOOM_ABSOLUTE).unwrap_or(100);
        s.auto_focus = self.get_ctrl(V4L2_CID_FOCUS_AUTO).unwrap_or(1) != 0;
        s.focus = self.get_ctrl(V4L2_CID_FOCUS_ABSOLUTE).unwrap_or(50);
        s.auto_wb = self.get_ctrl(V4L2_CID_AUTO_WHITE_BALANCE).unwrap_or(1) != 0;
        s.wb_temp = self.get_ctrl(V4L2_CID_WHITE_BALANCE_TEMPERATURE).unwrap_or(5500);
        s.brightness = self.get_ctrl(V4L2_CID_BRIGHTNESS).unwrap_or(50);
        s.contrast = self.get_ctrl(V4L2_CID_CONTRAST).unwrap_or(50);
        s.saturation = self.get_ctrl(V4L2_CID_SATURATION).unwrap_or(50);
        s.hue = self.get_ctrl(V4L2_CID_HUE).unwrap_or(0);
        s.sharpness = self.get_ctrl(V4L2_CID_SHARPNESS).unwrap_or(50);
        s.power_line = PowerLineFrequency::from_i32(self.get_ctrl(V4L2_CID_POWER_LINE_FREQUENCY).unwrap_or(1));

        let u = self.units();
        if let Ok(vm) = self.xu_get_cur(u.extension_unit_id, 0x02) {
            if let Some(&m) = vm.first() {
                if m != 0xff {
                    s.video_mode = VideoMode::from_u8(m);
                }
            }
        }
        if let Ok(ev) = self.xu_get_cur(u.extension_unit_id, 0x09) {
            if ev.len() >= 2 {
                s.ev_comp = i16::from_le_bytes([ev[0], ev[1]]) as f32 / 100.0;
            }
        }
        if let Ok(ts) = self.xu_get_cur(u.extension_unit_id, 0x12) {
            if let Some(&b) = ts.first() {
                s.track_speed = TrackSpeed::from_u8(b);
            }
        }
        if let Ok(cs) = self.xu_get_cur(u.extension_unit_id, 0x13) {
            if let Some(&b) = cs.first() {
                s.composition_style = CompositionStyle::from_u8(b);
            }
        }
        if let Ok(ext) = self.xu_get_cur(u.extension_unit_id, 0x1b) {
            if ext.len() >= 2 {
                s.extend_bits = u16::from_le_bytes([ext[0], ext[1]]);
            }
        }
        if let Ok(nr) = self.xu_get_cur(u.extension_unit_id, 0x07) {
            s.audio_nr = nr.first().copied().unwrap_or(0) != 0;
        }
        if let Ok(am) = self.xu_get_cur(u.extension_unit2_id, 0x14) {
            s.audio_mode = AudioCaptureMode::from_u8(am.first().copied().unwrap_or(1));
        }
        if let Ok(fm) = self.xu_get_cur(u.extension_unit2_id, 0x16) {
            s.filter_mode = FilterMode::from_u8(fm.first().copied().unwrap_or(0));
        }
        // NOTE: XU2:0x0f GET_CUR on Link 2 FW v3.2.7.8_build2 returns stale bytes from a shared
        // firmware buffer, so privacy_mode is tracked in software instead of polled here.
        s
    }

    fn get_ctrl(&self, id: u32) -> Result<i32, String> {
        let file = self.file.as_ref().ok_or("camera disconnected")?;
        let mut ctrl = V4l2Control { id, value: 0 };
        let rc = unsafe { libc::ioctl(file.as_raw_fd(), VIDIOC_G_CTRL, &mut ctrl) };
        if rc < 0 {
            Err(std::io::Error::last_os_error().to_string())
        } else {
            Ok(ctrl.value)
        }
    }

    fn set_ctrl(&self, id: u32, value: i32) -> Result<(), String> {
        let file = self.file.as_ref().ok_or("camera disconnected")?;
        let mut ctrl = V4l2Control { id, value };
        let rc = unsafe { libc::ioctl(file.as_raw_fd(), VIDIOC_S_CTRL, &mut ctrl) };
        if rc < 0 {
            Err(std::io::Error::last_os_error().to_string())
        } else {
            Ok(())
        }
    }

    fn query_ctrl(&self, id: u32) -> Result<CtrlRange, String> {
        let file = self.file.as_ref().ok_or("camera disconnected")?;
        let mut q = V4l2QueryCtrl {
            id,
            ctrl_type: 0,
            name: [0u8; 32],
            minimum: 0,
            maximum: 0,
            step: 1,
            default_value: 0,
            flags: 0,
            reserved: [0u32; 2],
        };
        let rc = unsafe { libc::ioctl(file.as_raw_fd(), VIDIOC_QUERYCTRL, &mut q) };
        if rc < 0 {
            Err(std::io::Error::last_os_error().to_string())
        } else {
            Ok(CtrlRange {
                min: q.minimum,
                max: q.maximum,
                step: q.step.max(1),
                default: q.default_value,
            })
        }
    }

    fn xu_query(&self, unit: u8, selector: u8, query: u8, buf: &mut [u8]) -> Result<(), String> {
        let file = self.file.as_ref().ok_or("camera disconnected")?;
        xu_query_file(file, unit, selector, query, buf)
    }

    fn xu_get_len(&self, unit: u8, selector: u8) -> Result<u16, String> {
        let mut b = [0u8; 2];
        self.xu_query(unit, selector, UVC_GET_LEN, &mut b)?;
        Ok(u16::from_le_bytes(b))
    }

    fn xu_get_cur(&self, unit: u8, selector: u8) -> Result<Vec<u8>, String> {
        let len = self.xu_get_len(unit, selector)? as usize;
        if len == 0 || len > 512 {
            return Err(format!("unexpected XU length {len}"));
        }
        let mut buf = vec![0u8; len];
        self.xu_query(unit, selector, UVC_GET_CUR, &mut buf)?;
        Ok(buf)
    }

    fn xu_set_cur(&self, unit: u8, selector: u8, data: &[u8]) -> Result<(), String> {
        let target_len = self.xu_get_len(unit, selector)? as usize;
        if target_len == 0 || target_len > 512 {
            return Err(format!("unexpected XU length {target_len}"));
        }
        let mut buf = vec![0u8; target_len];
        let copy_n = data.len().min(target_len);
        buf[..copy_n].copy_from_slice(&data[..copy_n]);
        self.xu_query(unit, selector, UVC_SET_CUR, &mut buf)
    }

    fn set_xu1_byte(&self, selector: u8, val: u8) -> Result<(), String> {
        self.xu_set_cur(self.units().extension_unit_id, selector, &[val])
    }

    fn set_xu2_byte(&self, selector: u8, val: u8) -> Result<(), String> {
        self.xu_set_cur(self.units().extension_unit2_id, selector, &[val])
    }

    fn set_ev_comp(&self, ev: f32) -> Result<(), String> {
        let raw = (ev * 100.0).round() as i16;
        self.xu_set_cur(self.units().extension_unit_id, 0x09, &raw.to_le_bytes())
    }

    fn set_extend_func(&self, func: ExtendFunction, enable: bool) -> Result<(), String> {
        let xu1 = self.units().extension_unit_id;
        let mut cur = self.xu_get_cur(xu1, 0x1b).unwrap_or_else(|_| vec![0u8; 2]);
        if cur.len() < 2 {
            cur.resize(2, 0);
        }
        let mut bits = u16::from_le_bytes([cur[0], cur[1]]);
        let mask = 1u16 << (func as u8);
        if enable {
            bits |= mask;
        } else {
            bits &= !mask;
        }
        let bytes = bits.to_le_bytes();
        cur[0] = bytes[0];
        cur[1] = bytes[1];
        self.xu_set_cur(xu1, 0x1b, &cur)
    }

    fn set_privacy(&self, enable: bool) -> Result<(), String> {
        let xu2 = self.units().extension_unit2_id;
        let len = self.xu_get_len(xu2, 0x0f).unwrap_or(2) as usize;
        if len >= 2 {
            // Link 2 FW v3.2.7.8_build2: XU2:0x0f is write-only (GET_CUR leaks stale bytes).
            // Writing [0x02, 0x01] engages privacy sleep; writing [0x02, 0x00] left byte[0]=0x02
            // stuck in privacy mode, so disabling sends [0x00, 0x00] followed by PTZ restore.
            let mut buf = vec![0u8; len];
            if enable {
                buf[0] = 0x02;
                buf[1] = 0x01;
            }
            self.xu_set_cur(xu2, 0x0f, &buf)
        } else {
            self.xu_set_cur(xu2, 0x0f, &[u8::from(enable)])
        }
    }

    fn set_video_mode(&self, mode: VideoMode) -> Result<VideoMode, String> {
        let u = self.units();
        // When enabling AI Tracking, try to lock onto the first detected person via XU2:0x18 -> XU1:0x15,
        // waiting briefly so the firmware does not drop the subsequent mode write.
        if mode == VideoMode::AutoTracking {
            if let Ok(objs) = self.xu_get_cur(u.extension_unit2_id, 0x18) {
                let count = objs.first().copied().unwrap_or(0).min(6) as usize;
                if count > 0 && objs.len() >= 9 {
                    let x = u16::from_le_bytes([objs[1], objs[2]]) as f32;
                    let y = u16::from_le_bytes([objs[3], objs[4]]) as f32;
                    let w = u16::from_le_bytes([objs[5], objs[6]]) as f32;
                    let h = u16::from_le_bytes([objs[7], objs[8]]) as f32;
                    let cx = ((x + w * 0.5) / 10000.0).clamp(0.05, 0.95);
                    let cy = ((y + h * 0.5) / 10000.0).clamp(0.05, 0.95);
                    let mut target = [0u8; 16];
                    target[0..4].copy_from_slice(&cx.to_le_bytes());
                    target[4..8].copy_from_slice(&cy.to_le_bytes());
                    let _ = self.xu_set_cur(u.extension_unit_id, 0x15, &target);
                    std::thread::sleep(Duration::from_millis(80));
                }
            }
        }

        // Preserve firmware-specific bytes in the 61-byte XU1:0x02 record, clearing byte[1] = 0
        // (verified on Link 2 FW v3.2.7.8_build2: required so DeskView / AI Tracking / etc. trigger).
        let mut buf = self.xu_get_cur(u.extension_unit_id, 0x02)?;
        if buf.len() < 2 {
            return Err("empty video mode buffer".to_string());
        }
        buf[0] = mode as u8;
        buf[1] = 0;
        self.xu_set_cur(u.extension_unit_id, 0x02, &buf)?;

        // Firmware reports 0xff while transitioning (0.3s for AI Tracking, ~0.9s for DeskView, ~1.8s for Whiteboard).
        // Poll until settled so we never misreport 0xff as Normal.
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(120));
            if let Ok(cur) = self.xu_get_cur(u.extension_unit_id, 0x02) {
                if let Some(&b0) = cur.first() {
                    if b0 != 0xff {
                        return Ok(VideoMode::from_u8(b0));
                    }
                }
            }
        }
        Ok(mode)
    }

    /// Strictly read-only diagnostic scan of a UVC Extension Unit's selectors.
    fn scan_xu_readonly(&self, unit: u8) -> Vec<XuScanEntry> {
        let mut out = Vec::new();
        for selector in 1u8..=0x20 {
            let Ok(len) = self.xu_get_len(unit, selector) else {
                continue;
            };
            if len == 0 {
                continue;
            }
            let mut info_byte = [0u8; 1];
            let info = self
                .xu_query(unit, selector, UVC_GET_INFO, &mut info_byte)
                .ok()
                .map(|_| info_byte[0]);

            let (hex_preview, ascii_preview) = if info.map(|i| (i & 0x01) != 0).unwrap_or(true) && len <= 262 {
                let mut buf = vec![0u8; len as usize];
                if self.xu_query(unit, selector, UVC_GET_CUR, &mut buf).is_ok() {
                    let show = buf.len().min(16);
                    let hex = buf[..show]
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let suffix = if buf.len() > 16 { " …" } else { "" };
                    let ascii: String = buf[..buf.len().min(28)]
                        .iter()
                        .map(|&b| if (32..127).contains(&b) { b as char } else { '.' })
                        .collect();
                    (format!("{hex}{suffix}"), ascii)
                } else {
                    ("(read err)".to_string(), String::new())
                }
            } else {
                ("(write-only)".to_string(), String::new())
            };

            out.push(XuScanEntry { unit, selector, len, info, hex_preview, ascii_preview });
        }
        out
    }
}

fn xu_query_file(file: &File, unit: u8, selector: u8, query: u8, buf: &mut [u8]) -> Result<(), String> {
    let mut q = UvcXuControlQuery {
        unit,
        selector,
        query,
        size: buf.len() as u16,
        data: buf.as_mut_ptr(),
    };
    let rc = unsafe { libc::ioctl(file.as_raw_fd(), UVCIOC_CTRL_QUERY, &mut q) };
    if rc < 0 {
        Err(std::io::Error::last_os_error().to_string())
    } else {
        Ok(())
    }
}

fn read_device_strings(file: &File, units: &UvcUnitIds) -> (String, String) {
    let mut firmware = String::from("unknown");
    let mut serial = String::from("unknown");

    let mut len_buf = [0u8; 2];
    if xu_query_file(file, units.extension_unit_id, 0x03, UVC_GET_LEN, &mut len_buf).is_ok() {
        let len = u16::from_le_bytes(len_buf) as usize;
        if (10..=512).contains(&len) {
            let mut data = vec![0u8; len];
            if xu_query_file(file, units.extension_unit_id, 0x03, UVC_GET_CUR, &mut data).is_ok() {
                for part in data.split(|&b| b == 0) {
                    if let Ok(s) = std::str::from_utf8(part) {
                        if s.starts_with('v') && s.contains('.') && s.len() >= 5 {
                            firmware = s.trim().to_string();
                        }
                    }
                }
            }
        }
    }

    if xu_query_file(file, units.extension_unit_id, 0x0c, UVC_GET_LEN, &mut len_buf).is_ok() {
        let len = u16::from_le_bytes(len_buf) as usize;
        if (4..=64).contains(&len) {
            let mut data = vec![0u8; len];
            if xu_query_file(file, units.extension_unit_id, 0x0c, UVC_GET_CUR, &mut data).is_ok() {
                let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
                let s = String::from_utf8_lossy(&data[..end]).trim().to_string();
                if !s.is_empty() {
                    serial = s;
                }
            }
        }
    }

    (firmware, serial)
}

fn enumerate_mjpeg_formats(file: &File) -> Vec<CaptureFormat> {
    let mut has_mjpg = false;
    for idx in 0..8 {
        let mut desc = V4l2FmtDesc {
            index: idx,
            buf_type: V4L2_BUF_TYPE_VIDEO_CAPTURE,
            flags: 0,
            description: [0; 32],
            pixelformat: 0,
            mbus_code: 0,
            reserved: [0; 3],
        };
        let rc = unsafe { libc::ioctl(file.as_raw_fd(), VIDIOC_ENUM_FMT, &mut desc) };
        if rc < 0 {
            break;
        }
        if desc.pixelformat == MJPG_FOURCC {
            has_mjpg = true;
            break;
        }
    }
    if !has_mjpg {
        return default_formats();
    }

    let mut out = Vec::new();
    for idx in 0..32 {
        let mut fsz = V4l2FrmSizeEnum {
            index: idx,
            pixel_format: MJPG_FOURCC,
            size_type: 0,
            width: 0,
            height: 0,
            reserved2: [0; 4],
            reserved: [0; 2],
        };
        let rc = unsafe { libc::ioctl(file.as_raw_fd(), VIDIOC_ENUM_FRAMESIZES, &mut fsz) };
        if rc < 0 {
            break;
        }
        if fsz.size_type != V4L2_FRMSIZE_TYPE_DISCRETE {
            continue;
        }
        let mut fps_options = Vec::new();
        for fidx in 0..16 {
            let mut fiv = V4l2FrmIvalEnum {
                index: fidx,
                pixel_format: MJPG_FOURCC,
                width: fsz.width,
                height: fsz.height,
                ival_type: 0,
                numerator: 0,
                denominator: 0,
                reserved_union: [0; 4],
                reserved: [0; 2],
            };
            let rc2 = unsafe { libc::ioctl(file.as_raw_fd(), VIDIOC_ENUM_FRAMEINTERVALS, &mut fiv) };
            if rc2 < 0 {
                break;
            }
            if fiv.ival_type == V4L2_FRMIVAL_TYPE_DISCRETE && fiv.numerator > 0 {
                let fps = ((fiv.denominator as f64) / (fiv.numerator as f64)).round() as u32;
                if fps > 0 && !fps_options.contains(&fps) {
                    fps_options.push(fps);
                }
            }
        }
        fps_options.sort_by(|a, b| b.cmp(a));
        if !fps_options.is_empty() {
            out.push(CaptureFormat {
                width: fsz.width,
                height: fsz.height,
                fps_options,
            });
        }
    }

    if out.is_empty() {
        default_formats()
    } else {
        out.sort_by(|a, b| (b.width * b.height).cmp(&(a.width * a.height)));
        out
    }
}

fn default_formats() -> Vec<CaptureFormat> {
    vec![
        CaptureFormat { width: 3840, height: 2160, fps_options: vec![30, 25, 24] },
        CaptureFormat { width: 1920, height: 1080, fps_options: vec![60, 50, 30, 25, 24] },
        CaptureFormat { width: 1280, height: 720, fps_options: vec![60, 50, 30, 25, 24] },
    ]
}

fn parse_uvc_units(desc: &[u8]) -> UvcUnitIds {
    let mut ids = UvcUnitIds::default();
    let mut off = 0usize;
    let mut in_vc = false;
    while off + 2 <= desc.len() {
        let len = desc[off] as usize;
        let dtype = desc[off + 1];
        if len < 2 || off + len > desc.len() {
            break;
        }
        let d = &desc[off..off + len];
        if dtype == 0x04 && d.len() >= 9 {
            in_vc = d[5] == 0x0e && d[6] == 0x01;
            if in_vc {
                ids.control_interface = d[2];
            }
        } else if in_vc && dtype == 0x24 && d.len() >= 4 {
            match d[2] {
                0x02 if d.len() >= 6 => {
                    if u16::from_le_bytes([d[4], d[5]]) == 0x0201 {
                        ids.input_terminal_id = d[3];
                    }
                }
                0x05 => ids.processing_unit_id = d[3],
                0x06 if d.len() >= 20 => {
                    if &d[4..20] == XU1_GUID_BYTES {
                        ids.extension_unit_id = d[3];
                    } else if &d[4..20] == XU2_GUID_BYTES {
                        ids.extension_unit2_id = d[3];
                    }
                }
                _ => {}
            }
        }
        off += len;
    }
    ids
}

fn read_hex_u16(path: PathBuf) -> Option<u16> {
    let s = std::fs::read_to_string(path).ok()?;
    u16::from_str_radix(s.trim(), 16).ok()
}

fn log_entry(target: &str, message: String, is_error: bool) -> LogEntry {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let h = (secs / 3600) % 24;
    let m = (secs / 60) % 60;
    let s = secs % 60;
    LogEntry {
        timestamp: format!("{h:02}:{m:02}:{s:02}"),
        target: target.to_string(),
        message,
        is_error,
    }
}

fn push_log(tx: &Sender<WorkerEvent>, target: &str, msg: &str, is_error: bool) {
    let _ = tx.send(WorkerEvent::Log(log_entry(target, msg.to_string(), is_error)));
}

fn log_result(tx: &Sender<WorkerEvent>, target: &str, msg: &str, res: Result<(), String>) {
    match res {
        Ok(()) => push_log(tx, target, &format!("OK  {msg}"), false),
        Err(e) => push_log(tx, target, &format!("ERR {msg}: {e}"), true),
    }
}
