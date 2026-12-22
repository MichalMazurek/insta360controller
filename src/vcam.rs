use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

const VIDIOC_QUERYCAP: libc::c_ulong = 0x8068_5600;
const VIDIOC_G_FMT: libc::c_ulong = 0xc0d0_5604;
const VIDIOC_S_FMT: libc::c_ulong = 0xc0d0_5605;
const V4L2_BUF_TYPE_VIDEO_OUTPUT: u32 = 2;
const V4L2_CAP_VIDEO_OUTPUT: u32 = 0x0000_0002;
const V4L2_PIX_FMT_YUYV: u32 = 0x5659_5559;
const V4L2_PIX_FMT_NV12: u32 = 0x3231_564e;
const V4L2_FIELD_NONE: u32 = 1;

pub const VCAM_VIDEO_NR: &str = "10";
pub const VCAM_CARD_LABEL: &str = "Insta360 Link 2 Virtual";

/// Command to load `v4l2loopback` with Chrome/Meet/Zoom-compatible `exclusive_caps=1`.
pub const MODPROBE_HINT: &str =
    "sudo modprobe v4l2loopback video_nr=10 card_label=\"Insta360 Link 2 Virtual\" exclusive_caps=1";

#[derive(Debug, Clone)]
pub struct VcamStatus {
    pub device_found: bool,
    pub active: bool,
    pub loading_module: bool,
    pub device_path: Option<String>,
    pub card_label: Option<String>,
    pub pixel_fmt: String,
    pub width: u32,
    pub height: u32,
    pub error: Option<String>,
}

impl Default for VcamStatus {
    fn default() -> Self {
        Self {
            device_found: false,
            active: false,
            loading_module: false,
            device_path: None,
            card_label: None,
            pixel_fmt: String::new(),
            width: 0,
            height: 0,
            error: None,
        }
    }
}

#[derive(Debug, Clone)]
struct LoopbackDevice {
    path: String,
    label: String,
}

type FramePacket = (u32, u32, Vec<u8>, Vec<u8>);

/// Non-blocking virtual camera writer backed by `v4l2loopback` via raw V4L2 `write()`.
/// - Prefers `YUYV` (supported by Chromium, Meet, Zoom, Slack, Discord, Firefox, OBS), falls back to `NV12`.
/// - Verifies `V4L2_CAP_VIDEO_OUTPUT` and `v4l2 loopback` driver before opening so a real webcam is never written to.
/// - Drops stale frames via a latest-wins mailbox so the preview loop never blocks.
#[derive(Clone)]
pub struct VirtualCamera {
    enabled: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    mailbox: Arc<(Mutex<Option<FramePacket>>, Condvar)>,
    status: Arc<Mutex<VcamStatus>>,
    worker: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl VirtualCamera {
    pub fn new() -> Self {
        Self {
            enabled: Arc::new(AtomicBool::new(false)),
            stop_flag: Arc::new(AtomicBool::new(false)),
            mailbox: Arc::new((Mutex::new(None), Condvar::new())),
            status: Arc::new(Mutex::new(VcamStatus::default())),
            worker: Arc::new(Mutex::new(None)),
        }
    }

    pub fn status(&self) -> VcamStatus {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    /// Probes `/dev/video*` for a `v4l2loopback` device and updates status without starting streaming.
    pub fn probe(&self) -> bool {
        let found = find_loopback_device();
        if let Ok(mut st) = self.status.lock() {
            match found {
                Some(ref dev) => {
                    st.device_found = true;
                    st.device_path = Some(dev.path.clone());
                    st.card_label = Some(dev.label.clone());
                    if !st.active {
                        st.error = None;
                    }
                }
                None => {
                    st.device_found = false;
                    if !st.active {
                        st.device_path = None;
                        st.card_label = None;
                    }
                }
            }
        }
        found.is_some()
    }

    /// Automatically starts streaming if a `v4l2loopback` device is already loaded.
    pub fn try_auto_start(&self) {
        if self.probe() {
            let _ = self.start();
        }
    }

    /// Starts the dedicated `insta360-vcam` writer thread targeting the discovered `v4l2loopback` device.
    pub fn start(&self) -> Result<(), String> {
        let Some(dev) = find_loopback_device() else {
            let msg = "No v4l2loopback device found. Load v4l2loopback first.".to_string();
            if let Ok(mut st) = self.status.lock() {
                st.device_found = false;
                st.active = false;
                st.error = Some(msg.clone());
            }
            return Err(msg);
        };

        self.stop();
        self.stop_flag.store(false, Ordering::SeqCst);
        self.enabled.store(true, Ordering::SeqCst);

        if let Ok(mut st) = self.status.lock() {
            st.device_found = true;
            st.active = true;
            st.device_path = Some(dev.path.clone());
            st.card_label = Some(dev.label.clone());
            st.error = None;
        }

        let stop = self.stop_flag.clone();
        let enabled = self.enabled.clone();
        let mailbox = self.mailbox.clone();
        let status = self.status.clone();

        let handle = std::thread::Builder::new()
            .name("insta360-vcam".into())
            .spawn(move || writer_loop(dev, stop, enabled, mailbox, status))
            .map_err(|e| format!("Failed to spawn virtual camera thread: {e}"))?;

        if let Ok(mut slot) = self.worker.lock() {
            *slot = Some(handle);
        }
        Ok(())
    }

    /// Stops streaming and releases the writer fd so `exclusive_caps=1` consumers see stream end cleanly.
    pub fn stop(&self) {
        self.enabled.store(false, Ordering::SeqCst);
        self.stop_flag.store(true, Ordering::SeqCst);
        self.mailbox.1.notify_all();
        if let Ok(mut slot) = self.worker.lock() {
            if let Some(handle) = slot.take() {
                let _ = handle.join();
            }
        }
        if let Ok(mut mb) = self.mailbox.0.lock() {
            *mb = None;
        }
        if let Ok(mut st) = self.status.lock() {
            st.active = false;
            st.pixel_fmt.clear();
            st.width = 0;
            st.height = 0;
        }
    }

    /// Non-blocking submission from the preview thread. Zero allocations when disabled.
    #[inline]
    pub fn submit_nv12(&self, w: u32, h: u32, y: &[u8], uv: &[u8]) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        let (lock, cv) = &*self.mailbox;
        if let Ok(mut guard) = lock.try_lock() {
            *guard = Some((w, h, y.to_vec(), uv.to_vec()));
            cv.notify_one();
        }
    }

    /// Loads `v4l2loopback` via graphical `pkexec` prompt on a background thread and auto-starts streaming.
    pub fn load_module_async(&self, on_done: impl FnOnce(Result<(), String>) + Send + 'static) {
        let already = self
            .status
            .lock()
            .map(|s| s.loading_module)
            .unwrap_or(false);
        if already {
            return;
        }
        if let Ok(mut st) = self.status.lock() {
            st.loading_module = true;
            st.error = None;
        }
        let me = self.clone();
        std::thread::Builder::new()
            .name("insta360-vcam-modprobe".into())
            .spawn(move || {
                let res = Command::new("pkexec")
                    .args([
                        "modprobe",
                        "v4l2loopback",
                        &format!("video_nr={VCAM_VIDEO_NR}"),
                        &format!("card_label={VCAM_CARD_LABEL}"),
                        "exclusive_caps=1",
                    ])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .output();

                let outcome = match res {
                    Ok(out) if out.status.success() => {
                        // Give udev a brief moment to set permissions on /dev/video10.
                        for _ in 0..20 {
                            if me.probe() {
                                break;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(100));
                        }
                        std::thread::sleep(std::time::Duration::from_millis(150));
                        me.start()
                    }
                    Ok(out) => {
                        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                        if stderr.is_empty() {
                            Err("Authorization cancelled or modprobe failed.".to_string())
                        } else {
                            Err(stderr)
                        }
                    }
                    Err(e) => Err(format!("Failed to launch pkexec: {e}")),
                };

                if let Ok(mut st) = me.status.lock() {
                    st.loading_module = false;
                    if let Err(ref e) = outcome {
                        st.error = Some(e.clone());
                    }
                }
                on_done(outcome);
            })
            .ok();
    }
}

impl Default for VirtualCamera {
    fn default() -> Self {
        Self::new()
    }
}

struct NegotiatedFormat {
    width: u32,
    height: u32,
    pix_fmt: u32,
    bytes_per_line: usize,
    size_image: usize,
}

fn writer_loop(
    dev: LoopbackDevice,
    stop: Arc<AtomicBool>,
    enabled: Arc<AtomicBool>,
    mailbox: Arc<(Mutex<Option<FramePacket>>, Condvar)>,
    status: Arc<Mutex<VcamStatus>>,
) {
    let Some(c_path) = CString::new(dev.path.as_bytes()).ok() else {
        set_error(&status, "Invalid device path");
        enabled.store(false, Ordering::SeqCst);
        return;
    };

    let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC) };
    if fd < 0 {
        let err = std::io::Error::last_os_error();
        set_error(&status, &format!("Cannot open {}: {err}", dev.path));
        enabled.store(false, Ordering::SeqCst);
        return;
    }

    let mut cur_fmt: Option<NegotiatedFormat> = None;
    let mut out_buf: Vec<u8> = Vec::new();
    let (lock, cv) = &*mailbox;

    while !stop.load(Ordering::Relaxed) {
        let frame_opt = {
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(_) => break,
            };
            while guard.is_none() && !stop.load(Ordering::Relaxed) {
                guard = match cv.wait_timeout(guard, std::time::Duration::from_millis(80)) {
                    Ok((g, _)) => g,
                    Err(_) => {
                        unsafe { libc::close(fd) };
                        return;
                    }
                };
            }
            guard.take()
        };

        let Some((w, h, y, uv)) = frame_opt else {
            continue;
        };

        let need_fmt = match cur_fmt {
            Some(ref f) => f.width != w || f.height != h,
            None => true,
        };
        if need_fmt {
            match negotiate_format(fd, w, h) {
                Ok(fmt) => {
                    if let Ok(mut st) = status.lock() {
                        st.width = fmt.width;
                        st.height = fmt.height;
                        st.pixel_fmt = match fmt.pix_fmt {
                            V4L2_PIX_FMT_YUYV => "YUYV".into(),
                            V4L2_PIX_FMT_NV12 => "NV12".into(),
                            _ => format!("0x{:08x}", fmt.pix_fmt),
                        };
                        st.error = None;
                    }
                    out_buf.resize(fmt.size_image, 0);
                    cur_fmt = Some(fmt);
                }
                Err(e) => {
                    // Keep prior format if another consumer locked the resolution (EBUSY).
                    if cur_fmt.is_none() {
                        set_error(&status, &e);
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        continue;
                    }
                }
            }
        }

        let Some(ref fmt) = cur_fmt else {
            continue;
        };

        match fmt.pix_fmt {
            V4L2_PIX_FMT_YUYV => {
                nv12_to_yuyv(
                    w as usize,
                    h as usize,
                    &y,
                    &uv,
                    fmt.width as usize,
                    fmt.height as usize,
                    fmt.bytes_per_line,
                    &mut out_buf,
                );
            }
            V4L2_PIX_FMT_NV12 => {
                copy_nv12(
                    w as usize,
                    h as usize,
                    &y,
                    &uv,
                    fmt.width as usize,
                    fmt.height as usize,
                    fmt.bytes_per_line,
                    &mut out_buf,
                );
            }
            _ => continue,
        }

        let mut written = 0usize;
        let total = fmt.size_image.min(out_buf.len());
        let mut failed = false;
        while written < total && !stop.load(Ordering::Relaxed) {
            let n = unsafe {
                libc::write(
                    fd,
                    out_buf.as_ptr().add(written) as *const libc::c_void,
                    total - written,
                )
            };
            if n > 0 {
                written += n as usize;
            } else if n < 0 {
                let err = std::io::Error::last_os_error();
                match err.raw_os_error() {
                    Some(libc::EINTR) => continue,
                    Some(libc::EAGAIN) => {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                    _ => {
                        set_error(&status, &format!("Write failed on {}: {err}", dev.path));
                        failed = true;
                        break;
                    }
                }
            } else {
                break;
            }
        }
        if failed {
            break;
        }
    }

    unsafe { libc::close(fd) };
    enabled.store(false, Ordering::SeqCst);
    if let Ok(mut st) = status.lock() {
        st.active = false;
    }
}

fn set_error(status: &Arc<Mutex<VcamStatus>>, msg: &str) {
    if let Ok(mut st) = status.lock() {
        st.error = Some(msg.to_string());
    }
}

fn negotiate_format(fd: libc::c_int, w: u32, h: u32) -> Result<NegotiatedFormat, String> {
    for pix_fmt in [V4L2_PIX_FMT_YUYV, V4L2_PIX_FMT_NV12] {
        let mut fmt_buf = [0u8; 208];
        put_u32(&mut fmt_buf, 0, V4L2_BUF_TYPE_VIDEO_OUTPUT);
        put_u32(&mut fmt_buf, 8, w);
        put_u32(&mut fmt_buf, 12, h);
        put_u32(&mut fmt_buf, 16, pix_fmt);
        put_u32(&mut fmt_buf, 20, V4L2_FIELD_NONE);
        let bpl = if pix_fmt == V4L2_PIX_FMT_YUYV { w * 2 } else { w };
        let size = if pix_fmt == V4L2_PIX_FMT_YUYV {
            w * h * 2
        } else {
            w * h * 3 / 2
        };
        put_u32(&mut fmt_buf, 24, bpl);
        put_u32(&mut fmt_buf, 28, size);

        let ret = unsafe { libc::ioctl(fd, VIDIOC_S_FMT, fmt_buf.as_mut_ptr()) };
        if ret == 0 {
            let nw = get_u32(&fmt_buf, 8);
            let nh = get_u32(&fmt_buf, 12);
            let npix = get_u32(&fmt_buf, 16);
            let nbpl = get_u32(&fmt_buf, 24) as usize;
            let nsize = get_u32(&fmt_buf, 28) as usize;
            if (npix == V4L2_PIX_FMT_YUYV || npix == V4L2_PIX_FMT_NV12) && nw > 0 && nh > 0 {
                let min_bpl = if npix == V4L2_PIX_FMT_YUYV {
                    (nw * 2) as usize
                } else {
                    nw as usize
                };
                let eff_bpl = nbpl.max(min_bpl);
                let eff_size = nsize.max(if npix == V4L2_PIX_FMT_YUYV {
                    eff_bpl * nh as usize
                } else {
                    eff_bpl * nh as usize * 3 / 2
                });
                return Ok(NegotiatedFormat {
                    width: nw,
                    height: nh,
                    pix_fmt: npix,
                    bytes_per_line: eff_bpl,
                    size_image: eff_size,
                });
            }
        }
    }

    // Fallback: if another consumer locked the format (EBUSY), query current format.
    let mut fmt_buf = [0u8; 208];
    put_u32(&mut fmt_buf, 0, V4L2_BUF_TYPE_VIDEO_OUTPUT);
    if unsafe { libc::ioctl(fd, VIDIOC_G_FMT, fmt_buf.as_mut_ptr()) } == 0 {
        let nw = get_u32(&fmt_buf, 8);
        let nh = get_u32(&fmt_buf, 12);
        let npix = get_u32(&fmt_buf, 16);
        let nbpl = get_u32(&fmt_buf, 24) as usize;
        let nsize = get_u32(&fmt_buf, 28) as usize;
        if (npix == V4L2_PIX_FMT_YUYV || npix == V4L2_PIX_FMT_NV12) && nw > 0 && nh > 0 {
            let eff_bpl = nbpl.max(if npix == V4L2_PIX_FMT_YUYV {
                (nw * 2) as usize
            } else {
                nw as usize
            });
            let eff_size = nsize.max(if npix == V4L2_PIX_FMT_YUYV {
                eff_bpl * nh as usize
            } else {
                eff_bpl * nh as usize * 3 / 2
            });
            return Ok(NegotiatedFormat {
                width: nw,
                height: nh,
                pix_fmt: npix,
                bytes_per_line: eff_bpl,
                size_image: eff_size,
            });
        }
    }

    Err(format!(
        "Could not negotiate YUYV/NV12 format: {}",
        std::io::Error::last_os_error()
    ))
}

#[allow(clippy::too_many_arguments)]
fn nv12_to_yuyv(
    sw: usize,
    sh: usize,
    src_y: &[u8],
    src_uv: &[u8],
    dw: usize,
    dh: usize,
    dst_bpl: usize,
    dst: &mut [u8],
) {
    let shw = sw / 2;
    let dhw = dw / 2;
    if sw == dw && sh == dh {
        for r in 0..dh {
            let sy_row = r * sw;
            let suv_row = (r / 2) * shw * 2;
            let d_row = r * dst_bpl;
            for x in 0..dhw {
                let x2 = x * 2;
                let di = d_row + x * 4;
                let uvi = suv_row + x2;
                dst[di] = src_y[sy_row + x2];
                dst[di + 1] = src_uv[uvi];
                dst[di + 2] = src_y[sy_row + x2 + 1];
                dst[di + 3] = src_uv[uvi + 1];
            }
        }
    } else {
        for r in 0..dh {
            let sr = (r * sh) / dh;
            let sy_row = sr * sw;
            let suv_row = (sr / 2) * shw * 2;
            let d_row = r * dst_bpl;
            for x in 0..dhw {
                let sx0 = ((x * 2) * sw) / dw;
                let sx1 = ((x * 2 + 1) * sw) / dw;
                let uvi = suv_row + (sx0 / 2) * 2;
                let di = d_row + x * 4;
                dst[di] = src_y[sy_row + sx0];
                dst[di + 1] = src_uv[uvi];
                dst[di + 2] = src_y[sy_row + sx1];
                dst[di + 3] = src_uv[uvi + 1];
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn copy_nv12(
    sw: usize,
    sh: usize,
    src_y: &[u8],
    src_uv: &[u8],
    dw: usize,
    dh: usize,
    dst_bpl: usize,
    dst: &mut [u8],
) {
    let uv_base = dst_bpl * dh;
    if sw == dw && sh == dh {
        for r in 0..dh {
            let s = r * sw;
            let d = r * dst_bpl;
            dst[d..d + dw].copy_from_slice(&src_y[s..s + dw]);
        }
        let dhh = dh / 2;
        for r in 0..dhh {
            let s = r * sw;
            let d = uv_base + r * dst_bpl;
            dst[d..d + dw].copy_from_slice(&src_uv[s..s + dw]);
        }
    } else {
        for r in 0..dh {
            let sr = (r * sh) / dh;
            let sy_row = sr * sw;
            let d_row = r * dst_bpl;
            for x in 0..dw {
                dst[d_row + x] = src_y[sy_row + (x * sw) / dw];
            }
        }
        let dhh = dh / 2;
        let shw = sw / 2;
        let dhw = dw / 2;
        for r in 0..dhh {
            let sr = (r * (sh / 2)) / dhh;
            let suv_row = sr * shw * 2;
            let d_row = uv_base + r * dst_bpl;
            for x in 0..dhw {
                let sx = (x * shw) / dhw;
                dst[d_row + x * 2] = src_uv[suv_row + sx * 2];
                dst[d_row + x * 2 + 1] = src_uv[suv_row + sx * 2 + 1];
            }
        }
    }
}

fn find_loopback_device() -> Option<LoopbackDevice> {
    let entries = std::fs::read_dir("/sys/class/video4linux").ok()?;
    let mut best: Option<LoopbackDevice> = None;
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with("video"))
        .collect();
    names.sort();

    for name in names {
        let dev_path = format!("/dev/{name}");
        if !Path::new(&dev_path).exists() {
            continue;
        }
        let Ok(c_path) = CString::new(dev_path.as_bytes()) else {
            continue;
        };
        let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
        if fd < 0 {
            continue;
        }
        let mut cap = [0u8; 104];
        let ret = unsafe { libc::ioctl(fd, VIDIOC_QUERYCAP, cap.as_mut_ptr()) };
        unsafe { libc::close(fd) };
        if ret != 0 {
            continue;
        }

        let driver = c_str_from_slice(&cap[0..16]);
        let card = c_str_from_slice(&cap[16..48]);
        let caps = get_u32(&cap, 84);
        let dev_caps = get_u32(&cap, 88);
        let is_output = ((caps | dev_caps) & V4L2_CAP_VIDEO_OUTPUT) != 0;
        let is_loopback = driver.to_ascii_lowercase().contains("v4l2 loopback");
        if !is_output || !is_loopback {
            continue;
        }

        let card_lc = card.to_ascii_lowercase();
        let dev = LoopbackDevice {
            path: dev_path,
            label: if card.is_empty() {
                "Virtual Camera".to_string()
            } else {
                card
            },
        };
        if card_lc.contains("insta360") {
            return Some(dev);
        }
        if best.is_none() {
            best = Some(dev);
        }
    }
    best
}

fn c_str_from_slice(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

#[inline]
fn put_u32(buf: &mut [u8], off: usize, val: u32) {
    buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
}

#[inline]
fn get_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

// Keep OsStrExt imported cleanly on linux
#[allow(dead_code)]
fn _path_bytes(p: &Path) -> &[u8] {
    p.as_os_str().as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nv12_to_yuyv_exact_interleave() {
        let y = [10u8, 20, 30, 40, 50, 60, 70, 80];
        let uv = [100u8, 200, 110, 210];
        let mut out = [0u8; 16];
        nv12_to_yuyv(4, 2, &y, &uv, 4, 2, 8, &mut out);
        assert_eq!(
            out,
            [
                10, 100, 20, 200, 30, 110, 40, 210,
                50, 100, 60, 200, 70, 110, 80, 210,
            ]
        );
    }

    #[test]
    fn nv12_to_yuyv_scales_cleanly() {
        let y = vec![128u8; 16 * 8];
        let uv = vec![64u8; 16 * 4];
        let mut out = vec![0u8; 8 * 4 * 2];
        nv12_to_yuyv(16, 8, &y, &uv, 8, 4, 16, &mut out);
        assert!(out.chunks_exact(4).all(|p| p == [128, 64, 128, 64]));
    }
}
