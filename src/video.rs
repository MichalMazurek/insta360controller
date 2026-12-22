use crate::background::{
    BackgroundEngine, BgConfig, GpuBgStatus, shared_bg_config, shared_gpu_status,
};
use crate::vcam::VirtualCamera;
use rune::native_surface::{ByteFrame, ColorInfo, Format};
use rune::{NativeSurface, Waker};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

type Nv12Frame = (u32, u32, Vec<u8>, Vec<u8>);

/// Ultra-low-latency live camera capture into a Rune `NativeSurface`.
/// - Keeps a **single persistent** GPU RVM matting thread (`insta360-push`) across resolution/FPS switches
///   so background effects work seamlessly at 1080p60, 1080p30, 720p60, and 4K30.
/// - Cleanly kills & joins the previous capture reader thread before opening `/dev/video4` again.
pub struct VideoCapture {
    pub surface: NativeSurface,
    pub bg_config: Arc<Mutex<BgConfig>>,
    pub gpu_status: Arc<Mutex<GpuBgStatus>>,
    pub vcam: VirtualCamera,
    want_snapshot: Arc<AtomicBool>,
    latest_nv12: Arc<Mutex<Option<Nv12Frame>>>,
    frame_counter: Arc<AtomicU64>,
    mailbox: Arc<(Mutex<Option<Nv12Frame>>, Condvar)>,
    push_stop: Arc<AtomicBool>,
    push_thread: Option<JoinHandle<()>>,
    reader_stop: Arc<AtomicBool>,
    reader_child: Arc<Mutex<Option<Child>>>,
    reader_thread: Option<JoinHandle<()>>,
    active_path: Option<String>,
    active_width: u32,
    active_height: u32,
    active_fps: u32,
}

impl VideoCapture {
    pub fn new() -> Self {
        let surface = NativeSurface::new();
        let placeholder = make_placeholder_frame(960, 540, false);
        let _ = surface.push_bytes(placeholder, 0);
        Self {
            surface,
            bg_config: shared_bg_config(),
            gpu_status: shared_gpu_status(),
            vcam: VirtualCamera::new(),
            want_snapshot: Arc::new(AtomicBool::new(false)),
            latest_nv12: Arc::new(Mutex::new(None)),
            frame_counter: Arc::new(AtomicU64::new(0)),
            mailbox: Arc::new((Mutex::new(None), Condvar::new())),
            push_stop: Arc::new(AtomicBool::new(false)),
            push_thread: None,
            reader_stop: Arc::new(AtomicBool::new(false)),
            reader_child: Arc::new(Mutex::new(None)),
            reader_thread: None,
            active_path: None,
            active_width: 1920,
            active_height: 1080,
            active_fps: 30,
        }
    }

    pub fn set_waker(&self, waker: Waker) {
        self.surface.set_waker(waker);
    }

    pub fn push_headless_preview(&self, connected: bool) {
        let frame = make_placeholder_frame(960, 540, connected);
        let id = self.frame_counter.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.surface.push_bytes(frame, id);
    }

    /// Starts the persistent GPU matting + presentation thread exactly once.
    fn ensure_push_thread(&mut self) {
        if self.push_thread.is_some() {
            return;
        }
        self.push_stop.store(false, Ordering::SeqCst);
        let push_mailbox = self.mailbox.clone();
        let push_stop = self.push_stop.clone();
        let push_latest = self.latest_nv12.clone();
        let push_bg_cfg = self.bg_config.clone();
        let push_gpu_status = self.gpu_status.clone();
        let push_vcam = self.vcam.clone();
        let push_want_snap = self.want_snapshot.clone();
        let counter = self.frame_counter.clone();
        let surface = self.surface.clone();

        self.push_thread = std::thread::Builder::new()
            .name("insta360-push".into())
            .spawn(move || {
                // Strictly GPU-only initialization (RVM over WebGPU/Vulkan); never falls back to CPU.
                let mut bg_engine = match BackgroundEngine::try_init_gpu() {
                    Ok(engine) => {
                        if let Ok(mut st) = push_gpu_status.lock() {
                            st.available = true;
                            st.label = engine.backend_label.clone();
                        }
                        Some(engine)
                    }
                    Err(reason) => {
                        if let Ok(mut st) = push_gpu_status.lock() {
                            st.available = false;
                            st.label = reason;
                        }
                        None
                    }
                };

                let (lock, cv) = &*push_mailbox;
                while !push_stop.load(Ordering::Relaxed) {
                    let frame_opt = {
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        while guard.is_none() && !push_stop.load(Ordering::Relaxed) {
                            guard = match cv.wait_timeout(guard, std::time::Duration::from_millis(80)) {
                                Ok((g, _)) => g,
                                Err(_) => return,
                            };
                        }
                        guard.take()
                    };
                    let Some((w, h, mut y_plane, mut uv_plane)) = frame_opt else {
                        continue;
                    };
                    if let Some(ref mut engine) = bg_engine {
                        let cfg = push_bg_cfg
                            .lock()
                            .map(|g| g.clone())
                            .unwrap_or_default();
                        if cfg.effect != crate::types::BackgroundEffect::None {
                            engine.apply_nv12(w, h, &mut y_plane, &mut uv_plane, &cfg);
                        }
                    }
                    push_vcam.submit_nv12(w, h, &y_plane, &uv_plane);
                    if push_want_snap.swap(false, Ordering::AcqRel) {
                        if let Ok(mut l) = push_latest.lock() {
                            *l = Some((w, h, y_plane.clone(), uv_plane.clone()));
                        }
                    }
                    let id = counter.fetch_add(1, Ordering::Relaxed) + 1;
                    let frame = ByteFrame::new(
                        w,
                        h,
                        Format::Nv12Full,
                        ColorInfo::default(),
                        [y_plane, uv_plane],
                    );
                    let _ = surface.push_bytes(frame, id);
                }
            })
            .ok();
    }

    pub fn start(&mut self, video_path: &str, width: u32, height: u32, fps: u32) {
        if self.active_path.as_deref() == Some(video_path)
            && self.active_width == width
            && self.active_height == height
            && self.active_fps == fps
        {
            return;
        }
        self.stop_reader();
        self.ensure_push_thread();

        self.active_path = Some(video_path.to_string());
        self.active_width = width;
        self.active_height = height;
        self.active_fps = fps;
        self.reader_stop.store(false, Ordering::SeqCst);

        let (out_w, out_h) = if width > 1920 {
            let scaled_h = ((height as f64 * 1920.0 / width as f64).round() as u32) & !1;
            (1920, scaled_h.max(240))
        } else {
            (width & !1, height & !1)
        };

        let dev = video_path.to_string();
        let stop_flag = self.reader_stop.clone();
        let child_slot = self.reader_child.clone();
        let mailbox = self.mailbox.clone();

        self.reader_thread = std::thread::Builder::new()
            .name("insta360-video".into())
            .spawn(move || {
                let y_len = (out_w as usize) * (out_h as usize);
                let uv_len = y_len / 2;

                for attempt in 0..4 {
                    if stop_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    if attempt > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(250));
                        if stop_flag.load(Ordering::Relaxed) {
                            break;
                        }
                    }

                    let mut cmd = if has_gst_launch() {
                        let mut c = Command::new("gst-launch-1.0");
                        c.arg("-q")
                            .args(["v4l2src", &format!("device={dev}"), "io-mode=2", "!"])
                            .arg(format!("image/jpeg,width={width},height={height},framerate={fps}/1"))
                            .args(["!", "queue", "max-size-buffers=1", "leaky=downstream", "!"])
                            .args(["jpegdec", "!"])
                            .args(["queue", "max-size-buffers=1", "leaky=downstream", "!"]);
                        if out_w != width || out_h != height {
                            c.args(["videoscale", "method=0", "!"])
                                .args(["videoconvert", "!"])
                                .arg(format!("video/x-raw,format=NV12,width={out_w},height={out_h}"));
                        } else {
                            c.args(["videoconvert", "!"])
                                .arg(format!("video/x-raw,format=NV12,width={out_w},height={out_h}"));
                        }
                        c.args(["!", "fdsink", "fd=1", "sync=false"]);
                        c
                    } else {
                        let mut c = Command::new("ffmpeg");
                        c.args([
                            "-hide_banner",
                            "-loglevel",
                            "error",
                            "-fflags",
                            "nobuffer",
                            "-flags",
                            "low_delay",
                            "-probesize",
                            "32",
                            "-analyzeduration",
                            "0",
                            "-thread_queue_size",
                            "1",
                            "-f",
                            "v4l2",
                            "-input_format",
                            "mjpeg",
                            "-video_size",
                            &format!("{width}x{height}"),
                            "-framerate",
                            &fps.to_string(),
                            "-i",
                            &dev,
                            "-vf",
                            &format!("scale={out_w}:{out_h}:flags=fast_bilinear"),
                            "-pix_fmt",
                            "nv12",
                            "-flush_packets",
                            "1",
                            "-f",
                            "rawvideo",
                            "-",
                        ]);
                        c
                    };

                    cmd.stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null());

                    let mut child = match cmd.spawn() {
                        Ok(c) => c,
                        Err(_) => continue,
                    };
                    let Some(mut stdout) = child.stdout.take() else {
                        let _ = child.kill();
                        continue;
                    };
                    if let Ok(mut guard) = child_slot.lock() {
                        *guard = Some(child);
                    }

                    let mut got_frame = false;
                    while !stop_flag.load(Ordering::Relaxed) {
                        let mut y_buf = vec![0u8; y_len];
                        let mut uv_buf = vec![0u8; uv_len];
                        if stdout.read_exact(&mut y_buf).is_err()
                            || stdout.read_exact(&mut uv_buf).is_err()
                        {
                            break;
                        }
                        got_frame = true;
                        let (lock, cv) = &*mailbox;
                        if let Ok(mut guard) = lock.lock() {
                            *guard = Some((out_w, out_h, y_buf, uv_buf));
                            cv.notify_one();
                        }
                    }

                    if let Ok(mut guard) = child_slot.lock() {
                        if let Some(mut c) = guard.take() {
                            let _ = c.kill();
                            let _ = c.wait();
                        }
                    }

                    if got_frame || stop_flag.load(Ordering::Relaxed) {
                        break;
                    }
                }
            })
            .ok();
    }

    /// Stops only the V4L2 reader thread and kills its child process so `/dev/video4` is released
    /// cleanly before reopening at a new resolution/FPS, while keeping the GPU engine alive.
    fn stop_reader(&mut self) {
        self.reader_stop.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.reader_child.lock() {
            if let Some(mut child) = guard.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
        self.active_path = None;
    }

    pub fn stop(&mut self) {
        self.stop_reader();
        self.vcam.stop();
        self.push_stop.store(true, Ordering::SeqCst);
        self.mailbox.1.notify_all();
        if let Some(handle) = self.push_thread.take() {
            let _ = handle.join();
        }
    }

    pub fn save_snapshot(&self) -> Result<PathBuf, String> {
        self.want_snapshot.store(true, Ordering::Release);
        for _ in 0..20 {
            if self
                .latest_nv12
                .lock()
                .ok()
                .and_then(|g| g.as_ref().map(|_| ()))
                .is_some()
                && !self.want_snapshot.load(Ordering::Acquire)
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        let (w, h, y, uv) = self
            .latest_nv12
            .lock()
            .map_err(|_| "snapshot lock poisoned".to_string())?
            .clone()
            .ok_or_else(|| "no live video frame yet".to_string())?;

        let pics_dir = std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|h| h.join("Pictures"))
            .unwrap_or_else(|| PathBuf::from("."));
        let _ = std::fs::create_dir_all(&pics_dir);
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let out_path = pics_dir.join(format!("insta360-link2-{ts}.png"));

        let mut child = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "nv12",
                "-s",
                &format!("{w}x{h}"),
                "-i",
                "-",
                "-frames:v",
                "1",
            ])
            .arg(&out_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to launch ffmpeg: {e}"))?;

        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            stdin
                .write_all(&y)
                .and_then(|_| stdin.write_all(&uv))
                .map_err(|e| format!("failed to write frame: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("ffmpeg wait failed: {e}"))?;
        if out.status.success() {
            Ok(out_path)
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }
}

impl Drop for VideoCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

fn has_gst_launch() -> bool {
    Command::new("gst-launch-1.0")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn make_placeholder_frame(w: u32, h: u32, connected: bool) -> ByteFrame {
    let mut data = vec![0u8; (w as usize) * (h as usize) * 4];
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.46;
    let max_d = (cx * cx + cy * cy).sqrt();

    for y in 0..h {
        let fy = y as f32;
        for x in 0..w {
            let fx = x as f32;
            let dx = fx - cx;
            let dy = fy - cy;
            let d = (dx * dx + dy * dy).sqrt() / max_d;

            let glow = (1.0 - d * 1.15).clamp(0.0, 1.0);
            let mut r = 18.0 + glow * (if connected { 26.0 } else { 14.0 });
            let mut g = 20.0 + glow * (if connected { 38.0 } else { 16.0 });
            let mut b = 22.0 + glow * (if connected { 32.0 } else { 19.0 });

            let ring_d = (dx * dx + dy * dy).sqrt();
            if (ring_d - 64.0).abs() < 1.1 || (ring_d - 120.0).abs() < 0.8 {
                let mix = if (ring_d - 64.0).abs() < 1.1 { 0.35 } else { 0.14 };
                r = r * (1.0 - mix) + 16.0 * mix;
                g = g * (1.0 - mix) + 201.0 * mix;
                b = b * (1.0 - mix) + 126.0 * mix;
            }
            if ((dx.abs() < 1.0 && dy.abs() < 24.0) || (dy.abs() < 1.0 && dx.abs() < 24.0))
                && ring_d > 6.0
            {
                r = r * 0.65 + 16.0 * 0.35;
                g = g * 0.65 + 201.0 * 0.35;
                b = b * 0.65 + 126.0 * 0.35;
            }

            let idx = ((y * w + x) as usize) * 4;
            data[idx] = b.round().clamp(0.0, 255.0) as u8;
            data[idx + 1] = g.round().clamp(0.0, 255.0) as u8;
            data[idx + 2] = r.round().clamp(0.0, 255.0) as u8;
            data[idx + 3] = 255;
        }
    }

    ByteFrame::new(w, h, Format::Bgra, ColorInfo::default(), [data, Vec::new()])
}
