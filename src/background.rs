use crate::types::BackgroundEffect;
use ort::ep::WebGPU;
use ort::ep::webgpu::PreferredLayout;
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

/// Embedded Robust Video Matting (RVM MobileNetV3 FP32, ~14.3 MB).
/// Produces hair-accurate temporal alpha mattes using recurrent hidden states (r1..r4).
const MODEL_BYTES: &[u8] = include_bytes!("../assets/models/rvm_mobilenetv3_fp32.onnx");

/// 4× higher mask resolution than MediaPipe 256×144 for crisp hair/glasses/ear edges.
const MODEL_W: usize = 512;
const MODEL_H: usize = 288;
const MASK_PIXELS: usize = MODEL_W * MODEL_H;
const RVM_DOWNSAMPLE_RATIO: f32 = 0.5;

#[derive(Debug, Clone)]
pub struct BgConfig {
    pub effect: BackgroundEffect,
    pub custom_image: Option<PathBuf>,
}

impl Default for BgConfig {
    fn default() -> Self {
        Self {
            effect: BackgroundEffect::None,
            custom_image: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GpuBgStatus {
    pub available: bool,
    pub label: String,
}

impl Default for GpuBgStatus {
    fn default() -> Self {
        Self {
            available: false,
            label: "Probing GPU…".into(),
        }
    }
}

struct MaskLuts {
    w: usize,
    h: usize,
    mx0: Vec<usize>,
    mx1: Vec<usize>,
    mfx: Vec<u32>,
    my0: Vec<usize>,
    my1: Vec<usize>,
    mfy: Vec<u32>,
    uv_mx0: Vec<usize>,
    uv_mx1: Vec<usize>,
    uv_mfx: Vec<u32>,
    uv_my0: Vec<usize>,
    uv_my1: Vec<usize>,
    uv_mfy: Vec<u32>,
}

impl MaskLuts {
    fn axis(dst_len: usize, src_len: usize, scale: usize) -> (Vec<usize>, Vec<usize>, Vec<u32>) {
        let max_src = src_len - 1;
        let denom = (dst_len * scale).max(2) - 1;
        let mut i0 = Vec::with_capacity(dst_len);
        let mut i1 = Vec::with_capacity(dst_len);
        let mut frac = Vec::with_capacity(dst_len);
        for d in 0..dst_len {
            let pos = (d * scale) as f32 * (max_src as f32) / (denom as f32);
            let x0 = (pos.floor() as usize).min(max_src);
            let x1 = (x0 + 1).min(max_src);
            let f = ((pos - x0 as f32) * 256.0).round().clamp(0.0, 255.0) as u32;
            i0.push(x0);
            i1.push(x1);
            frac.push(f);
        }
        (i0, i1, frac)
    }

    fn new(w: usize, h: usize) -> Self {
        let hw = w / 2;
        let hh = h / 2;
        let (mx0, mx1, mfx) = Self::axis(w, MODEL_W, 1);
        let (my0, my1, mfy) = Self::axis(h, MODEL_H, 1);
        let (uv_mx0, uv_mx1, uv_mfx) = Self::axis(hw, MODEL_W, 2);
        let (uv_my0, uv_my1, uv_mfy) = Self::axis(hh, MODEL_H, 2);
        Self {
            w,
            h,
            mx0,
            mx1,
            mfx,
            my0,
            my1,
            mfy,
            uv_mx0,
            uv_mx1,
            uv_mfx,
            uv_my0,
            uv_my1,
            uv_mfy,
        }
    }
}

/// Recurrent state tensor stored between consecutive video frames.
#[derive(Clone)]
struct RState {
    shape: Vec<usize>,
    data: Vec<f32>,
}

impl RState {
    fn initial() -> Self {
        Self {
            shape: vec![1, 1, 1, 1],
            data: vec![0.0],
        }
    }
}

/// Pure GPU-only background matting engine (Robust Video Matting over WebGPU/Vulkan).
/// Lives persistently across resolution/FPS switches so switching to 1080p60/4K keeps effects instant.
/// Inference runs asynchronously on a dedicated thread so the video push loop never blocks on GPU readback.
pub struct BackgroundEngine {
    seg_mailbox: Arc<(Mutex<Option<Vec<f32>>>, Condvar)>,
    seg_stop: Arc<AtomicBool>,
    seg_thread: Option<std::thread::JoinHandle<()>>,
    latest_mask: Arc<Mutex<Vec<u8>>>,
    mask_copy: Vec<u8>,
    luts: Option<MaskLuts>,
    bg_y_small: Vec<u32>,
    bg_y_tmp: Vec<u32>,
    bg_u_small: Vec<u32>,
    bg_u_tmp: Vec<u32>,
    bg_v_small: Vec<u32>,
    bg_v_tmp: Vec<u32>,
    bg_y_s8: Vec<u8>,
    bg_u_s8: Vec<u8>,
    bg_v_s8: Vec<u8>,
    bg_sw: usize,
    bg_sh: usize,
    bg_x_map: Vec<usize>,
    bg_uv_x_map: Vec<usize>,
    studio_y: Vec<u8>,
    studio_uv: Vec<u8>,
    studio_dims: (usize, usize),
    cached_image_path: Option<PathBuf>,
    cached_image_dims: (u32, u32),
    cached_image_nv12: Option<(Vec<u8>, Vec<u8>)>,
    pub backend_label: String,
}

impl BackgroundEngine {
    pub fn try_init_gpu() -> Result<Self, String> {
        let session = create_gpu_session()?;

        let seg_mailbox: Arc<(Mutex<Option<Vec<f32>>>, Condvar)> =
            Arc::new((Mutex::new(None), Condvar::new()));
        let seg_stop = Arc::new(AtomicBool::new(false));
        let latest_mask = Arc::new(Mutex::new(vec![255u8; MASK_PIXELS]));

        let mb = seg_mailbox.clone();
        let stop = seg_stop.clone();
        let mask_out = latest_mask.clone();
        let seg_thread = std::thread::Builder::new()
            .name("insta360-seg".into())
            .spawn(move || {
                let mut session = session;
                let mut r1 = RState::initial();
                let mut r2 = RState::initial();
                let mut r3 = RState::initial();
                let mut r4 = RState::initial();
                let mut out_u8 = vec![255u8; MASK_PIXELS];
                let (lock, cv) = &*mb;

                while !stop.load(Ordering::Relaxed) {
                    let input_opt = {
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        while guard.is_none() && !stop.load(Ordering::Relaxed) {
                            guard = match cv.wait_timeout(guard, std::time::Duration::from_millis(80)) {
                                Ok((g, _)) => g,
                                Err(_) => return,
                            };
                        }
                        guard.take()
                    };
                    let Some(nchw_buf) = input_opt else {
                        continue;
                    };

                    let Ok(src_t) = Tensor::from_array(([1usize, 3, MODEL_H, MODEL_W], nchw_buf)) else {
                        continue;
                    };
                    let Ok(r1_t) = Tensor::from_array((r1.shape.clone(), r1.data.clone())) else {
                        continue;
                    };
                    let Ok(r2_t) = Tensor::from_array((r2.shape.clone(), r2.data.clone())) else {
                        continue;
                    };
                    let Ok(r3_t) = Tensor::from_array((r3.shape.clone(), r3.data.clone())) else {
                        continue;
                    };
                    let Ok(r4_t) = Tensor::from_array((r4.shape.clone(), r4.data.clone())) else {
                        continue;
                    };
                    let Ok(ds_t) = Tensor::from_array(([1usize], vec![RVM_DOWNSAMPLE_RATIO])) else {
                        continue;
                    };

                    let outputs = match session.run(ort::inputs![
                        "src" => src_t,
                        "r1i" => r1_t,
                        "r2i" => r2_t,
                        "r3i" => r3_t,
                        "r4i" => r4_t,
                        "downsample_ratio" => ds_t,
                    ]) {
                        Ok(o) => o,
                        Err(e) => {
                            eprintln!("RVM run error: {e}");
                            continue;
                        }
                    };

                    // Extract alpha matte `pha` ([1, 1, H, W])
                    if let Ok(pha_val) = outputs.get("pha").ok_or(()) {
                        if let Ok((_, pha)) = pha_val.try_extract_tensor::<f32>() {
                            if pha.len() >= MASK_PIXELS {
                                for i in 0..MASK_PIXELS {
                                    // RVM alpha matte is already hair-accurate; gently suppress tiny noise below 0.08.
                                    let v = pha[i];
                                    let clean = ((v - 0.08) / 0.84).clamp(0.0, 1.0);
                                    out_u8[i] = (clean * 255.0).round() as u8;
                                }
                                if let Ok(mut dst) = mask_out.lock() {
                                    dst.copy_from_slice(&out_u8);
                                }
                            }
                        }
                    }

                    // Feed recurrent hidden states `r1o..r4o` back for zero-flicker video matting.
                    update_state(&outputs, "r1o", &mut r1);
                    update_state(&outputs, "r2o", &mut r2);
                    update_state(&outputs, "r3o", &mut r3);
                    update_state(&outputs, "r4o", &mut r4);
                }
            })
            .map_err(|e| format!("Failed to spawn GPU matting thread: {e}"))?;

        Ok(Self {
            seg_mailbox,
            seg_stop,
            seg_thread: Some(seg_thread),
            latest_mask,
            mask_copy: vec![255u8; MASK_PIXELS],
            luts: None,
            bg_y_small: Vec::new(),
            bg_y_tmp: Vec::new(),
            bg_u_small: Vec::new(),
            bg_u_tmp: Vec::new(),
            bg_v_small: Vec::new(),
            bg_v_tmp: Vec::new(),
            bg_y_s8: Vec::new(),
            bg_u_s8: Vec::new(),
            bg_v_s8: Vec::new(),
            bg_sw: 0,
            bg_sh: 0,
            bg_x_map: Vec::new(),
            bg_uv_x_map: Vec::new(),
            studio_y: Vec::new(),
            studio_uv: Vec::new(),
            studio_dims: (0, 0),
            cached_image_path: None,
            cached_image_dims: (0, 0),
            cached_image_nv12: None,
            backend_label: "RVM · GPU (WebGPU / Vulkan)".into(),
        })
    }

    /// Processes an NV12 frame in-place without blocking on GPU inference.
    pub fn apply_nv12(
        &mut self,
        w: u32,
        h: u32,
        y: &mut [u8],
        uv: &mut [u8],
        cfg: &BgConfig,
    ) {
        if cfg.effect == BackgroundEffect::None {
            return;
        }
        let wu = w as usize;
        let hu = h as usize;
        if y.len() < wu * hu || uv.len() < wu * hu / 2 {
            return;
        }

        // 1. Submit latest downsampled 512×288 NCHW RGB frame only when the GPU mailbox is empty
        //    so we never waste CPU converting frames that would be overwritten mid-inference.
        let (lock, cv) = &*self.seg_mailbox;
        if let Ok(mut guard) = lock.try_lock() {
            if guard.is_none() {
                let rgb = build_model_input_nchw(wu, hu, y, uv);
                *guard = Some(rgb);
                cv.notify_one();
            }
        }

        // 2. Grab newest completed GPU matte (zero wait!).
        if let Ok(m) = self.latest_mask.try_lock() {
            self.mask_copy.copy_from_slice(&m);
        }

        if self.luts.as_ref().map(|l| (l.w, l.h)) != Some((wu, hu)) {
            self.luts = Some(MaskLuts::new(wu, hu));
        }

        // 3. Fast parallel integer NV12 compositing with bilinear mask upsampling.
        match cfg.effect {
            BackgroundEffect::None => {}
            BackgroundEffect::SoftBlur => {
                self.build_blurred_bg(wu, hu, y, uv, 3, 2);
                let luts = self.luts.as_ref().unwrap();
                composite_small_bg_parallel(
                    wu,
                    hu,
                    y,
                    uv,
                    &self.bg_y_s8,
                    &self.bg_u_s8,
                    &self.bg_v_s8,
                    self.bg_sw,
                    self.bg_sh,
                    &self.bg_x_map,
                    &self.bg_uv_x_map,
                    &self.mask_copy,
                    luts,
                );
            }
            BackgroundEffect::StrongBlur => {
                self.build_blurred_bg(wu, hu, y, uv, 6, 3);
                let luts = self.luts.as_ref().unwrap();
                composite_small_bg_parallel(
                    wu,
                    hu,
                    y,
                    uv,
                    &self.bg_y_s8,
                    &self.bg_u_s8,
                    &self.bg_v_s8,
                    self.bg_sw,
                    self.bg_sh,
                    &self.bg_x_map,
                    &self.bg_uv_x_map,
                    &self.mask_copy,
                    luts,
                );
            }
            BackgroundEffect::StudioDark => {
                self.ensure_studio_bg(wu, hu);
                let luts = self.luts.as_ref().unwrap();
                composite_parallel(wu, hu, y, uv, &self.studio_y, &self.studio_uv, &self.mask_copy, luts);
            }
            BackgroundEffect::ChromaGreen => {
                let luts = self.luts.as_ref().unwrap();
                composite_solid_parallel(wu, hu, y, uv, 115, 72, 54, &self.mask_copy, luts);
            }
            BackgroundEffect::CustomImage => {
                if let Some(ref path) = cfg.custom_image {
                    self.ensure_custom_image(path, w, h);
                    if let Some((ref by, ref buv)) = self.cached_image_nv12 {
                        if by.len() == wu * hu && buv.len() == wu * hu / 2 {
                            let luts = self.luts.as_ref().unwrap();
                            composite_parallel(wu, hu, y, uv, by, buv, &self.mask_copy, luts);
                            return;
                        }
                    }
                }
                self.build_blurred_bg(wu, hu, y, uv, 4, 2);
                let luts = self.luts.as_ref().unwrap();
                composite_small_bg_parallel(
                    wu,
                    hu,
                    y,
                    uv,
                    &self.bg_y_s8,
                    &self.bg_u_s8,
                    &self.bg_v_s8,
                    self.bg_sw,
                    self.bg_sh,
                    &self.bg_x_map,
                    &self.bg_uv_x_map,
                    &self.mask_copy,
                    luts,
                );
            }
        }
    }

    fn build_blurred_bg(&mut self, w: usize, h: usize, y: &[u8], uv: &[u8], radius: usize, passes: usize) {
        let sw = (w / 8).max(16);
        let sh = (h / 8).max(16);
        let slen = sw * sh;
        self.bg_y_small.resize(slen, 0);
        self.bg_y_tmp.resize(slen, 0);
        self.bg_u_small.resize(slen, 0);
        self.bg_u_tmp.resize(slen, 0);
        self.bg_v_small.resize(slen, 0);
        self.bg_v_tmp.resize(slen, 0);

        let hw = w / 2;
        for dy in 0..sh {
            let sy = (dy * h) / sh;
            let suy = sy / 2;
            let row_y = sy * w;
            let row_uv = suy * hw;
            let dst_row = dy * sw;
            for dx in 0..sw {
                let sx = (dx * w) / sw;
                self.bg_y_small[dst_row + dx] = y[row_y + sx] as u32;
                let ui = (row_uv + (sx >> 1)) << 1;
                self.bg_u_small[dst_row + dx] = uv[ui] as u32;
                self.bg_v_small[dst_row + dx] = uv[ui + 1] as u32;
            }
        }

        for _ in 0..passes {
            box_blur_u32(&mut self.bg_y_small, &mut self.bg_y_tmp, sw, sh, radius);
            box_blur_u32(&mut self.bg_u_small, &mut self.bg_u_tmp, sw, sh, radius);
            box_blur_u32(&mut self.bg_v_small, &mut self.bg_v_tmp, sw, sh, radius);
        }

        // Keep blurred background in L1-resident 1/8-res u8 planes (32 KB each at 1080p)
        // instead of expanding 3.1 MB single-threaded on every frame.
        self.bg_y_s8.resize(slen, 0);
        self.bg_u_s8.resize(slen, 0);
        self.bg_v_s8.resize(slen, 0);
        for i in 0..slen {
            self.bg_y_s8[i] = self.bg_y_small[i] as u8;
            self.bg_u_s8[i] = self.bg_u_small[i] as u8;
            self.bg_v_s8[i] = self.bg_v_small[i] as u8;
        }
        if self.bg_sw != sw || self.bg_sh != sh || self.bg_x_map.len() != w {
            self.bg_sw = sw;
            self.bg_sh = sh;
            self.bg_x_map = (0..w).map(|x| (x * sw) / w).collect();
            self.bg_uv_x_map = (0..hw).map(|x| (x * 2 * sw) / w).collect();
        }
    }

    fn ensure_studio_bg(&mut self, w: usize, h: usize) {
        if self.studio_dims == (w, h) && self.studio_y.len() == w * h {
            return;
        }
        self.studio_dims = (w, h);
        self.studio_y.resize(w * h, 24);
        self.studio_uv.resize(w * h / 2, 128);
        let cx = w as f32 * 0.5;
        let cy = h as f32 * 0.44;
        let max_d = (cx * cx + cy * cy).sqrt();
        for py in 0..h {
            let dy = py as f32 - cy;
            for px in 0..w {
                let dx = px as f32 - cx;
                let d = (dx * dx + dy * dy).sqrt() / max_d;
                self.studio_y[py * w + px] = (20.0 + (1.0 - d * 1.1).clamp(0.0, 1.0) * 34.0) as u8;
            }
        }
        for pair in self.studio_uv.chunks_exact_mut(2) {
            pair[0] = 132;
            pair[1] = 124;
        }
    }

    fn ensure_custom_image(&mut self, path: &Path, w: u32, h: u32) {
        if self.cached_image_path.as_deref() == Some(path)
            && self.cached_image_dims == (w, h)
            && self.cached_image_nv12.is_some()
        {
            return;
        }
        self.cached_image_path = Some(path.to_path_buf());
        self.cached_image_dims = (w, h);
        self.cached_image_nv12 = decode_image_to_nv12(path, w, h);
    }
}

impl Drop for BackgroundEngine {
    fn drop(&mut self) {
        self.seg_stop.store(true, Ordering::SeqCst);
        self.seg_mailbox.1.notify_all();
        if let Some(handle) = self.seg_thread.take() {
            let _ = handle.join();
        }
    }
}

fn update_state(outputs: &ort::session::SessionOutputs<'_>, name: &str, state: &mut RState) {
    if let Some(val) = outputs.get(name) {
        if let Ok((shape, data)) = val.try_extract_tensor::<f32>() {
            let dims: Vec<usize> = shape.iter().map(|&d| d as usize).collect();
            if state.shape != dims {
                state.shape = dims;
            }
            if state.data.len() != data.len() {
                state.data.resize(data.len(), 0.0);
            }
            state.data.copy_from_slice(data);
        }
    }
}

fn create_gpu_session() -> Result<Session, String> {
    let env = ort::init()
        .with_name("insta360controller")
        .build()
        .map_err(|e| format!("ONNX init failed: {e}"))?;

    Session::builder(&env)
        .map_err(|e| format!("Session builder failed: {e}"))?
        // WebGPU EP defaults to NHWC, whose Dawn/Vulkan shader path corrupts NCHW vision models
        // (MAE ≈ 0.50). PreferredLayout::NCHW matches CPU FP32 reference exactly (MAE = 0.0000).
        .with_execution_providers([WebGPU::default()
            .with_preferred_layout(PreferredLayout::NCHW)
            .build()
            .error_on_failure()])
        .map_err(|e| format!("WebGPU/Vulkan GPU provider unavailable: {e}"))?
        .commit_from_memory(MODEL_BYTES)
        .map_err(|e| format!("GPU model load failed: {e}"))
}

fn build_model_input_nchw(w: usize, h: usize, y: &[u8], uv: &[u8]) -> Vec<f32> {
    let mut rgb = vec![0.0f32; MASK_PIXELS * 3];
    let hw = w / 2;
    let inv = 1.0f32 / 255.0;
    for my in 0..MODEL_H {
        let sy = (my * h) / MODEL_H;
        let row_y = sy * w;
        let row_uv = (sy / 2) * hw;
        let mr = my * MODEL_W;
        for mx in 0..MODEL_W {
            let sx = (mx * w) / MODEL_W;
            let yv = y[row_y + sx] as f32;
            let ui = (row_uv + (sx >> 1)) << 1;
            let u = uv[ui] as f32 - 128.0;
            let v = uv[ui + 1] as f32 - 128.0;
            let idx = mr + mx;
            rgb[idx] = ((yv + 1.402 * v) * inv).clamp(0.0, 1.0);
            rgb[MASK_PIXELS + idx] = ((yv - 0.344136 * u - 0.714136 * v) * inv).clamp(0.0, 1.0);
            rgb[MASK_PIXELS * 2 + idx] = ((yv + 1.772 * u) * inv).clamp(0.0, 1.0);
        }
    }
    rgb
}

#[inline(always)]
fn sample_mask_bilinear_u8(
    mask: &[u8],
    row0: usize,
    row1: usize,
    fy: u32,
    x0: usize,
    x1: usize,
    fx: u32,
) -> u32 {
    let ifx = 256 - fx;
    let ify = 256 - fy;
    let v00 = mask[row0 + x0] as u32;
    let v10 = mask[row0 + x1] as u32;
    let v01 = mask[row1 + x0] as u32;
    let v11 = mask[row1 + x1] as u32;
    let top = v00 * ifx + v10 * fx;
    let bot = v01 * ifx + v11 * fx;
    (top * ify + bot * fy) >> 16
}

#[allow(clippy::too_many_arguments)]
fn composite_small_bg_parallel(
    w: usize,
    h: usize,
    y: &mut [u8],
    uv: &mut [u8],
    bg_y_s: &[u8],
    bg_u_s: &[u8],
    bg_v_s: &[u8],
    sw: usize,
    sh: usize,
    x_map: &[usize],
    uv_x_map: &[usize],
    mask: &[u8],
    luts: &MaskLuts,
) {
    let n_threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4);
    let y_rows_per = (h + n_threads - 1) / n_threads;
    let hh = h / 2;
    let hw = w / 2;
    let uv_rows_per = (hh + n_threads - 1) / n_threads;

    std::thread::scope(|s| {
        for (ti, y_chunk) in y.chunks_mut(y_rows_per * w).enumerate() {
            let y_start = ti * y_rows_per;
            s.spawn(move || {
                let rows = y_chunk.len() / w;
                for r in 0..rows {
                    let yy = y_start + r;
                    let r0 = luts.my0[yy] * MODEL_W;
                    let r1 = luts.my1[yy] * MODEL_W;
                    let fy = luts.mfy[yy];
                    let bg_row = ((yy * sh) / h) * sw;
                    let off = r * w;
                    for x in 0..w {
                        let a = sample_mask_bilinear_u8(
                            mask,
                            r0,
                            r1,
                            fy,
                            luts.mx0[x],
                            luts.mx1[x],
                            luts.mfx[x],
                        );
                        if a >= 252 {
                            continue;
                        }
                        let bg = bg_y_s[bg_row + x_map[x]];
                        if a <= 3 {
                            y_chunk[off + x] = bg;
                        } else {
                            let fg = y_chunk[off + x] as u32;
                            y_chunk[off + x] = ((fg * a + bg as u32 * (255 - a) + 128) >> 8) as u8;
                        }
                    }
                }
            });
        }

        let uv_stride = hw * 2;
        for (ti, uv_chunk) in uv.chunks_mut(uv_rows_per * uv_stride).enumerate() {
            let r_start = ti * uv_rows_per;
            s.spawn(move || {
                let rows = uv_chunk.len() / uv_stride;
                for r in 0..rows {
                    let yy = r_start + r;
                    let r0 = luts.uv_my0[yy] * MODEL_W;
                    let r1 = luts.uv_my1[yy] * MODEL_W;
                    let fy = luts.uv_mfy[yy];
                    let bg_row = (((yy * 2) * sh) / h) * sw;
                    let off = r * uv_stride;
                    for x in 0..hw {
                        let a = sample_mask_bilinear_u8(
                            mask,
                            r0,
                            r1,
                            fy,
                            luts.uv_mx0[x],
                            luts.uv_mx1[x],
                            luts.uv_mfx[x],
                        );
                        if a >= 252 {
                            continue;
                        }
                        let bidx = bg_row + uv_x_map[x];
                        let bu = bg_u_s[bidx];
                        let bv = bg_v_s[bidx];
                        let i = off + x * 2;
                        if a <= 3 {
                            uv_chunk[i] = bu;
                            uv_chunk[i + 1] = bv;
                        } else {
                            let ia = 255 - a;
                            uv_chunk[i] = ((uv_chunk[i] as u32 * a + bu as u32 * ia + 128) >> 8) as u8;
                            uv_chunk[i + 1] = ((uv_chunk[i + 1] as u32 * a + bv as u32 * ia + 128) >> 8) as u8;
                        }
                    }
                }
            });
        }
    });
}

fn composite_parallel(
    w: usize,
    h: usize,
    y: &mut [u8],
    uv: &mut [u8],
    bg_y: &[u8],
    bg_uv: &[u8],
    mask: &[u8],
    luts: &MaskLuts,
) {
    let n_threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4);
    let y_rows_per = (h + n_threads - 1) / n_threads;
    let hh = h / 2;
    let hw = w / 2;
    let uv_rows_per = (hh + n_threads - 1) / n_threads;

    std::thread::scope(|s| {
        for (ti, y_chunk) in y.chunks_mut(y_rows_per * w).enumerate() {
            let y_start = ti * y_rows_per;
            let bg_chunk = &bg_y[y_start * w..y_start * w + y_chunk.len()];
            s.spawn(move || {
                let rows = y_chunk.len() / w;
                for r in 0..rows {
                    let yy = y_start + r;
                    let r0 = luts.my0[yy] * MODEL_W;
                    let r1 = luts.my1[yy] * MODEL_W;
                    let fy = luts.mfy[yy];
                    let off = r * w;
                    for x in 0..w {
                        let a = sample_mask_bilinear_u8(
                            mask,
                            r0,
                            r1,
                            fy,
                            luts.mx0[x],
                            luts.mx1[x],
                            luts.mfx[x],
                        );
                        if a >= 252 {
                            continue;
                        }
                        if a <= 3 {
                            y_chunk[off + x] = bg_chunk[off + x];
                        } else {
                            let fg = y_chunk[off + x] as u32;
                            let bg = bg_chunk[off + x] as u32;
                            y_chunk[off + x] = ((fg * a + bg * (255 - a) + 128) >> 8) as u8;
                        }
                    }
                }
            });
        }

        let uv_stride = hw * 2;
        for (ti, uv_chunk) in uv.chunks_mut(uv_rows_per * uv_stride).enumerate() {
            let r_start = ti * uv_rows_per;
            let bg_chunk = &bg_uv[r_start * uv_stride..r_start * uv_stride + uv_chunk.len()];
            s.spawn(move || {
                let rows = uv_chunk.len() / uv_stride;
                for r in 0..rows {
                    let yy = r_start + r;
                    let r0 = luts.uv_my0[yy] * MODEL_W;
                    let r1 = luts.uv_my1[yy] * MODEL_W;
                    let fy = luts.uv_mfy[yy];
                    let off = r * uv_stride;
                    for x in 0..hw {
                        let a = sample_mask_bilinear_u8(
                            mask,
                            r0,
                            r1,
                            fy,
                            luts.uv_mx0[x],
                            luts.uv_mx1[x],
                            luts.uv_mfx[x],
                        );
                        if a >= 252 {
                            continue;
                        }
                        let i = off + x * 2;
                        if a <= 3 {
                            uv_chunk[i] = bg_chunk[i];
                            uv_chunk[i + 1] = bg_chunk[i + 1];
                        } else {
                            let ia = 255 - a;
                            uv_chunk[i] = ((uv_chunk[i] as u32 * a + bg_chunk[i] as u32 * ia + 128) >> 8) as u8;
                            uv_chunk[i + 1] = ((uv_chunk[i + 1] as u32 * a + bg_chunk[i + 1] as u32 * ia + 128) >> 8) as u8;
                        }
                    }
                }
            });
        }
    });
}

fn composite_solid_parallel(
    w: usize,
    h: usize,
    y: &mut [u8],
    uv: &mut [u8],
    by: u8,
    bu: u8,
    bv: u8,
    mask: &[u8],
    luts: &MaskLuts,
) {
    let n_threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4);
    let y_rows_per = (h + n_threads - 1) / n_threads;
    let hh = h / 2;
    let hw = w / 2;
    let uv_rows_per = (hh + n_threads - 1) / n_threads;
    let by32 = by as u32;
    let bu32 = bu as u32;
    let bv32 = bv as u32;

    std::thread::scope(|s| {
        for (ti, y_chunk) in y.chunks_mut(y_rows_per * w).enumerate() {
            let y_start = ti * y_rows_per;
            s.spawn(move || {
                let rows = y_chunk.len() / w;
                for r in 0..rows {
                    let yy = y_start + r;
                    let r0 = luts.my0[yy] * MODEL_W;
                    let r1 = luts.my1[yy] * MODEL_W;
                    let fy = luts.mfy[yy];
                    let off = r * w;
                    for x in 0..w {
                        let a = sample_mask_bilinear_u8(
                            mask,
                            r0,
                            r1,
                            fy,
                            luts.mx0[x],
                            luts.mx1[x],
                            luts.mfx[x],
                        );
                        if a >= 252 {
                            continue;
                        }
                        if a <= 3 {
                            y_chunk[off + x] = by;
                        } else {
                            y_chunk[off + x] = ((y_chunk[off + x] as u32 * a + by32 * (255 - a) + 128) >> 8) as u8;
                        }
                    }
                }
            });
        }
        let uv_stride = hw * 2;
        for (ti, uv_chunk) in uv.chunks_mut(uv_rows_per * uv_stride).enumerate() {
            let r_start = ti * uv_rows_per;
            s.spawn(move || {
                let rows = uv_chunk.len() / uv_stride;
                for r in 0..rows {
                    let yy = r_start + r;
                    let r0 = luts.uv_my0[yy] * MODEL_W;
                    let r1 = luts.uv_my1[yy] * MODEL_W;
                    let fy = luts.uv_mfy[yy];
                    let off = r * uv_stride;
                    for x in 0..hw {
                        let a = sample_mask_bilinear_u8(
                            mask,
                            r0,
                            r1,
                            fy,
                            luts.uv_mx0[x],
                            luts.uv_mx1[x],
                            luts.uv_mfx[x],
                        );
                        if a >= 252 {
                            continue;
                        }
                        let i = off + x * 2;
                        if a <= 3 {
                            uv_chunk[i] = bu;
                            uv_chunk[i + 1] = bv;
                        } else {
                            let ia = 255 - a;
                            uv_chunk[i] = ((uv_chunk[i] as u32 * a + bu32 * ia + 128) >> 8) as u8;
                            uv_chunk[i + 1] = ((uv_chunk[i + 1] as u32 * a + bv32 * ia + 128) >> 8) as u8;
                        }
                    }
                }
            });
        }
    });
}

fn decode_image_to_nv12(path: &Path, w: u32, h: u32) -> Option<(Vec<u8>, Vec<u8>)> {
    let filter = format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}");
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-vf", &filter, "-pix_fmt", "nv12", "-frames:v", "1", "-f", "rawvideo", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let y_len = (w as usize) * (h as usize);
    let uv_len = y_len / 2;
    if !out.status.success() || out.stdout.len() < y_len + uv_len {
        return None;
    }
    Some((
        out.stdout[..y_len].to_vec(),
        out.stdout[y_len..y_len + uv_len].to_vec(),
    ))
}

fn box_blur_u32(data: &mut [u32], tmp: &mut [u32], w: usize, h: usize, r: usize) {
    let d = (r * 2 + 1) as u32;
    for y in 0..h {
        let row = y * w;
        let mut acc = 0u32;
        for dx in 0..=r {
            acc += data[row + dx.min(w - 1)];
        }
        acc += data[row] * (r as u32);
        for x in 0..w {
            tmp[row + x] = acc / d;
            acc += data[row + (x + r + 1).min(w - 1)];
            acc -= data[row + x.saturating_sub(r)];
        }
    }
    for x in 0..w {
        let mut acc = 0u32;
        for dy in 0..=r {
            acc += tmp[dy.min(h - 1) * w + x];
        }
        acc += tmp[x] * (r as u32);
        for y in 0..h {
            data[y * w + x] = acc / d;
            acc += tmp[(y + r + 1).min(h - 1) * w + x];
            acc -= tmp[y.saturating_sub(r) * w + x];
        }
    }
}

/// Spawns a non-blocking `zenity` image picker on a background thread.
pub fn pick_image_async(on_picked: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    std::thread::Builder::new()
        .name("insta360-bg-picker".into())
        .spawn(move || {
            let out = Command::new("zenity")
                .args([
                    "--file-selection",
                    "--title=Choose Background Image",
                    "--file-filter=Images | *.png *.jpg *.jpeg *.webp *.bmp",
                ])
                .output();
            let picked = out.ok().and_then(|o| {
                if o.status.success() {
                    let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Some(PathBuf::from(s));
                    }
                }
                None
            });
            on_picked(picked);
        })
        .ok();
}

pub fn shared_bg_config() -> Arc<Mutex<BgConfig>> {
    Arc::new(Mutex::new(BgConfig::default()))
}

pub fn shared_gpu_status() -> Arc<Mutex<GpuBgStatus>> {
    Arc::new(Mutex::new(GpuBgStatus::default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rvm_gpu_1080p_works_and_is_fast() {
        let mut engine = BackgroundEngine::try_init_gpu()
            .expect("RVM WebGPU/Vulkan engine should initialize on RTX 5090");
        println!("GPU OK: {}", engine.backend_label);
        let w = 1920u32;
        let h = 1080u32;
        let mut y = vec![128u8; (w * h) as usize];
        let mut uv = vec![128u8; (w * h / 2) as usize];
        // Trigger first async inference and wait up to 5s for RVM WebGPU shader warmup.
        let cfg = BgConfig {
            effect: BackgroundEffect::SoftBlur,
            custom_image: None,
        };
        engine.apply_nv12(w, h, &mut y, &mut uv, &cfg);
        let wait_start = std::time::Instant::now();
        while wait_start.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if let Ok(m) = engine.latest_mask.lock() {
                if m.iter().any(|&b| b < 255) {
                    break;
                }
            }
        }
        println!("Warmup finished in {:.2} ms", wait_start.elapsed().as_secs_f64() * 1000.0);

        let mut total_ms = 0.0;
        for _ in 0..10 {
            let t0 = std::time::Instant::now();
            engine.apply_nv12(w, h, &mut y, &mut uv, &cfg);
            total_ms += t0.elapsed().as_secs_f64() * 1000.0;
        }
        let avg = total_ms / 10.0;
        let mean_mask: f32 = engine.mask_copy.iter().map(|&b| b as f32 / 255.0).sum::<f32>()
            / engine.mask_copy.len() as f32;
        println!("RVM 512x288 + 1080p parallel bilinear AVG: {avg:.2} ms ({:.0} fps cap) | blank mean={mean_mask:.4}", 1000.0 / avg);
        assert!(mean_mask < 0.25, "expected blank frame alpha near 0.0, got {mean_mask}");
        assert!(avg < 14.0, "expected <14ms per 1080p frame, got {avg:.2}ms");
    }
}
