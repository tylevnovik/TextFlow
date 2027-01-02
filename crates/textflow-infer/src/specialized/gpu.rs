//! Zero-download, pure-Rust Vulkan Compute encoder (`specialized_gpu`).
//!
//! Uses `VK_KHR_cooperative_matrix` 16×16×16 FP16×FP16+FP32→FP32 WMMA when
//! available (`+fp16+vk-coop`), with an automatic Vulkan 1.1 FP32 tiled fallback
//! (`+fp32+vk-tiled`). All 8 catalog models run in one command buffer submission
//! per wave with zero external crates and zero runtime DLL downloads.

mod queue;
mod scratch;
pub(crate) mod spirv;
#[allow(unsafe_code)]
pub(crate) mod vk;
mod waves;

use super::{
    layout::{Head, Layer, Norm, Profile, Projection},
    weights::{Matrix, Weights},
};
use crate::{decode, encode::Encoded};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use textflow_models::{Model, Task};
use textflow_neural::{Backend, Input, Prediction};
use vk::{
    Buffer, Pipeline, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, VK_BUFFER_USAGE_TRANSFER_DST_BIT,
    VK_BUFFER_USAGE_TRANSFER_SRC_BIT, VkContext,
};

/// Convert IEEE-754 `f32` to `f16` (round-to-nearest-even, clamped to finite range).
#[inline]
pub(crate) fn f32_to_f16(x: f32) -> u16 {
    let bits = x.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let mant = bits & 0x007f_ffff;
    if exp == 255 {
        return sign | if mant != 0 { 0x7e00 } else { 0x7c00 };
    }
    let e = exp - 127 + 15;
    if e >= 31 {
        return sign | 0x7bff; // clamp to max finite f16 (65504.0)
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        // Keep the discarded bits until rounding. In particular, exact
        // half-way values next to an even subnormal must round down.
        let m = mant | 0x0080_0000;
        let shift = 14 - e;
        let bias = (1 << (shift - 1)) - 1;
        let round = (m + bias + ((m >> shift) & 1)) >> shift;
        return sign | round as u16;
    }
    let mut out = (e as u32) << 10 | (mant >> 13);
    let rem = mant & 0x1fff;
    if rem > 0x1000 || (rem == 0x1000 && (out & 1) != 0) {
        out += 1;
        if out >= 0x7c00 {
            return sign | 0x7bff;
        }
    }
    sign | out as u16
}

const I8_TO_F16_LUT: [u16; 256] = {
    let mut lut = [0u16; 256];
    let mut i = 0usize;
    while i < 256 {
        let v = (i as i8) as i32;
        if v == 0 {
            lut[i] = 0;
        } else {
            let sign = if v < 0 { 0x8000u16 } else { 0u16 };
            let av = v.unsigned_abs();
            let msb = 31 - av.leading_zeros();
            let exp = (msb + 15) as u16;
            let mant = ((av << (10 - msb)) & 0x03ff) as u16;
            lut[i] = sign | (exp << 10) | mant;
        }
        i += 1;
    }
    lut
};

#[inline]
pub(crate) fn i8_to_f16(c: i8) -> u16 {
    I8_TO_F16_LUT[c as u8 as usize]
}

#[allow(unsafe_code)]
pub(crate) fn convert_f32_to_f16_batch(src: &[f32], dst: &mut [u16]) {
    #[cfg(target_arch = "x86_64")]
    {
        if std::is_x86_feature_detected!("avx") && std::is_x86_feature_detected!("f16c") {
            // SAFETY: runtime feature check succeeded for AVX + F16C.
            unsafe {
                f16c::f32_to_f16_avx(src, dst);
            }
            return;
        }
    }
    for (d, &v) in dst.iter_mut().zip(src) {
        *d = f32_to_f16(v);
    }
}

#[allow(unsafe_code)]
pub(crate) fn convert_i8_to_f16_batch(src: &[i8], dst: &mut [u16]) {
    #[cfg(target_arch = "x86_64")]
    {
        if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("f16c") {
            // SAFETY: runtime feature check succeeded for AVX2 + F16C.
            unsafe {
                f16c::i8_to_f16_avx2(src, dst);
            }
            return;
        }
    }
    for (d, &c) in dst.iter_mut().zip(src) {
        *d = i8_to_f16(c);
    }
}

#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod f16c {
    use core::arch::x86_64::*;

    #[target_feature(enable = "avx2,f16c")]
    pub(super) unsafe fn i8_to_f16_avx2(src: &[i8], dst: &mut [u16]) {
        let n = src.len().min(dst.len());
        let mut i = 0usize;
        while i + 8 <= n {
            let bytes = unsafe { _mm_loadl_epi64(src.as_ptr().add(i).cast()) };
            let ints = _mm256_cvtepi8_epi32(bytes);
            let floats = _mm256_cvtepi32_ps(ints);
            let halves = _mm256_cvtps_ph::<_MM_FROUND_TO_NEAREST_INT>(floats);
            unsafe { _mm_storeu_si128(dst.as_mut_ptr().add(i).cast(), halves) };
            i += 8;
        }
        while i < n {
            dst[i] = super::i8_to_f16(src[i]);
            i += 1;
        }
    }

    #[target_feature(enable = "avx,f16c")]
    pub(super) unsafe fn f32_to_f16_avx(src: &[f32], dst: &mut [u16]) {
        let n = src.len().min(dst.len());
        let lo = _mm256_set1_ps(-65504.0);
        let hi = _mm256_set1_ps(65504.0);
        let mut i = 0usize;
        while i + 8 <= n {
            let v = unsafe { _mm256_loadu_ps(src.as_ptr().add(i)) };
            let finite_mask = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_ORD_Q>(
                _mm256_sub_ps(v, v),
                _mm256_setzero_ps(),
            ));
            if finite_mask == 0xff {
                let clamped = _mm256_min_ps(_mm256_max_ps(v, lo), hi);
                let h = _mm256_cvtps_ph::<_MM_FROUND_TO_NEAREST_INT>(clamped);
                unsafe { _mm_storeu_si128(dst.as_mut_ptr().add(i).cast(), h) };
            } else {
                for k in 0..8 {
                    dst[i + k] = super::f32_to_f16(src[i + k]);
                }
            }
            i += 8;
        }
        while i < n {
            dst[i] = super::f32_to_f16(src[i]);
            i += 1;
        }
    }
}

#[allow(unsafe_code)]
pub(crate) fn write_u16_le(dst: &mut [u8], src: &[u16]) {
    let bytes = std::mem::size_of_val(src);
    assert!(dst.len() >= bytes);
    #[cfg(target_endian = "little")]
    unsafe {
        std::ptr::copy_nonoverlapping(src.as_ptr().cast::<u8>(), dst.as_mut_ptr(), bytes);
    }
    #[cfg(not(target_endian = "little"))]
    for (chunk, &h) in dst.as_chunks_mut::<2>().0.iter_mut().zip(src) {
        *chunk = h.to_le_bytes();
    }
}

#[allow(unsafe_code)]
pub(crate) fn write_f32_le(dst: &mut [u8], src: &[f32]) {
    let bytes = std::mem::size_of_val(src);
    assert!(dst.len() >= bytes);
    #[cfg(target_endian = "little")]
    unsafe {
        std::ptr::copy_nonoverlapping(src.as_ptr().cast::<u8>(), dst.as_mut_ptr(), bytes);
    }
    #[cfg(not(target_endian = "little"))]
    for (chunk, &v) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src) {
        *chunk = v.to_le_bytes();
    }
}

#[allow(unsafe_code)]
fn write_u32_le(dst: &mut [u8], src: &[u32]) {
    let bytes = std::mem::size_of_val(src);
    assert!(dst.len() >= bytes);
    #[cfg(target_endian = "little")]
    unsafe {
        std::ptr::copy_nonoverlapping(src.as_ptr().cast::<u8>(), dst.as_mut_ptr(), bytes);
    }
    #[cfg(not(target_endian = "little"))]
    for (chunk, &v) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src) {
        *chunk = v.to_le_bytes();
    }
}

fn spirv_bundle_hash(specs: &[(&[u32], Option<u32>)]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &(words, req) in specs {
        h ^= (words.len() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        h = h.wrapping_mul(0x0100_0000_01b3);
        h ^= u64::from(req.unwrap_or(0));
        h = h.wrapping_mul(0x0100_0000_01b3);
        for &w in words {
            h ^= u64::from(w);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

fn vk_pipeline_cache_path(ctx: &VkContext, hash: u64) -> Option<std::path::PathBuf> {
    let dir = match std::env::var_os("TEXTFLOW_VK_CACHE_DIR") {
        Some(val) if val.is_empty() || val == "0" || val == "off" => return None,
        Some(val) => std::path::PathBuf::from(val),
        None => textflow_models::default_workspace()
            .ok()?
            .join("cache")
            .join("vulkan-pipelines"),
    };
    let uuid = ctx.pipeline_cache_uuid();
    let mut uuid_hex = String::with_capacity(32);
    for b in uuid {
        use std::fmt::Write;
        let _ = write!(uuid_hex, "{b:02x}");
    }
    Some(dir.join(format!(
        "vk-pipe-{:04x}-{:04x}-{uuid_hex}-{hash:016x}.bin",
        ctx.vendor_id(),
        ctx.device_id()
    )))
}

pub(crate) fn create_pipelines_cached(
    ctx: &VkContext,
    specs: &[(&[u32], Option<u32>)],
) -> Result<Vec<Pipeline>> {
    let hash = spirv_bundle_hash(specs);
    let cache_path = vk_pipeline_cache_path(ctx, hash);
    let initial_cache = cache_path
        .as_ref()
        .and_then(|p| std::fs::read(p).ok())
        .unwrap_or_default();
    let (pipes, exported) = ctx.create_pipelines_batch(specs, &initial_cache)?;
    if let (Some(path), Some(bytes)) = (cache_path, exported) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
        if std::fs::write(&tmp, &bytes).is_ok() {
            if std::fs::rename(&tmp, &path).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    Ok(pipes)
}

struct GpuLinear {
    in_dim: usize,
    out_dim: usize,
    w16_off_v4: u32,
    w32_off: u32,
    scale_off: u32,
    bias_off: u32,
}

struct GpuLayer {
    query_cls: Option<GpuLinear>,
    proj: GpuLinear,
    attn_out: GpuLinear,
    norm1_w: u32,
    norm1_b: u32,
    up: GpuLinear,
    down: GpuLinear,
    norm2_w: u32,
    norm2_b: u32,
}

type GpuHead = Head<GpuLinear>;

struct PipelineNeeds {
    quantized_word: bool,
    has_query_cls: bool,
    has_head: bool,
    has_head_dense: bool,
    pool_mean: bool,
    head_dim: usize,
    w8_packed: bool,
}

struct Pipelines {
    embed: Pipeline,
    gemm_f32: Option<Pipeline>,
    gemm_f32_res: Option<Pipeline>,
    gemm_f32_tanh: Option<Pipeline>,
    gemm_f32_out: Option<Pipeline>,
    gemm_coop: Option<Pipeline>,
    gemm_coop_res: Option<Pipeline>,
    gemm_coop_f16: Option<Pipeline>,
    gemm_coop_gelu_f16: Option<Pipeline>,
    gemm_f32_gelu: Option<Pipeline>,
    attn_all: Option<Pipeline>,
    attn_all_tiled: Option<Pipeline>,
    attn_cls: Option<Pipeline>,
    res_ln_f16: Option<Pipeline>,
    res_ln_f32: Pipeline,
    gather_cls: Option<Pipeline>,
    pool_l2: Option<Pipeline>,
}

impl Pipelines {
    fn compile(ctx: &VkContext, needs: PipelineNeeds) -> Result<Self> {
        let coop = ctx.coop_mat();
        let sg_reduce = ctx.subgroup_arith();
        let sg_req = sg_reduce.then_some(32);
        let w8 = needs.w8_packed;

        let mut spirvs: Vec<(Vec<u32>, Option<u32>)> = Vec::with_capacity(12);
        let mut push = |code: Vec<u32>, req: Option<u32>| -> usize {
            let idx = spirvs.len();
            spirvs.push((code, req));
            idx
        };

        let i_embed = push(
            spirv::emit_embed_layernorm(needs.quantized_word, coop, sg_reduce),
            sg_req,
        );
        let (
            i_gf32,
            i_gf32_res,
            i_gf32_gelu,
            i_gcoop,
            i_gcoop_res,
            i_gcoop_f16,
            i_gcoop_gelu,
            i_res16,
        ) = if coop {
            (
                None,
                None,
                None,
                Some(push(
                    spirv::emit_gemm_coop_f16(false, false, false, w8),
                    Some(32),
                )),
                Some(push(
                    spirv::emit_gemm_coop_f16(false, true, false, w8),
                    Some(32),
                )),
                Some(push(
                    spirv::emit_gemm_coop_f16(false, false, true, w8),
                    Some(32),
                )),
                Some(push(
                    spirv::emit_gemm_coop_f16(true, false, true, w8),
                    Some(32),
                )),
                Some(push(
                    spirv::emit_residual_layernorm(true, sg_reduce, false),
                    sg_req,
                )),
            )
        } else {
            (
                Some(push(
                    spirv::emit_gemm_f32_tiled(false, false, false, false),
                    None,
                )),
                Some(push(
                    spirv::emit_gemm_f32_tiled(false, true, false, false),
                    None,
                )),
                Some(push(
                    spirv::emit_gemm_f32_tiled(true, false, false, false),
                    None,
                )),
                None,
                None,
                None,
                None,
                None,
            )
        };
        let i_gf32_tanh = needs
            .has_head_dense
            .then(|| push(spirv::emit_gemm_f32_tiled(false, false, true, false), None));
        let i_gf32_out = needs
            .has_head
            .then(|| push(spirv::emit_gemm_f32_tiled(false, false, false, true), None));
        let (i_attn_all, i_attn_tiled) = if coop && sg_reduce {
            let hd_tiles = needs.head_dim.div_ceil(16);
            (
                None,
                Some(push(spirv::emit_flash_attn_coop_f16(hd_tiles), Some(32))),
            )
        } else if sg_reduce {
            (
                None,
                Some(push(spirv::emit_flash_attn_tiled(false), Some(32))),
            )
        } else {
            (
                Some(push(
                    spirv::emit_flash_attn_varlen(false, coop, sg_reduce),
                    (coop || sg_reduce).then_some(32),
                )),
                None,
            )
        };
        let (i_attn_cls, i_gather_cls) = if needs.has_query_cls {
            (
                Some(push(
                    spirv::emit_flash_attn_varlen(true, coop, sg_reduce),
                    (coop || sg_reduce).then_some(32),
                )),
                Some(push(spirv::emit_gather_cls(coop), None)),
            )
        } else {
            (None, None)
        };
        let i_res32 = push(
            spirv::emit_residual_layernorm(false, sg_reduce, false),
            sg_req,
        );
        let i_pool = (!needs.has_head)
            .then(|| push(spirv::emit_pool_l2(needs.pool_mean, sg_reduce), sg_req));

        let specs: Vec<(&[u32], Option<u32>)> =
            spirvs.iter().map(|(c, r)| (c.as_slice(), *r)).collect();
        let pipes = create_pipelines_cached(ctx, &specs)?;

        let mut slots: Vec<Option<Pipeline>> = pipes.into_iter().map(Some).collect();
        let mut take = |idx: usize| slots[idx].take().unwrap();
        Ok(Self {
            embed: take(i_embed),
            gemm_f32: i_gf32.map(&mut take),
            gemm_f32_res: i_gf32_res.map(&mut take),
            gemm_f32_tanh: i_gf32_tanh.map(&mut take),
            gemm_f32_out: i_gf32_out.map(&mut take),
            gemm_coop: i_gcoop.map(&mut take),
            gemm_coop_res: i_gcoop_res.map(&mut take),
            gemm_coop_f16: i_gcoop_f16.map(&mut take),
            gemm_coop_gelu_f16: i_gcoop_gelu.map(&mut take),
            gemm_f32_gelu: i_gf32_gelu.map(&mut take),
            attn_all: i_attn_all.map(&mut take),
            attn_all_tiled: i_attn_tiled.map(&mut take),
            attn_cls: i_attn_cls.map(&mut take),
            res_ln_f16: i_res16.map(&mut take),
            res_ln_f32: take(i_res32),
            gather_cls: i_gather_cls.map(&mut take),
            pool_l2: i_pool.map(take),
        })
    }
}

struct PackedLinear {
    in_dim: usize,
    out_dim: usize,
    w8: Vec<u32>,
    w16: Vec<u16>,
    w32: Vec<f32>,
    scales: Vec<f32>,
    bias: Vec<f32>,
}

impl PackedLinear {
    fn expand_w8_to_w16(&mut self) {
        if self.w8.is_empty() {
            return;
        }
        let mut w16 = vec![0u16; self.w8.len() * 4];
        for (i, &word) in self.w8.iter().enumerate() {
            let bytes = word.to_le_bytes();
            for k in 0..4 {
                w16[i * 4 + k] = i8_to_f16(bytes[k] as i8);
            }
        }
        self.w8.clear();
        self.w8.shrink_to_fit();
        self.w16 = w16;
    }
}

fn pack_matrix(projection: Projection, want_f16: bool) -> Result<PackedLinear> {
    let Projection {
        input: in_dim,
        matrix: mat,
        bias,
    } = projection;
    let out_dim = bias.len();
    if want_f16 {
        ensure!(
            in_dim.is_multiple_of(32),
            "GPU CoopMat 需要输入维度为 32 的倍数 ({in_dim})"
        );
    }
    let n_pad = if want_f16 {
        out_dim.next_multiple_of(64)
    } else {
        out_dim
    };
    let (w8, w16, w32, scales) = match mat {
        Matrix::F32(data) => {
            ensure!(data.len() == out_dim * in_dim, "权重维度不匹配");
            let scales = vec![1.0f32; n_pad];
            if want_f16 {
                let mut w16 = vec![0u16; n_pad * in_dim];
                convert_f32_to_f16_batch(&data, &mut w16);
                (Vec::new(), w16, Vec::new(), scales)
            } else {
                (Vec::new(), Vec::new(), data, scales)
            }
        }
        Matrix::I8 { codes, scales } => {
            ensure!(
                codes.len() == out_dim * in_dim && scales.len() == out_dim,
                "量化权重维度不匹配"
            );
            let mut s_pad = vec![1.0f32; n_pad];
            s_pad[..out_dim].copy_from_slice(&scales);
            if want_f16 {
                let total_u32 = (n_pad * in_dim) / 4;
                let mut w8 = vec![0u32; total_u32];
                for (dst, src) in w8.iter_mut().zip(codes.as_chunks::<4>().0) {
                    *dst = u32::from_le_bytes([
                        src[0] as u8,
                        src[1] as u8,
                        src[2] as u8,
                        src[3] as u8,
                    ]);
                }
                (w8, Vec::new(), Vec::new(), s_pad)
            } else {
                let w32: Vec<f32> = codes.iter().map(|&c| f32::from(c)).collect();
                (Vec::new(), Vec::new(), w32, s_pad)
            }
        }
    };
    let mut b_pad = vec![0.0f32; n_pad];
    b_pad[..out_dim].copy_from_slice(&bias);
    Ok(PackedLinear {
        in_dim,
        out_dim,
        w8,
        w16,
        w32,
        scales,
        bias: b_pad,
    })
}

/// Count actual packed weight bytes and parameter floats, including
/// cooperative-matrix padding, W8A16 compression, and FP32 classifier heads.
fn slab_lengths(
    layers: &[Layer<PackedLinear>],
    head: Option<&Head<PackedLinear>>,
    embedding_params: usize,
) -> (usize, usize) {
    let mut w_units = 0;
    let mut params = embedding_params;
    let mut count = |linear: &PackedLinear| {
        w_units += if !linear.w8.is_empty() {
            linear.w8.len() * 2
        } else {
            linear.w16.len()
        };
        params += linear.w32.len() + linear.scales.len() + linear.bias.len();
    };
    for layer in layers {
        if let Some(query) = &layer.query {
            count(query);
        }
        count(&layer.projection);
        count(&layer.attention_out);
        count(&layer.up);
        count(&layer.down);
    }
    if let Some(head) = head {
        if let Some(dense) = &head.dense {
            count(dense);
        }
        count(&head.output);
    }
    for layer in layers {
        params += layer.norm1.weight.len() + layer.norm1.bias.len();
        params += layer.norm2.weight.len() + layer.norm2.bias.len();
    }
    (w_units, params)
}

/// Keep the selected Vulkan device alive between cache lookup and the first
/// miss. A fully cached request never needs to load or upload model weights.
pub(crate) struct Device {
    ctx: VkContext,
    pub(crate) engine: String,
}

impl Device {
    pub(crate) fn open() -> Result<Self> {
        let ctx = VkContext::create()?;
        let kernel = if ctx.coop_mat() {
            "+fp16+vk-coop"
        } else {
            "+fp32+vk-tiled"
        };
        let engine = format!("{}{kernel}", Backend::SpecializedGpu.cache_namespace());
        Ok(Self { ctx, engine })
    }

    pub(crate) fn profile(&self) -> &str {
        self.ctx.cache_profile()
    }
}

pub(crate) struct GpuEncoder {
    ctx: VkContext,
    model: &'static Model,
    profile: Profile,
    name: String,
    pipes: Pipelines,

    // Device-local immutable model buffers
    w16_buf: Buffer,
    params_buf: Buffer,
    word_buf: Buffer,

    // Published only after all device buffers and both host slots exist.
    scratch: Option<scratch::Scratch>,

    // Embedding metadata
    word_zero: u32,
    word_scale: f32,
    pos_emb_off: u32,
    kind_emb_off: u32,
    emb_ln_w: u32,
    emb_ln_b: u32,
    eps: f32,

    layers: Vec<GpuLayer>,
    head: Option<GpuHead>,

    // Reusable host staging vectors
    meta_host: Vec<u32>,
}

impl GpuEncoder {
    pub(crate) fn new(
        model: &'static Model,
        bytes: Vec<u8>,
        device: Device,
        dispatch: Option<&rayon::ThreadPool>,
    ) -> Result<Self> {
        let Device { ctx, engine: name } = device;
        let coop = ctx.coop_mat();
        let profile = Profile::for_model(model, Backend::SpecializedGpu)?;
        let d = profile.width;
        ensure!(
            d <= 1024 && d.is_multiple_of(32),
            "GPU 后端暂不支持隐藏维度 {d}"
        );
        let head_dim = d / profile.heads;
        ensure!(
            head_dim <= 64 && head_dim.is_multiple_of(4),
            "GPU 后端暂不支持注意力头维度 {head_dim}"
        );

        let w = Weights::parse(bytes, model)?;
        let word_emb = w.embedding("word", d)?;
        let pos_emb = w.embedding("position", d)?;
        let kind_emb = w.embedding("token_type", d)?;
        let emb_norm = Norm::new(&w, "embeddings", profile)?;
        let (word_raw, _, word_quant) = word_emb.raw_parts();
        let quantized_word = word_quant.is_some();
        let (word_zero, word_scale) = word_quant.map_or((0u32, 1.0f32), |(z, s)| (u32::from(z), s));

        // Graph::take hands each independent tensor to one worker. Collecting
        // in index order preserves device offsets regardless of scheduling.
        let pack_layer = |i| Layer::load(&w, profile, i, |p| pack_matrix(p, coop));
        let mut packed_layers = if let Some(pool) = dispatch {
            pool.install(|| {
                (0..profile.depth)
                    .into_par_iter()
                    .map(pack_layer)
                    .collect::<Result<Vec<_>>>()
            })?
        } else {
            (0..profile.depth)
                .map(pack_layer)
                .collect::<Result<Vec<_>>>()?
        };

        let is_w8 = |pl: &PackedLinear| !pl.w8.is_empty();
        let all_enc_i8 = packed_layers.iter().all(|l| {
            l.query.as_ref().is_none_or(is_w8)
                && is_w8(&l.projection)
                && is_w8(&l.attention_out)
                && is_w8(&l.up)
                && is_w8(&l.down)
        });
        let w8_packed = coop && all_enc_i8;
        if coop && !w8_packed {
            for layer in &mut packed_layers {
                if let Some(q) = &mut layer.query {
                    q.expand_w8_to_w16();
                }
                layer.projection.expand_w8_to_w16();
                layer.attention_out.expand_w8_to_w16();
                layer.up.expand_w8_to_w16();
                layer.down.expand_w8_to_w16();
            }
        }

        let packed_head = Head::load(&w, model, d, |p| pack_matrix(p, false))?;
        let pos_vals = pos_emb.decode_all_f32();
        let kind_vals = kind_emb.decode_all_f32();
        let emb_prefix_len =
            pos_vals.len() + kind_vals.len() + emb_norm.weight.len() + emb_norm.bias.len();
        let (half_len, params_len) =
            slab_lengths(&packed_layers, packed_head.as_ref(), emb_prefix_len);
        let w16_raw_bytes = half_len * 2;
        let params_raw_bytes = params_len * 4;
        let word_raw_bytes = word_raw.len();
        let w16_bytes = w16_raw_bytes.max(64) as u64;
        let params_bytes = params_raw_bytes.max(64) as u64;
        let word_bytes = word_raw_bytes.next_multiple_of(4).max(64) as u64;
        let max_range = ctx.max_storage_buffer_range();
        ensure!(
            [w16_bytes, params_bytes, word_bytes]
                .into_iter()
                .all(|n| n.next_multiple_of(16) <= max_range),
            "模型权重超出设备 maxStorageBufferRange 上限 ({max_range} B)"
        );

        // Compile only the SPIR-V compute pipelines this model dispatches.
        let needs = PipelineNeeds {
            quantized_word,
            has_query_cls: packed_layers.iter().any(|l| l.query.is_some()),
            has_head: packed_head.is_some(),
            has_head_dense: packed_head.as_ref().is_some_and(|h| h.dense.is_some()),
            pool_mean: model.task == Task::Embedding && model.pooling == "mean",
            head_dim,
            w8_packed,
        };
        let pipes = Pipelines::compile(&ctx, needs)?;

        // Upload immutable weights directly into pure DEVICE_LOCAL buffers via
        // streaming dual-buffered system-memory staging (zero w16_slab / params_slab,
        // avoiding ReBAR read penalties on large models like BGE-M3).
        let usage_ro = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT;
        let w16_buf = ctx.alloc_device_buffer(w16_bytes, usage_ro)?;
        let params_buf = ctx.alloc_device_buffer(params_bytes, usage_ro)?;
        let word_buf = ctx.alloc_device_buffer(word_bytes, usage_ro)?;

        struct StreamUploader<'a> {
            ctx: &'a VkContext,
            stagings: [Buffer; 2],
            active: usize,
            cursor: usize,
            dst_base_off: u64,
            pending: Option<(usize, queue::Submission<'a, VkContext>)>,
        }

        impl<'a> StreamUploader<'a> {
            fn new(ctx: &'a VkContext, cap: u64) -> Result<Self> {
                Ok(Self {
                    ctx,
                    stagings: [
                        ctx.alloc_host_staging_buffer(cap, VK_BUFFER_USAGE_TRANSFER_SRC_BIT)?,
                        ctx.alloc_host_staging_buffer(cap, VK_BUFFER_USAGE_TRANSFER_SRC_BIT)?,
                    ],
                    active: 0,
                    cursor: 0,
                    dst_base_off: 0,
                    pending: None,
                })
            }

            fn flush(&mut self, dst: &Buffer) -> Result<()> {
                if self.cursor == 0 {
                    return Ok(());
                }
                let s = self.active;
                let bytes = self.cursor as u64;
                let off = self.dst_base_off;
                if let Some((ps, sub)) = self.pending.take() {
                    sub.wait(ps)?;
                }
                let next_sub =
                    self.ctx
                        .copy_buffer_async_slot(s, &self.stagings[s], 0, dst, off, bytes)?;
                self.pending = Some((s, next_sub));
                self.active ^= 1;
                self.cursor = 0;
                self.dst_base_off = off + bytes;
                Ok(())
            }

            fn begin_target(&mut self, start_off: u64) {
                debug_assert_eq!(self.cursor, 0);
                self.dst_base_off = start_off;
            }

            fn write_bytes(&mut self, dst: &Buffer, mut data: &[u8]) -> Result<()> {
                let cap = self.stagings[0].size as usize;
                while !data.is_empty() {
                    let avail = cap - self.cursor;
                    let take = data.len().min(avail);
                    // Wait only if we are about to overwrite the in-flight slot itself.
                    if self
                        .pending
                        .as_ref()
                        .is_some_and(|(ps, _)| *ps == self.active)
                    {
                        let (ps, sub) = self.pending.take().unwrap();
                        sub.wait(ps)?;
                    }
                    let c = self.cursor;
                    self.stagings[self.active].mapped_slice_mut()[c..c + take]
                        .copy_from_slice(&data[..take]);
                    self.cursor += take;
                    data = &data[take..];
                    if self.cursor == cap {
                        self.flush(dst)?;
                    }
                }
                Ok(())
            }

            fn write_u16(&mut self, dst: &Buffer, vals: &[u16]) -> Result<()> {
                if vals.is_empty() {
                    return Ok(());
                }
                let mut off = 0usize;
                let cap_elems = (self.stagings[0].size as usize) / 2;
                while off < vals.len() {
                    let avail_elems = (self.stagings[0].size as usize - self.cursor) / 2;
                    if avail_elems == 0 {
                        self.flush(dst)?;
                        continue;
                    }
                    let take = (vals.len() - off).min(avail_elems).min(cap_elems);
                    if self
                        .pending
                        .as_ref()
                        .is_some_and(|(ps, _)| *ps == self.active)
                    {
                        let (ps, sub) = self.pending.take().unwrap();
                        sub.wait(ps)?;
                    }
                    let c = self.cursor;
                    let bytes = take * 2;
                    write_u16_le(
                        &mut self.stagings[self.active].mapped_slice_mut()[c..c + bytes],
                        &vals[off..off + take],
                    );
                    self.cursor += bytes;
                    off += take;
                    if self.cursor == self.stagings[0].size as usize {
                        self.flush(dst)?;
                    }
                }
                Ok(())
            }

            fn write_f32(&mut self, dst: &Buffer, vals: &[f32]) -> Result<()> {
                if vals.is_empty() {
                    return Ok(());
                }
                let mut off = 0usize;
                let cap_elems = (self.stagings[0].size as usize) / 4;
                while off < vals.len() {
                    let avail_elems = (self.stagings[0].size as usize - self.cursor) / 4;
                    if avail_elems == 0 {
                        self.flush(dst)?;
                        continue;
                    }
                    let take = (vals.len() - off).min(avail_elems).min(cap_elems);
                    if self
                        .pending
                        .as_ref()
                        .is_some_and(|(ps, _)| *ps == self.active)
                    {
                        let (ps, sub) = self.pending.take().unwrap();
                        sub.wait(ps)?;
                    }
                    let c = self.cursor;
                    let bytes = take * 4;
                    write_f32_le(
                        &mut self.stagings[self.active].mapped_slice_mut()[c..c + bytes],
                        &vals[off..off + take],
                    );
                    self.cursor += bytes;
                    off += take;
                    if self.cursor == self.stagings[0].size as usize {
                        self.flush(dst)?;
                    }
                }
                Ok(())
            }

            fn write_u32(&mut self, dst: &Buffer, vals: &[u32]) -> Result<()> {
                if vals.is_empty() {
                    return Ok(());
                }
                let mut off = 0usize;
                let cap_elems = (self.stagings[0].size as usize) / 4;
                while off < vals.len() {
                    let avail_elems = (self.stagings[0].size as usize - self.cursor) / 4;
                    if avail_elems == 0 {
                        self.flush(dst)?;
                        continue;
                    }
                    let take = (vals.len() - off).min(avail_elems).min(cap_elems);
                    if self
                        .pending
                        .as_ref()
                        .is_some_and(|(ps, _)| *ps == self.active)
                    {
                        let (ps, sub) = self.pending.take().unwrap();
                        sub.wait(ps)?;
                    }
                    let c = self.cursor;
                    let bytes = take * 4;
                    write_u32_le(
                        &mut self.stagings[self.active].mapped_slice_mut()[c..c + bytes],
                        &vals[off..off + take],
                    );
                    self.cursor += bytes;
                    off += take;
                    if self.cursor == self.stagings[0].size as usize {
                        self.flush(dst)?;
                    }
                }
                Ok(())
            }

            fn finish(mut self) -> Result<()> {
                if let Some((ps, sub)) = self.pending.take() {
                    sub.wait(ps)?;
                }
                Ok(())
            }
        }

        let p_off_merged = w16_raw_bytes.next_multiple_of(16);
        let w_off_merged = (p_off_merged + params_raw_bytes).next_multiple_of(16);
        let merged_bytes = (w_off_merged + word_raw_bytes).next_multiple_of(16).max(64) as u64;

        let (layers, head) = if merged_bytes <= (64 << 20) {
            let mut staging =
                ctx.alloc_host_staging_buffer(merged_bytes, VK_BUFFER_USAGE_TRANSFER_SRC_BIT)?;
            let mut w16_cur = 0usize;
            let mut p_cur = 0usize;
            let dst = staging.mapped_slice_mut();
            let push_p = |dst: &mut [u8], cur: &mut usize, vals: &[f32]| -> u32 {
                let off = *cur as u32;
                let byte_off = p_off_merged + *cur * 4;
                let bytes = vals.len() * 4;
                write_f32_le(&mut dst[byte_off..byte_off + bytes], vals);
                *cur += vals.len();
                off
            };
            let push_l = |dst: &mut [u8],
                          w16_cur: &mut usize,
                          p_cur: &mut usize,
                          pl: PackedLinear|
             -> GpuLinear {
                let w16_off_v4 = if !pl.w8.is_empty() {
                    let off = (*w16_cur / 2) as u32;
                    let byte_off = *w16_cur * 2;
                    let bytes = pl.w8.len() * 4;
                    write_u32_le(&mut dst[byte_off..byte_off + bytes], &pl.w8);
                    *w16_cur += pl.w8.len() * 2;
                    off
                } else if !pl.w16.is_empty() {
                    let off = (*w16_cur / 4) as u32;
                    let byte_off = *w16_cur * 2;
                    let bytes = pl.w16.len() * 2;
                    write_u16_le(&mut dst[byte_off..byte_off + bytes], &pl.w16);
                    *w16_cur += pl.w16.len();
                    off
                } else {
                    0
                };
                let w32_off = if pl.w32.is_empty() {
                    0
                } else {
                    push_p(dst, p_cur, &pl.w32)
                };
                let scale_off = push_p(dst, p_cur, &pl.scales);
                let bias_off = push_p(dst, p_cur, &pl.bias);
                GpuLinear {
                    in_dim: pl.in_dim,
                    out_dim: pl.out_dim,
                    w16_off_v4,
                    w32_off,
                    scale_off,
                    bias_off,
                }
            };
            let _ = push_p(dst, &mut p_cur, &pos_vals);
            let _ = push_p(dst, &mut p_cur, &kind_vals);
            let _ = push_p(dst, &mut p_cur, &emb_norm.weight);
            let _ = push_p(dst, &mut p_cur, &emb_norm.bias);
            let mut layers = Vec::with_capacity(packed_layers.len());
            for layer in packed_layers {
                layers.push(GpuLayer {
                    query_cls: layer
                        .query
                        .map(|pl| push_l(dst, &mut w16_cur, &mut p_cur, pl)),
                    proj: push_l(dst, &mut w16_cur, &mut p_cur, layer.projection),
                    attn_out: push_l(dst, &mut w16_cur, &mut p_cur, layer.attention_out),
                    norm1_w: push_p(dst, &mut p_cur, &layer.norm1.weight),
                    norm1_b: push_p(dst, &mut p_cur, &layer.norm1.bias),
                    up: push_l(dst, &mut w16_cur, &mut p_cur, layer.up),
                    down: push_l(dst, &mut w16_cur, &mut p_cur, layer.down),
                    norm2_w: push_p(dst, &mut p_cur, &layer.norm2.weight),
                    norm2_b: push_p(dst, &mut p_cur, &layer.norm2.bias),
                });
            }
            let head = packed_head.map(|head| GpuHead {
                dense: head
                    .dense
                    .map(|pl| push_l(dst, &mut w16_cur, &mut p_cur, pl)),
                output: push_l(dst, &mut w16_cur, &mut p_cur, head.output),
            });
            ensure!(
                w16_cur == half_len && p_cur == params_len,
                "GPU 权重布局与预计算长度不一致"
            );
            if word_raw_bytes > 0 {
                dst[w_off_merged..w_off_merged + word_raw_bytes].copy_from_slice(word_raw);
            }
            ctx.begin()?;
            if w16_raw_bytes > 0 {
                ctx.copy_buffer(&staging, 0, &w16_buf, 0, w16_raw_bytes as u64);
            }
            if params_raw_bytes > 0 {
                ctx.copy_buffer(
                    &staging,
                    p_off_merged as u64,
                    &params_buf,
                    0,
                    params_raw_bytes as u64,
                );
            }
            if word_raw_bytes > 0 {
                ctx.copy_buffer(
                    &staging,
                    w_off_merged as u64,
                    &word_buf,
                    0,
                    word_raw_bytes as u64,
                );
            }
            ctx.submit_and_wait()?;
            (layers, head)
        } else {
            // Stream w16 first, then params, then word_raw through 2 x 32 MiB staging
            // slots so DMA copy overlaps host staging writes with zero slab copy.
            let mut up = StreamUploader::new(&ctx, 32 << 20)?;
            let mut w16_cur = 0usize;
            let mut p_cur = 0usize;

            up.begin_target(0);
            let mut w16_offs_layers = Vec::with_capacity(packed_layers.len());
            for layer in &packed_layers {
                let mut stream_w16 = |pl: &PackedLinear| -> Result<u32> {
                    if !pl.w8.is_empty() {
                        let off = (w16_cur / 2) as u32;
                        up.write_u32(&w16_buf, &pl.w8)?;
                        w16_cur += pl.w8.len() * 2;
                        Ok(off)
                    } else if !pl.w16.is_empty() {
                        let off = (w16_cur / 4) as u32;
                        up.write_u16(&w16_buf, &pl.w16)?;
                        w16_cur += pl.w16.len();
                        Ok(off)
                    } else {
                        Ok(0)
                    }
                };
                let q = layer.query.as_ref().map(&mut stream_w16).transpose()?;
                let p = stream_w16(&layer.projection)?;
                let ao = stream_w16(&layer.attention_out)?;
                let u = stream_w16(&layer.up)?;
                let d_off = stream_w16(&layer.down)?;
                w16_offs_layers.push((q, p, ao, u, d_off));
            }
            let head_w16_offs = if let Some(head) = &packed_head {
                let mut stream_w16 = |pl: &PackedLinear| -> Result<u32> {
                    if !pl.w8.is_empty() {
                        let off = (w16_cur / 2) as u32;
                        up.write_u32(&w16_buf, &pl.w8)?;
                        w16_cur += pl.w8.len() * 2;
                        Ok(off)
                    } else if !pl.w16.is_empty() {
                        let off = (w16_cur / 4) as u32;
                        up.write_u16(&w16_buf, &pl.w16)?;
                        w16_cur += pl.w16.len();
                        Ok(off)
                    } else {
                        Ok(0)
                    }
                };
                (
                    head.dense.as_ref().map(&mut stream_w16).transpose()?,
                    stream_w16(&head.output)?,
                )
            } else {
                (None, 0)
            };
            up.flush(&w16_buf)?;

            up.begin_target(0);
            let push_p =
                |up: &mut StreamUploader<'_>, p_cur: &mut usize, vals: &[f32]| -> Result<u32> {
                    let off = *p_cur as u32;
                    up.write_f32(&params_buf, vals)?;
                    *p_cur += vals.len();
                    Ok(off)
                };
            let finish_lin = |up: &mut StreamUploader<'_>,
                              p_cur: &mut usize,
                              pl: PackedLinear,
                              w16_off_v4: u32|
             -> Result<GpuLinear> {
                let w32_off = if pl.w32.is_empty() {
                    0
                } else {
                    push_p(up, p_cur, &pl.w32)?
                };
                let scale_off = push_p(up, p_cur, &pl.scales)?;
                let bias_off = push_p(up, p_cur, &pl.bias)?;
                Ok(GpuLinear {
                    in_dim: pl.in_dim,
                    out_dim: pl.out_dim,
                    w16_off_v4,
                    w32_off,
                    scale_off,
                    bias_off,
                })
            };
            let _ = push_p(&mut up, &mut p_cur, &pos_vals)?;
            let _ = push_p(&mut up, &mut p_cur, &kind_vals)?;
            let _ = push_p(&mut up, &mut p_cur, &emb_norm.weight)?;
            let _ = push_p(&mut up, &mut p_cur, &emb_norm.bias)?;
            let mut layers = Vec::with_capacity(packed_layers.len());
            for (layer, (q_w16, p_w16, ao_w16, u_w16, d_w16)) in
                packed_layers.into_iter().zip(w16_offs_layers)
            {
                let query_cls = layer
                    .query
                    .zip(q_w16)
                    .map(|(pl, off)| finish_lin(&mut up, &mut p_cur, pl, off))
                    .transpose()?;
                let proj = finish_lin(&mut up, &mut p_cur, layer.projection, p_w16)?;
                let attn_out = finish_lin(&mut up, &mut p_cur, layer.attention_out, ao_w16)?;
                let norm1_w = push_p(&mut up, &mut p_cur, &layer.norm1.weight)?;
                let norm1_b = push_p(&mut up, &mut p_cur, &layer.norm1.bias)?;
                let up_lin = finish_lin(&mut up, &mut p_cur, layer.up, u_w16)?;
                let down = finish_lin(&mut up, &mut p_cur, layer.down, d_w16)?;
                let norm2_w = push_p(&mut up, &mut p_cur, &layer.norm2.weight)?;
                let norm2_b = push_p(&mut up, &mut p_cur, &layer.norm2.bias)?;
                layers.push(GpuLayer {
                    query_cls,
                    proj,
                    attn_out,
                    norm1_w,
                    norm1_b,
                    up: up_lin,
                    down,
                    norm2_w,
                    norm2_b,
                });
            }
            let head = if let Some(head) = packed_head {
                let dense = head
                    .dense
                    .zip(head_w16_offs.0)
                    .map(|(pl, off)| finish_lin(&mut up, &mut p_cur, pl, off))
                    .transpose()?;
                let output = finish_lin(&mut up, &mut p_cur, head.output, head_w16_offs.1)?;
                Some(GpuHead { dense, output })
            } else {
                None
            };
            up.flush(&params_buf)?;
            ensure!(
                w16_cur == half_len && p_cur == params_len,
                "GPU 权重布局与预计算长度不一致"
            );

            up.begin_target(0);
            up.write_bytes(&word_buf, word_raw)?;
            up.flush(&word_buf)?;
            up.finish()?;
            (layers, head)
        };
        let pos_emb_off = 0u32;
        let kind_emb_off = pos_vals.len() as u32;
        let emb_ln_w = kind_emb_off + kind_vals.len() as u32;
        let emb_ln_b = emb_ln_w + emb_norm.weight.len() as u32;

        // Initial scratch buffers sized for typical waves (grow monotonically if needed).
        let init_tokens = 2048usize.min(
            ((ctx.max_storage_buffer_range() / (d as u64 * 48).max(1)) as usize)
                .max(64)
                .next_multiple_of(64),
        );
        let init_spans = 128usize;
        let mut encoder = Self {
            ctx,
            model,
            profile,
            name,
            pipes,
            w16_buf,
            params_buf,
            word_buf,
            scratch: None,
            word_zero,
            word_scale,
            pos_emb_off,
            kind_emb_off,
            emb_ln_w,
            emb_ln_b,
            eps: emb_norm.eps,
            layers,
            head,
            meta_host: Vec::with_capacity(init_tokens * 6 + init_spans * 2),
        };
        encoder.ensure_scratch(init_tokens, init_spans, 0)?;
        Ok(encoder)
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn out_is_per_span(&self) -> bool {
        self.profile.cls || self.model.task == Task::Embedding
    }

    fn max_wave_tokens(&self) -> usize {
        let base = if self.profile.width >= 1024 {
            8192usize
        } else {
            16384usize
        };
        let d = self.profile.width as u64;
        // coop act32 holds ~2*m_pad*d f32 (~8*d B/tok); tiled holds 10*m_pad*d f32 (~40*d B/tok).
        let range_bytes_per_tok = (d * if self.ctx.coop_mat() { 12 } else { 42 }).max(1);
        let range_cap = (self.ctx.max_storage_buffer_range() / range_bytes_per_tok) as usize;
        let vram_bytes_per_tok = (d * if self.ctx.coop_mat() { 20 } else { 42 }).max(1);
        let vram = self.ctx.device_local_bytes();
        let vram_cap = if vram > 0 {
            let budget = (vram / 4).saturating_sub(
                self.w16_buf
                    .size
                    .saturating_add(self.params_buf.size)
                    .saturating_add(self.word_buf.size),
            );
            (budget / vram_bytes_per_tok) as usize
        } else {
            base
        };
        base.min(range_cap)
            .min(vram_cap.max(2048))
            .max(512)
            .min(base)
    }

    #[allow(dead_code)]
    pub(crate) fn device_name(&self) -> &str {
        self.ctx.device_name()
    }

    pub(super) fn record_static_compute_slots(&mut self) -> Result<()> {
        let scratch = self.scratch.as_ref().context("Vulkan 工作缓冲未准备好")?;
        let cap_m_pad = scratch.cap_m_pad;
        let cap_b_pad = scratch.cap_b_pad;
        let d = self.profile.width;
        let n_heads = self.profile.heads;
        let head_dim = d / n_heads;
        let inv_sqrt_h = (head_dim as f32).sqrt().recip();
        let coop = self.ctx.coop_mat();
        let d4 = d / 4;

        let off_hidden = 0u32;
        let off_proj = (cap_m_pad * d) as u32;
        let off_heads = (cap_m_pad * d * 4) as u32;
        let off_residual = if coop {
            (cap_m_pad * d) as u32
        } else {
            (cap_m_pad * d * 5) as u32
        };
        let off_ff = (cap_m_pad * d * 6) as u32;
        let off_cls = if coop {
            (cap_m_pad * d * 2) as u32
        } else {
            (cap_m_pad * d * 10) as u32
        };
        let off_qcls = (cap_m_pad * d * 10 + cap_b_pad * d) as u32;

        let off_act16_v4 = 0u32;
        let off_ff16_v4 = (cap_m_pad * d4) as u32;
        let off_proj16_v4 = off_ff16_v4;
        let off_qcls16_v4 = (cap_m_pad * d4 * 3) as u32;
        let off_cls16_v4 = (cap_m_pad * d4 * 5) as u32;

        // Meta_u32 indirect dispatch byte offsets (16 + slot_idx*3 u32s):
        // 0=embed(m_pad,1,1), 1=b_pad(b_pad,1,1), 2=attn_all_tiled(num_tiles,n_heads,1),
        // 3=attn_all(m_pad,n_heads,1), 4=attn_cls(b_pad,n_heads,1), 5=pool(n_spans,1,1),
        // 6=gemm_m_proj(proj_gx,m_pad/64,1), 7=gemm_m_d(d/64,m_pad/64,1),
        // 8=gemm_m_up(4d/64,m_pad/64,1), 9=gemm_cls_d(d/64,b_pad/64,1),
        // 10=gemm_m_kv(2d/64,m_pad/64,1), 11=gemm_out_d(d/64,out_rows/64,1),
        // 12=gemm_out_cls(out/64,out_rows/64,1), 13=gemm_cls_up(4d/64,b_pad/64,1).
        let ind = |idx: u64| -> u64 { (16 + idx * 3) * 4 };

        for (slot, meta_buf) in scratch.meta.iter().enumerate() {
            self.ctx.begin_slot_flags(slot, false)?;
            self.ctx.inter_wave_barrier_slot(slot);
            self.ctx.bind_descriptors_slot(slot);

            // 1. Embedding + LayerNorm (Meta_u32[0]=T, [5..8]=meta_word/pos/type)
            self.ctx.dispatch_indirect_slot(
                slot,
                &self.pipes.embed,
                &[
                    0,
                    d as u32,
                    self.pos_emb_off,
                    self.kind_emb_off,
                    self.emb_ln_w,
                    self.emb_ln_b,
                    self.eps.to_bits(),
                    off_hidden,
                    off_act16_v4,
                    self.word_zero,
                    self.word_scale.to_bits(),
                    5,
                    6,
                    7,
                    cap_m_pad as u32,
                ],
                meta_buf,
                ind(0),
            );
            self.ctx.compute_barrier_slot(slot);

            let mut cur_m_idx = 0u32; // 0=total_tok, 2=n_spans
            let mut cur_m_pad = cap_m_pad;
            let mut cur_x_off = off_hidden;
            let mut cur_x16_off = off_act16_v4;

            // 2. Encoder blocks
            for (li, layer) in self.layers.iter().enumerate() {
                let is_last = li + 1 == self.layers.len();
                let qkv_stride = if layer.query_cls.is_some() {
                    2 * d
                } else {
                    3 * d
                };
                let is_cls_layer = layer.query_cls.is_some();
                let (out_m_idx, out_m_pad, out_x_off, out_x16_off) =
                    if let Some(q_cls) = &layer.query_cls {
                        self.dispatch_gemm_indirect_slot(
                            slot,
                            &layer.proj,
                            cur_m_pad,
                            cur_m_idx,
                            cur_x_off,
                            cur_x16_off,
                            off_proj,
                            off_proj16_v4,
                            false,
                            None,
                            coop,
                            meta_buf,
                            ind(10),
                        );
                        self.ctx.dispatch_indirect_slot(
                            slot,
                            self.pipes.gather_cls.as_ref().unwrap(),
                            &[
                                2,
                                cap_b_pad as u32,
                                d as u32,
                                off_hidden,
                                off_cls,
                                off_cls16_v4,
                                9,
                            ],
                            meta_buf,
                            ind(1),
                        );
                        self.ctx.compute_barrier_slot(slot);
                        self.dispatch_gemm_indirect_slot(
                            slot,
                            q_cls,
                            cap_b_pad,
                            2,
                            off_cls,
                            off_cls16_v4,
                            off_qcls,
                            off_qcls16_v4,
                            false,
                            None,
                            coop,
                            meta_buf,
                            ind(9),
                        );
                        self.ctx.compute_barrier_slot(slot);
                        self.ctx.dispatch_indirect_slot(
                            slot,
                            self.pipes.attn_cls.as_ref().unwrap(),
                            &[
                                0,
                                2,
                                n_heads as u32,
                                head_dim as u32,
                                qkv_stride as u32,
                                inv_sqrt_h.to_bits(),
                                if coop { off_proj16_v4 } else { off_proj },
                                if coop { off_qcls16_v4 } else { off_qcls },
                                off_heads,
                                off_act16_v4,
                                8,
                                9,
                                10,
                                cap_b_pad as u32,
                            ],
                            meta_buf,
                            ind(4),
                        );
                        self.ctx.compute_barrier_slot(slot);
                        (2u32, cap_b_pad, off_cls, off_cls16_v4)
                    } else {
                        self.dispatch_gemm_indirect_slot(
                            slot,
                            &layer.proj,
                            cur_m_pad,
                            cur_m_idx,
                            cur_x_off,
                            cur_x16_off,
                            off_proj,
                            off_proj16_v4,
                            false,
                            None,
                            coop,
                            meta_buf,
                            ind(6),
                        );
                        self.ctx.compute_barrier_slot(slot);
                        if let Some(tiled) = &self.pipes.attn_all_tiled {
                            self.ctx.dispatch_indirect_slot(
                                slot,
                                tiled,
                                &[
                                    4,
                                    2,
                                    n_heads as u32,
                                    head_dim as u32,
                                    qkv_stride as u32,
                                    inv_sqrt_h.to_bits(),
                                    if coop { off_proj16_v4 } else { off_proj },
                                    off_heads,
                                    off_act16_v4,
                                    9,
                                    10,
                                    11,
                                    12,
                                ],
                                meta_buf,
                                ind(2),
                            );
                        } else {
                            self.ctx.dispatch_indirect_slot(
                                slot,
                                self.pipes.attn_all.as_ref().unwrap(),
                                &[
                                    0,
                                    2,
                                    n_heads as u32,
                                    head_dim as u32,
                                    qkv_stride as u32,
                                    inv_sqrt_h.to_bits(),
                                    if coop { off_proj16_v4 } else { off_proj },
                                    0,
                                    off_heads,
                                    off_act16_v4,
                                    8,
                                    9,
                                    10,
                                    cur_m_pad as u32,
                                ],
                                meta_buf,
                                ind(3),
                            );
                        }
                        self.ctx.compute_barrier_slot(slot);
                        (cur_m_idx, cur_m_pad, cur_x_off, cur_x16_off)
                    };

                cur_m_idx = out_m_idx;
                cur_m_pad = out_m_pad;
                cur_x_off = out_x_off;
                cur_x16_off = out_x16_off;

                let ind_d = if is_cls_layer { ind(9) } else { ind(7) };
                let ind_m = if is_cls_layer { ind(1) } else { ind(0) };
                let ind_up = if is_cls_layer { ind(10) } else { ind(8) };

                self.dispatch_gemm_indirect_slot(
                    slot,
                    &layer.attn_out,
                    cur_m_pad,
                    cur_m_idx,
                    off_heads,
                    off_act16_v4,
                    off_residual,
                    0,
                    false,
                    Some(cur_x_off),
                    false,
                    meta_buf,
                    ind_d,
                );
                self.ctx.compute_barrier_slot(slot);

                let res_ln = self
                    .pipes
                    .res_ln_f16
                    .as_ref()
                    .unwrap_or(&self.pipes.res_ln_f32);
                self.ctx.dispatch_indirect_slot(
                    slot,
                    res_ln,
                    &[
                        cur_m_idx,
                        cur_m_pad as u32,
                        d as u32,
                        off_residual,
                        cur_x_off,
                        off_residual,
                        off_act16_v4,
                        layer.norm1_w,
                        layer.norm1_b,
                        self.eps.to_bits(),
                    ],
                    meta_buf,
                    ind_m,
                );
                self.ctx.compute_barrier_slot(slot);

                self.dispatch_gemm_indirect_slot(
                    slot,
                    &layer.up,
                    cur_m_pad,
                    cur_m_idx,
                    off_residual,
                    off_act16_v4,
                    off_ff,
                    off_ff16_v4,
                    true,
                    None,
                    coop,
                    meta_buf,
                    if is_cls_layer {
                        // CLS layer has cur_m_pad == cap_b_pad, use ind(10)? Wait: ind(10) is out_dim!
                        // Use ind(13) for cls_up!
                        ind(13)
                    } else {
                        ind_up
                    },
                );
                self.ctx.compute_barrier_slot(slot);

                self.dispatch_gemm_indirect_slot(
                    slot,
                    &layer.down,
                    cur_m_pad,
                    cur_m_idx,
                    off_ff,
                    off_ff16_v4,
                    cur_x_off,
                    0,
                    false,
                    Some(off_residual),
                    false,
                    meta_buf,
                    ind_d,
                );
                self.ctx.compute_barrier_slot(slot);

                let need_next_f16 = coop && !is_last;
                let res_ln2 = if need_next_f16 {
                    self.pipes.res_ln_f16.as_ref().unwrap()
                } else {
                    &self.pipes.res_ln_f32
                };
                self.ctx.dispatch_indirect_slot(
                    slot,
                    res_ln2,
                    &[
                        cur_m_idx,
                        cur_m_pad as u32,
                        d as u32,
                        cur_x_off,
                        off_residual,
                        cur_x_off,
                        off_act16_v4,
                        layer.norm2_w,
                        layer.norm2_b,
                        self.eps.to_bits(),
                    ],
                    meta_buf,
                    ind_m,
                );
                self.ctx.compute_barrier_slot(slot);
                let _ = cur_x16_off;
            }

            // 3. Output head or pooling+L2-norm directly into binding 6 (`Out_f32`).
            if let Some(head) = &self.head {
                let src_off = if let Some(dense) = &head.dense {
                    self.ctx.dispatch_indirect_slot(
                        slot,
                        self.pipes.gemm_f32_tanh.as_ref().unwrap(),
                        &[
                            13,
                            dense.out_dim as u32,
                            dense.in_dim as u32,
                            cur_x_off,
                            dense.w32_off,
                            dense.scale_off,
                            dense.bias_off,
                            off_residual,
                        ],
                        meta_buf,
                        ind(11),
                    );
                    self.ctx.compute_barrier_slot(slot);
                    off_residual
                } else {
                    cur_x_off
                };
                self.ctx.dispatch_indirect_slot(
                    slot,
                    self.pipes.gemm_f32_out.as_ref().unwrap(),
                    &[
                        13,
                        head.output.out_dim as u32,
                        head.output.in_dim as u32,
                        src_off,
                        head.output.w32_off,
                        head.output.scale_off,
                        head.output.bias_off,
                        0,
                    ],
                    meta_buf,
                    ind(12),
                );
            } else {
                self.ctx.dispatch_indirect_slot(
                    slot,
                    self.pipes.pool_l2.as_ref().unwrap(),
                    &[2, d as u32, cur_x_off, 0, 9, 10],
                    meta_buf,
                    ind(5),
                );
            }
            self.ctx.transfer_read_barrier_slot(slot);
            self.ctx.end_slot(slot)?;
        }
        Ok(())
    }

    fn record_wave(
        &mut self,
        slot: usize,
        rows: &[Encoded],
        indices: &[usize],
    ) -> Result<WaveMeta> {
        let d = self.profile.width;
        let coop = self.ctx.coop_mat();
        let n_spans = indices.len();
        let total_tok: usize = indices.iter().map(|&i| rows[i].len()).sum();
        let use_tiled_attn = self.pipes.attn_all_tiled.is_some();
        let attn_br = if coop && use_tiled_attn { 32 } else { 8 };
        let num_tiles: usize = if use_tiled_attn {
            indices
                .iter()
                .map(|&i| rows[i].len().div_ceil(attn_br))
                .sum()
        } else {
            0
        };
        let m_pad = total_tok.next_multiple_of(64);
        let b_pad = n_spans.next_multiple_of(64);
        let out_rows = if self.out_is_per_span() {
            n_spans
        } else {
            total_tok
        };

        let hdr = scratch::META_HEADER_U32S;
        let meta_word_off = hdr as u32;
        let meta_pos_off = (hdr + total_tok) as u32;
        let meta_type_off = (hdr + total_tok * 2) as u32;
        let meta_t2s_off = (hdr + total_tok * 3) as u32;
        let meta_starts_off = (hdr + total_tok * 4) as u32;
        let meta_lens_off = (hdr + total_tok * 4 + n_spans) as u32;
        let meta_tile_span_off = (hdr + total_tok * 4 + n_spans * 2) as u32;
        let meta_tile_qoff_off = (hdr + total_tok * 4 + n_spans * 2 + num_tiles) as u32;

        self.meta_host.clear();
        self.meta_host
            .resize(hdr + total_tok * 4 + n_spans * 2 + num_tiles * 2, 0);

        // Fill Meta_u32[0..16] dynamic dimensions and offsets.
        self.meta_host[0] = total_tok as u32;
        self.meta_host[1] = m_pad as u32;
        self.meta_host[2] = n_spans as u32;
        self.meta_host[3] = b_pad as u32;
        self.meta_host[4] = num_tiles as u32;
        self.meta_host[5] = meta_word_off;
        self.meta_host[6] = meta_pos_off;
        self.meta_host[7] = meta_type_off;
        self.meta_host[8] = meta_t2s_off;
        self.meta_host[9] = meta_starts_off;
        self.meta_host[10] = meta_lens_off;
        self.meta_host[11] = meta_tile_span_off;
        self.meta_host[12] = meta_tile_qoff_off;
        self.meta_host[13] = out_rows as u32;

        // Fill Meta_u32[16..64] indirect dispatch table (14 entries x 3 u32s).
        let n_heads = self.profile.heads as u32;
        let proj_out = self.layers[0].proj.out_dim.div_ceil(64) as u32;
        let d_64 = d.div_ceil(64) as u32;
        let up_64 = (4 * d).div_ceil(64) as u32;
        let m_64 = if coop {
            (m_pad / 64) as u32
        } else {
            total_tok.div_ceil(64) as u32
        };
        let b_64 = if coop {
            (b_pad / 64) as u32
        } else {
            n_spans.div_ceil(64) as u32
        };
        let out_64 = out_rows.div_ceil(64) as u32;
        let (hd_dense_gx, hd_out_gx) = if let Some(head) = &self.head {
            (
                head.dense
                    .as_ref()
                    .map_or(1, |h| h.out_dim.div_ceil(64) as u32),
                head.output.out_dim.div_ceil(64) as u32,
            )
        } else {
            (1, 1)
        };
        let indirect_cmds: [[u32; 3]; 14] = [
            [m_pad as u32, 1, 1],                   // 0: embed / m_pad
            [b_pad as u32, 1, 1],                   // 1: b_pad
            [num_tiles as u32, n_heads, 1],         // 2: attn_all_tiled
            [m_pad as u32, n_heads, 1],             // 3: attn_all
            [b_pad as u32, n_heads, 1],             // 4: attn_cls
            [n_spans as u32, 1, 1],                 // 5: pool_l2
            [proj_out, m_64, 1],                    // 6: gemm_m_proj (3*d for non-CLS layers)
            [d_64, m_64, 1],                        // 7: gemm_m_d
            [up_64, m_64, 1],                       // 8: gemm_m_up
            [d_64, b_64, 1],                        // 9: gemm_cls_d
            [(2 * d).div_ceil(64) as u32, m_64, 1], // 10: gemm_m_kv (2*d for CLS last layer)
            [hd_dense_gx, out_64, 1],               // 11: gemm_out_d
            [hd_out_gx, out_64, 1],                 // 12: gemm_out_cls
            [up_64, b_64, 1],                       // 13: gemm_cls_up
        ];
        for (i, cmd) in indirect_cmds.iter().enumerate() {
            let base = 16 + i * 3;
            self.meta_host[base..base + 3].copy_from_slice(cmd);
        }

        let mut spans = if self.profile.cls || self.model.task == Task::Embedding {
            Vec::new()
        } else {
            Vec::with_capacity(n_spans)
        };
        let mut cursor = 0usize;
        let mut tile_cursor = 0usize;
        for (si, &idx) in indices.iter().enumerate() {
            let row = &rows[idx];
            let len = row.len();
            if !(self.profile.cls || self.model.task == Task::Embedding) {
                spans.push((cursor, len));
            }
            self.meta_host[meta_starts_off as usize + si] = cursor as u32;
            self.meta_host[meta_lens_off as usize + si] = len as u32;
            if use_tiled_attn {
                let mut qoff = 0usize;
                while qoff < len {
                    self.meta_host[meta_tile_span_off as usize + tile_cursor] = si as u32;
                    self.meta_host[meta_tile_qoff_off as usize + tile_cursor] = qoff as u32;
                    tile_cursor += 1;
                    qoff += attn_br;
                }
            }
            let ids = row.ids();
            let tids = row.type_ids();
            let mut non_pad = 0usize;
            for ti in 0..len {
                let id = ids[ti];
                let pos = self.profile.position(id, ti, &mut non_pad);
                let seg = if self.profile.roberta { 0u32 } else { tids[ti] };
                self.meta_host[meta_word_off as usize + cursor + ti] = id;
                self.meta_host[meta_pos_off as usize + cursor + ti] = pos as u32;
                self.meta_host[meta_type_off as usize + cursor + ti] = seg;
                self.meta_host[meta_t2s_off as usize + cursor + ti] = si as u32;
            }
            cursor += len;
        }

        let stride = self.model.dimensions;
        let copy_bytes = (out_rows * stride * 4) as u64;
        let ctx = &self.ctx;
        let scratch = self.scratch.as_mut().context("Vulkan 工作缓冲未准备好")?;
        let meta_bytes = self.meta_host.len() * 4;
        write_u32_le(
            &mut scratch.meta[slot].mapped_slice_mut()[..meta_bytes],
            &self.meta_host,
        );
        if scratch.recorded_copy_bytes[slot] != copy_bytes {
            ctx.record_copy_slot(slot, &scratch.out, &scratch.readback[slot], copy_bytes)?;
            scratch.recorded_copy_bytes[slot] = copy_bytes;
        }
        Ok(WaveMeta { copy_bytes, spans })
    }

    fn decode_wave(
        &self,
        slot: usize,
        inputs: &[Input],
        rows: &[Encoded],
        indices: &[usize],
        meta: &WaveMeta,
        out: &mut [Prediction],
    ) -> Result<()> {
        let stride = self.model.dimensions;
        let scratch = self.scratch.as_ref().context("Vulkan 工作缓冲未准备好")?;
        let raw_bytes = &scratch.readback[slot].mapped_slice()[..meta.copy_bytes as usize];
        let chunks = raw_bytes.as_chunks::<4>().0;
        if self.model.task == Task::Embedding {
            for (i, &idx) in indices.iter().enumerate() {
                let mut pred = decode::metadata(&rows[idx]);
                let mut vec = Vec::with_capacity(stride);
                for c in &chunks[i * stride..(i + 1) * stride] {
                    let v = f32::from_le_bytes(*c);
                    ensure!(
                        v.is_finite(),
                        "GPU 推理输出包含非有限数值，请核对输入或更换后端"
                    );
                    vec.push(v);
                }
                pred.values = vec;
                out[idx] = pred;
            }
            Ok(())
        } else {
            let mut values = Vec::with_capacity(chunks.len());
            for c in chunks {
                let v = f32::from_le_bytes(*c);
                ensure!(
                    v.is_finite(),
                    "GPU 推理输出包含非有限数值，请核对输入或更换后端"
                );
                values.push(v);
            }
            for (i, &idx) in indices.iter().enumerate() {
                let (s, len) = if self.profile.cls {
                    (i, 1)
                } else {
                    meta.spans[i]
                };
                out[idx] = decode::prediction(
                    self.model,
                    &values[s * stride..(s + len) * stride],
                    &rows[idx],
                    &inputs[idx].text,
                )?;
            }
            Ok(())
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_gemm_indirect_slot(
        &self,
        slot: usize,
        lin: &GpuLinear,
        m_pad: usize,
        real_m_idx: u32,
        off_a32: u32,
        off_a16_v4: u32,
        off_out32: u32,
        off_out16_v4: u32,
        fuse_gelu: bool,
        off_res: Option<u32>,
        out_f16: bool,
        meta_buf: &Buffer,
        indirect_byte_offset: u64,
    ) {
        if self.ctx.coop_mat() {
            let pipe = match (fuse_gelu, off_res.is_some(), out_f16) {
                (true, false, true) => self.pipes.gemm_coop_gelu_f16.as_ref().unwrap(),
                (false, false, true) => self.pipes.gemm_coop_f16.as_ref().unwrap(),
                (false, true, false) => self.pipes.gemm_coop_res.as_ref().unwrap(),
                (false, false, false) => self.pipes.gemm_coop.as_ref().unwrap(),
                _ => unreachable!(),
            };
            if let Some(res_off) = off_res {
                self.ctx.dispatch_indirect_slot(
                    slot,
                    pipe,
                    &[
                        m_pad as u32,
                        real_m_idx,
                        lin.out_dim as u32,
                        lin.in_dim as u32,
                        off_a16_v4,
                        lin.w16_off_v4,
                        lin.scale_off,
                        lin.bias_off,
                        off_out32,
                        off_out16_v4,
                        res_off,
                    ],
                    meta_buf,
                    indirect_byte_offset,
                );
            } else {
                self.ctx.dispatch_indirect_slot(
                    slot,
                    pipe,
                    &[
                        m_pad as u32,
                        real_m_idx,
                        lin.out_dim as u32,
                        lin.in_dim as u32,
                        off_a16_v4,
                        lin.w16_off_v4,
                        lin.scale_off,
                        lin.bias_off,
                        off_out32,
                        off_out16_v4,
                    ],
                    meta_buf,
                    indirect_byte_offset,
                );
            }
        } else {
            let pipe = match (fuse_gelu, off_res.is_some()) {
                (true, false) => self.pipes.gemm_f32_gelu.as_ref().unwrap(),
                (false, true) => self.pipes.gemm_f32_res.as_ref().unwrap(),
                (false, false) => self.pipes.gemm_f32.as_ref().unwrap(),
                _ => unreachable!(),
            };
            if let Some(res_off) = off_res {
                self.ctx.dispatch_indirect_slot(
                    slot,
                    pipe,
                    &[
                        real_m_idx,
                        lin.out_dim as u32,
                        lin.in_dim as u32,
                        off_a32,
                        lin.w32_off,
                        lin.scale_off,
                        lin.bias_off,
                        off_out32,
                        res_off,
                    ],
                    meta_buf,
                    indirect_byte_offset,
                );
            } else {
                self.ctx.dispatch_indirect_slot(
                    slot,
                    pipe,
                    &[
                        real_m_idx,
                        lin.out_dim as u32,
                        lin.in_dim as u32,
                        off_a32,
                        lin.w32_off,
                        lin.scale_off,
                        lin.bias_off,
                        off_out32,
                    ],
                    meta_buf,
                    indirect_byte_offset,
                );
            }
        }
    }
}

struct WaveMeta {
    copy_bytes: u64,
    spans: Vec<(usize, usize)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slab_sizes_include_padding_separate_query_and_float_classifier() {
        let linear = |outputs, half| {
            pack_matrix(
                Projection {
                    input: 32,
                    matrix: Matrix::F32(vec![0.; 32 * outputs]),
                    bias: vec![0.; outputs],
                },
                half,
            )
            .unwrap()
        };
        let norm = || Norm {
            weight: vec![1.; 32],
            bias: vec![0.; 32],
            eps: 1e-5,
        };
        let head = Head {
            dense: Some(linear(32, false)),
            output: linear(3, false),
        };
        for coop in [false, true] {
            let layer = Layer {
                query: Some(linear(32, coop)),
                projection: linear(64, coop),
                attention_out: linear(32, coop),
                up: linear(128, coop),
                down: linear(32, coop),
                norm1: norm(),
                norm2: norm(),
            };
            let rows = if coop {
                4 * 64 + 128
            } else {
                32 + 64 + 32 + 128 + 32
            };
            let half = if coop { rows * 32 } else { 0 };
            let params = 27 + 4 * 32 + 2 * rows + if coop { 0 } else { rows * 32 };
            let layers = [layer];
            assert_eq!(slab_lengths(&layers, None, 27), (half, params));
            assert_eq!(
                slab_lengths(&layers, Some(&head), 27),
                (half, params + (32 + 3) * (32 + 2))
            );
        }
    }

    #[test]
    fn fp32_to_fp16_preserves_small_integers_and_clamps_overflow() {
        for v in [-128i32, -1, 0, 1, 127, 2048] {
            let h = f32_to_f16(v as f32);
            let exp = ((h >> 10) & 0x1f) as i32;
            let mant = (h & 0x03ff) as u32;
            let sign = if (h & 0x8000) != 0 { -1.0f32 } else { 1.0f32 };
            let back = if exp == 0 {
                0.0
            } else {
                sign * (1.0 + mant as f32 / 1024.0) * 2.0f32.powi(exp - 15)
            };
            assert_eq!(back, v as f32);
        }
        assert_eq!(f32_to_f16(1e9), 0x7bff);
        assert_eq!(f32_to_f16(-1e9), 0xfbff);
    }

    #[test]
    fn fp16_subnormal_ties_round_to_even_including_the_normal_boundary() {
        let unit = 2.0f32.powi(-24);
        for lower in 0u16..1024 {
            let mid = (f32::from(lower) + 0.5) * unit;
            let even = lower + (lower & 1);
            assert_eq!(f32_to_f16(mid), even);
            assert_eq!(f32_to_f16(-mid), 0x8000 | even);
            assert_eq!(f32_to_f16(mid.next_down()), lower);
            assert_eq!(f32_to_f16(mid.next_up()), lower + 1);
        }
    }

    #[test]
    fn f16c_and_i8_lut_match_scalar_f32_to_f16_bitwise() {
        for c in i8::MIN..=i8::MAX {
            assert_eq!(i8_to_f16(c), f32_to_f16(f32::from(c)), "i8={c}");
        }
        let all_i8: Vec<i8> = (i8::MIN..=i8::MAX).collect();
        let mut got_i8 = vec![0u16; all_i8.len()];
        convert_i8_to_f16_batch(&all_i8, &mut got_i8);
        for (&c, &h) in all_i8.iter().zip(&got_i8) {
            assert_eq!(h, f32_to_f16(f32::from(c)), "avx2 i8={c}");
        }
        for len in 1..=17 {
            let mut tail = vec![0u16; len];
            convert_i8_to_f16_batch(&all_i8[..len], &mut tail);
            for (&c, &h) in all_i8[..len].iter().zip(&tail) {
                assert_eq!(h, f32_to_f16(f32::from(c)), "tail len={len} i8={c}");
            }
        }
        let mut inputs = vec![
            0.0f32,
            -0.0,
            1.0,
            -1.0,
            65504.0,
            -65504.0,
            1e9,
            -1e9,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
        ];
        let unit = 2.0f32.powi(-24);
        for lower in 0u16..1024 {
            let mid = (f32::from(lower) + 0.5) * unit;
            inputs.extend([mid, -mid, mid.next_down(), mid.next_up()]);
        }
        for i in 0..257 {
            inputs.push((i as f32 - 128.0) * 0.137_5);
        }
        let mut got = vec![0u16; inputs.len()];
        convert_f32_to_f16_batch(&inputs, &mut got);
        for (&x, &h) in inputs.iter().zip(&got) {
            let expected = f32_to_f16(x);
            if x.is_nan() {
                assert_eq!(h & 0x7c00, 0x7c00);
                assert_ne!(h & 0x03ff, 0);
            } else {
                assert_eq!(
                    h, expected,
                    "mismatch for {x}: got {h:#06x}, expected {expected:#06x}"
                );
            }
        }
    }

    #[test]
    fn spirv_pipelines_compile_on_available_vulkan_gpu() {
        let Ok(ctx) = VkContext::create() else {
            eprintln!("no Vulkan GPU available; skipping pipeline compile test");
            return;
        };
        let coop = ctx.coop_mat();
        let sg_reduce = ctx.subgroup_arith();
        let sg_req = sg_reduce.then_some(32);
        for quantized in [false, true] {
            let _ = ctx
                .create_pipeline(
                    &spirv::emit_embed_layernorm(quantized, coop, sg_reduce),
                    sg_req,
                )
                .expect("compile embed pipeline");
        }
        for (gelu, res, tanh, d2h) in [
            (false, false, false, false),
            (false, true, false, false),
            (true, false, false, false),
            (false, false, true, false),
            (false, false, false, true),
        ] {
            let _ = ctx
                .create_pipeline(&spirv::emit_gemm_f32_tiled(gelu, res, tanh, d2h), None)
                .expect("compile fp32 tiled gemm");
        }
        if coop {
            for w8 in [false, true] {
                for (gelu, res, out_f16) in [
                    (false, false, false),
                    (false, true, false),
                    (false, false, true),
                    (true, false, true),
                ] {
                    let _ = ctx
                        .create_pipeline(
                            &spirv::emit_gemm_coop_f16(gelu, res, out_f16, w8),
                            Some(32),
                        )
                        .expect("compile coop 64x64 gemm");
                }
            }
            if sg_reduce {
                for hd_tiles in 2..=4 {
                    let _ = ctx
                        .create_pipeline(&spirv::emit_flash_attn_coop_f16(hd_tiles), Some(32))
                        .expect("compile coop flash attention");
                }
            }
            let _ = ctx
                .create_pipeline(
                    &spirv::emit_residual_layernorm(true, sg_reduce, false),
                    sg_req,
                )
                .expect("compile res_ln_f16");
        }
        let _ = ctx
            .create_pipeline(
                &spirv::emit_flash_attn_varlen(false, coop, sg_reduce),
                coop.then_some(32),
            )
            .expect("compile attn_all");
        if sg_reduce {
            let _ = ctx
                .create_pipeline(&spirv::emit_flash_attn_tiled(coop), Some(32))
                .expect("compile attn_all_tiled");
        }
        let _ = ctx
            .create_pipeline(
                &spirv::emit_flash_attn_varlen(true, coop, sg_reduce),
                coop.then_some(32),
            )
            .expect("compile attn_cls");
        let _ = ctx
            .create_pipeline(
                &spirv::emit_residual_layernorm(false, sg_reduce, false),
                sg_req,
            )
            .expect("compile res_ln_f32");
        let _ = ctx
            .create_pipeline(&spirv::emit_gather_cls(coop), None)
            .expect("compile gather_cls");
        for mean in [false, true] {
            let _ = ctx
                .create_pipeline(&spirv::emit_pool_l2(mean, sg_reduce), sg_req)
                .expect("compile pool_l2");
        }
    }
}
