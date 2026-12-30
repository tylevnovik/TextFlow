//! Zero-download, pure-Rust Vulkan Compute encoder (`specialized_gpu`).
//!
//! Uses `VK_KHR_cooperative_matrix` 16×16×16 FP16×FP16+FP32→FP32 WMMA when
//! available (`+fp16+vk-coop`), with an automatic Vulkan 1.1 FP32 tiled fallback
//! (`+fp32+vk-tiled`). All 8 catalog models run in one command buffer submission
//! per wave with zero external crates and zero runtime DLL downloads.

mod spirv;
#[allow(unsafe_code)]
mod vk;

use super::{
    Profile,
    block::Norm,
    weights::{Matrix, Weights},
};
use crate::{decode, encode::Encoded};
use anyhow::{Result, bail, ensure};
use rayon::prelude::*;
use textflow_models::{Model, Task};
use textflow_neural::{Backend, Input, Prediction};
use vk::{
    Buffer, Pipeline, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, VK_BUFFER_USAGE_TRANSFER_DST_BIT,
    VK_BUFFER_USAGE_TRANSFER_SRC_BIT, VkContext,
};

/// Convert IEEE-754 `f32` to `f16` (round-to-nearest-even, clamped to finite range).
#[inline]
fn f32_to_f16(x: f32) -> u16 {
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

fn write_u16_le(dst: &mut [u8], src: &[u16]) {
    for (chunk, &h) in dst.as_chunks_mut::<2>().0.iter_mut().zip(src) {
        *chunk = h.to_le_bytes();
    }
}

fn write_f32_le(dst: &mut [u8], src: &[f32]) {
    for (chunk, &v) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src) {
        *chunk = v.to_le_bytes();
    }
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

struct GpuHead {
    dense: Option<GpuLinear>,
    output: GpuLinear,
}

struct PipelineNeeds {
    quantized_word: bool,
    has_query_cls: bool,
    has_head: bool,
    has_head_dense: bool,
    pool_mean: bool,
}

struct Pipelines {
    embed: Pipeline,
    gemm_f32: Option<Pipeline>,
    gemm_f32_tanh: Option<Pipeline>,
    gemm_f32_out: Option<Pipeline>,
    gemm_coop: Option<Pipeline>,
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
        let embed = ctx.create_pipeline(
            &spirv::emit_embed_layernorm(needs.quantized_word, coop, sg_reduce),
            sg_req,
        )?;
        let (gemm_f32, gemm_f32_gelu, gemm_coop, gemm_coop_gelu_f16, res_ln_f16) = if coop {
            let g0 = ctx.create_pipeline(&spirv::emit_gemm_coop_f16(false, false), Some(32))?;
            let g1 = ctx.create_pipeline(&spirv::emit_gemm_coop_f16(true, true), Some(32))?;
            let r1 =
                ctx.create_pipeline(&spirv::emit_residual_layernorm(true, sg_reduce), sg_req)?;
            (None, None, Some(g0), Some(g1), Some(r1))
        } else {
            let f0 = ctx.create_pipeline(&spirv::emit_gemm_f32_tiled(false, false, false), None)?;
            let f1 = ctx.create_pipeline(&spirv::emit_gemm_f32_tiled(true, false, false), None)?;
            (Some(f0), Some(f1), None, None, None)
        };
        let gemm_f32_tanh = if needs.has_head_dense {
            Some(ctx.create_pipeline(&spirv::emit_gemm_f32_tiled(false, true, false), None)?)
        } else {
            None
        };
        let gemm_f32_out = if needs.has_head {
            Some(ctx.create_pipeline(&spirv::emit_gemm_f32_tiled(false, false, true), None)?)
        } else {
            None
        };
        let (attn_all, attn_all_tiled) = if sg_reduce {
            (
                None,
                Some(ctx.create_pipeline(&spirv::emit_flash_attn_tiled(coop), Some(32))?),
            )
        } else {
            (
                Some(ctx.create_pipeline(
                    &spirv::emit_flash_attn_varlen(false, coop, sg_reduce),
                    (coop || sg_reduce).then_some(32),
                )?),
                None,
            )
        };
        let (attn_cls, gather_cls) = if needs.has_query_cls {
            (
                Some(ctx.create_pipeline(
                    &spirv::emit_flash_attn_varlen(true, coop, sg_reduce),
                    (coop || sg_reduce).then_some(32),
                )?),
                Some(ctx.create_pipeline(&spirv::emit_gather_cls(coop), None)?),
            )
        } else {
            (None, None)
        };
        let res_ln_f32 =
            ctx.create_pipeline(&spirv::emit_residual_layernorm(false, sg_reduce), sg_req)?;
        let pool_l2 = if !needs.has_head {
            Some(ctx.create_pipeline(&spirv::emit_pool_l2(needs.pool_mean, sg_reduce), sg_req)?)
        } else {
            None
        };
        Ok(Self {
            embed,
            gemm_f32,
            gemm_f32_tanh,
            gemm_f32_out,
            gemm_coop,
            gemm_coop_gelu_f16,
            gemm_f32_gelu,
            attn_all,
            attn_all_tiled,
            attn_cls,
            res_ln_f16,
            res_ln_f32,
            gather_cls,
            pool_l2,
        })
    }
}

struct PackedLinear {
    in_dim: usize,
    out_dim: usize,
    w16: Vec<u16>,
    w32: Vec<f32>,
    scales: Vec<f32>,
    bias: Vec<f32>,
}

fn pack_matrix(
    in_dim: usize,
    out_dim: usize,
    mat: Matrix,
    bias: Vec<f32>,
    coop: bool,
    force_f32: bool,
) -> Result<PackedLinear> {
    let want_f16 = coop && !force_f32;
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
    let (w16, w32, scales) = match mat {
        Matrix::F32(data) => {
            ensure!(data.len() == out_dim * in_dim, "权重维度不匹配");
            let scales = vec![1.0f32; n_pad];
            if want_f16 {
                let mut w16 = vec![0u16; n_pad * in_dim];
                for (dst, &v) in w16.iter_mut().zip(&data) {
                    *dst = f32_to_f16(v);
                }
                (w16, Vec::new(), scales)
            } else {
                (Vec::new(), data, scales)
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
                let mut w16 = vec![0u16; n_pad * in_dim];
                for (dst, &c) in w16.iter_mut().zip(&codes) {
                    *dst = f32_to_f16(f32::from(c));
                }
                (w16, Vec::new(), s_pad)
            } else {
                let w32: Vec<f32> = codes.iter().map(|&c| f32::from(c)).collect();
                (Vec::new(), w32, s_pad)
            }
        }
    };
    let mut b_pad = vec![0.0f32; n_pad];
    b_pad[..out_dim].copy_from_slice(&bias);
    Ok(PackedLinear {
        in_dim,
        out_dim,
        w16,
        w32,
        scales,
        bias: b_pad,
    })
}

fn concat_matrices(mut a: Matrix, b: Matrix) -> Result<Matrix> {
    match (&mut a, b) {
        (Matrix::F32(a), Matrix::F32(b)) => a.extend(b),
        (
            Matrix::I8 {
                codes: a,
                scales: sa,
            },
            Matrix::I8 {
                codes: b,
                scales: sb,
            },
        ) => {
            a.extend(b);
            sa.extend(sb);
        }
        _ => bail!("GPU 注意力投影权重类型不一致"),
    }
    Ok(a)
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

    // Growable scratch & dual-slot IO buffers (overlapping CPU pack/decode with GPU execution)
    act32_buf: Option<Buffer>,
    act16_buf: Option<Buffer>,
    meta_bufs: Option<[Buffer; 2]>,
    out_buf: Option<Buffer>,
    readback_bufs: Option<[Buffer; 2]>,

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

        // Extract raw layer matrices sequentially (Weights::graph is RefCell), then pack in parallel.
        struct RawLayer {
            q_cls: Option<(Matrix, Vec<f32>)>,
            proj: (Matrix, Vec<f32>),
            out: (Matrix, Vec<f32>),
            n1_w: Vec<f32>,
            n1_b: Vec<f32>,
            up: (Matrix, Vec<f32>),
            down: (Matrix, Vec<f32>),
            n2_w: Vec<f32>,
            n2_b: Vec<f32>,
        }
        let mut raw_layers = Vec::with_capacity(profile.depth);
        for i in 0..profile.depth {
            let base = format!("encoder.layer.{i}");
            let load = |name: &str, inp, out| -> Result<(Matrix, Vec<f32>)> {
                let p = format!("{base}.{name}");
                Ok((
                    w.linear(&p, inp, out)?,
                    w.vector(&format!("{p}.bias"), out)?,
                ))
            };
            let (mut proj_m, mut proj_b) = load("attention.self.key", d, d)?;
            let (vm, vb) = load("attention.self.value", d, d)?;
            proj_m = concat_matrices(proj_m, vm)?;
            proj_b.extend(vb);
            let (qm, qb) = load("attention.self.query", d, d)?;
            let q_cls = if profile.cls && i + 1 == profile.depth {
                Some((qm, qb))
            } else {
                proj_m = concat_matrices(proj_m, qm)?;
                proj_b.extend(qb);
                None
            };
            let out = load("attention.output.dense", d, d)?;
            let n1 = Norm::new(&w, &format!("{base}.attention.output"), profile)?;
            let up = load("intermediate.dense", d, 4 * d)?;
            let down = load("output.dense", 4 * d, d)?;
            let n2 = Norm::new(&w, &format!("{base}.output"), profile)?;
            raw_layers.push(RawLayer {
                q_cls,
                proj: (proj_m, proj_b),
                out,
                n1_w: n1.weight,
                n1_b: n1.bias,
                up,
                down,
                n2_w: n2.weight,
                n2_b: n2.bias,
            });
        }

        // Extract optional classification/NER head (always kept in FP32).
        let raw_head = match model.task {
            Task::Embedding => None,
            Task::Ner => {
                let m = w.linear("classifier", d, model.dimensions)?;
                let b = w.vector("classifier.bias", model.dimensions)?;
                Some((None, (d, model.dimensions, m, b)))
            }
            Task::Sentiment => {
                let dm = w.linear("pooler.dense", d, d)?;
                let db = w.vector("pooler.dense.bias", d)?;
                let om = w.linear("classifier", d, model.dimensions)?;
                let ob = w.vector("classifier.bias", model.dimensions)?;
                Some((Some((d, d, dm, db)), (d, model.dimensions, om, ob)))
            }
            Task::Rerank | Task::ZeroShot => {
                let dm = w.linear("classifier.dense", d, d)?;
                let db = w.vector("classifier.dense.bias", d)?;
                let om = w.linear("classifier.out_proj", d, model.dimensions)?;
                let ob = w.vector("classifier.out_proj.bias", model.dimensions)?;
                Some((Some((d, d, dm, db)), (d, model.dimensions, om, ob)))
            }
            Task::Acceleration => bail!("加速包不是推理模型"),
        };

        // Pack all layers in parallel (FP16 for CoopMat or FP32 for fallback).
        let pack_layer = |rl: RawLayer| -> Result<_> {
            let proj_out = if rl.q_cls.is_some() { 2 * d } else { 3 * d };
            let q_cls = rl
                .q_cls
                .map(|(m, b)| pack_matrix(d, d, m, b, coop, false))
                .transpose()?;
            let proj = pack_matrix(d, proj_out, rl.proj.0, rl.proj.1, coop, false)?;
            let out = pack_matrix(d, d, rl.out.0, rl.out.1, coop, false)?;
            let up = pack_matrix(d, 4 * d, rl.up.0, rl.up.1, coop, false)?;
            let down = pack_matrix(4 * d, d, rl.down.0, rl.down.1, coop, false)?;
            Ok((
                q_cls, proj, out, rl.n1_w, rl.n1_b, up, down, rl.n2_w, rl.n2_b,
            ))
        };
        let packed_layers = if let Some(pool) = dispatch {
            pool.install(|| {
                raw_layers
                    .into_par_iter()
                    .map(pack_layer)
                    .collect::<Result<Vec<_>>>()
            })?
        } else {
            raw_layers
                .into_iter()
                .map(pack_layer)
                .collect::<Result<Vec<_>>>()?
        };

        // Assemble slabs: W_f16 (u16) and Params_f32 (f32).
        let mut w16_slab: Vec<u16> = Vec::new();
        let mut params_slab: Vec<f32> = Vec::new();
        let push_params = |slab: &mut Vec<f32>, vals: &[f32]| -> u32 {
            let off = slab.len() as u32;
            slab.extend_from_slice(vals);
            off
        };
        let push_lin = |w16: &mut Vec<u16>, params: &mut Vec<f32>, pl: PackedLinear| -> GpuLinear {
            let w16_off_v4 = if pl.w16.is_empty() {
                0
            } else {
                let off = (w16.len() / 4) as u32;
                w16.extend_from_slice(&pl.w16);
                off
            };
            let w32_off = if pl.w32.is_empty() {
                0
            } else {
                push_params(params, &pl.w32)
            };
            let scale_off = push_params(params, &pl.scales);
            let bias_off = push_params(params, &pl.bias);
            GpuLinear {
                in_dim: pl.in_dim,
                out_dim: pl.out_dim,
                w16_off_v4,
                w32_off,
                scale_off,
                bias_off,
            }
        };

        let pos_emb_off = push_params(&mut params_slab, &pos_emb.decode_all_f32());
        let kind_emb_off = push_params(&mut params_slab, &kind_emb.decode_all_f32());
        let emb_ln_w = push_params(&mut params_slab, &emb_norm.weight);
        let emb_ln_b = push_params(&mut params_slab, &emb_norm.bias);

        let mut layers = Vec::with_capacity(packed_layers.len());
        for (q_cls, proj, out, n1_w, n1_b, up, down, n2_w, n2_b) in packed_layers {
            layers.push(GpuLayer {
                query_cls: q_cls.map(|pl| push_lin(&mut w16_slab, &mut params_slab, pl)),
                proj: push_lin(&mut w16_slab, &mut params_slab, proj),
                attn_out: push_lin(&mut w16_slab, &mut params_slab, out),
                norm1_w: push_params(&mut params_slab, &n1_w),
                norm1_b: push_params(&mut params_slab, &n1_b),
                up: push_lin(&mut w16_slab, &mut params_slab, up),
                down: push_lin(&mut w16_slab, &mut params_slab, down),
                norm2_w: push_params(&mut params_slab, &n2_w),
                norm2_b: push_params(&mut params_slab, &n2_b),
            });
        }

        let head = if let Some((dense_opt, (oi, oo, om, ob))) = raw_head {
            let dense = if let Some((di, do_, dm, db)) = dense_opt {
                let pl = pack_matrix(di, do_, dm, db, coop, true)?;
                Some(push_lin(&mut w16_slab, &mut params_slab, pl))
            } else {
                None
            };
            let pl = pack_matrix(oi, oo, om, ob, coop, true)?;
            let output = push_lin(&mut w16_slab, &mut params_slab, pl);
            Some(GpuHead { dense, output })
        } else {
            None
        };

        // Compile only the SPIR-V compute pipelines this model dispatches.
        let needs = PipelineNeeds {
            quantized_word,
            has_query_cls: layers.iter().any(|l| l.query_cls.is_some()),
            has_head: head.is_some(),
            has_head_dense: head.as_ref().is_some_and(|h| h.dense.is_some()),
            pool_mean: model.task == Task::Embedding && model.pooling == "mean",
        };
        let pipes = Pipelines::compile(&ctx, needs)?;

        // Allocate immutable DEVICE_LOCAL buffers & upload directly via mapped staging (<= 64 MiB).
        let w16_raw_bytes = w16_slab.len() * 2;
        let params_raw_bytes = params_slab.len() * 4;
        let word_raw_bytes = word_raw.len();
        let w16_bytes = w16_raw_bytes.max(64) as u64;
        let params_bytes = params_raw_bytes.max(64) as u64;
        let word_bytes = word_raw_bytes.next_multiple_of(4).max(64) as u64;
        let p_off = w16_raw_bytes.next_multiple_of(16);
        let w_off = (p_off + params_raw_bytes).next_multiple_of(16);
        let merged_bytes = (w_off + word_raw_bytes).next_multiple_of(16).max(64) as u64;
        let can_merge = merged_bytes <= (64 << 20);
        let staging_cap = if can_merge {
            merged_bytes
        } else {
            w16_bytes.max(params_bytes).max(word_bytes).min(64 << 20)
        };
        let mut staging =
            ctx.alloc_host_upload_buffer(staging_cap, VK_BUFFER_USAGE_TRANSFER_SRC_BIT)?;

        let usage_ro = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT;
        let w16_buf = ctx.alloc_device_buffer(w16_bytes, usage_ro)?;
        let params_buf = ctx.alloc_device_buffer(params_bytes, usage_ro)?;
        let word_buf = ctx.alloc_device_buffer(word_bytes, usage_ro)?;

        if can_merge {
            {
                let dst = staging.mapped_slice_mut();
                if w16_raw_bytes > 0 {
                    write_u16_le(&mut dst[..w16_raw_bytes], &w16_slab);
                }
                if params_raw_bytes > 0 {
                    write_f32_le(&mut dst[p_off..p_off + params_raw_bytes], &params_slab);
                }
                if word_raw_bytes > 0 {
                    dst[w_off..w_off + word_raw_bytes].copy_from_slice(word_raw);
                }
            }
            ctx.begin()?;
            if w16_raw_bytes > 0 {
                ctx.copy_buffer(&staging, 0, &w16_buf, 0, w16_raw_bytes as u64);
            }
            if params_raw_bytes > 0 {
                ctx.copy_buffer(
                    &staging,
                    p_off as u64,
                    &params_buf,
                    0,
                    params_raw_bytes as u64,
                );
            }
            if word_raw_bytes > 0 {
                ctx.copy_buffer(&staging, w_off as u64, &word_buf, 0, word_raw_bytes as u64);
            }
            ctx.submit_and_wait()?;
        } else {
            let cap_u16 = (staging.size as usize) / 2;
            let mut off = 0usize;
            while off < w16_slab.len() {
                let n = (w16_slab.len() - off).min(cap_u16);
                let bytes = n * 2;
                write_u16_le(
                    &mut staging.mapped_slice_mut()[..bytes],
                    &w16_slab[off..off + n],
                );
                ctx.begin()?;
                ctx.copy_buffer(&staging, 0, &w16_buf, (off * 2) as u64, bytes as u64);
                ctx.submit_and_wait()?;
                off += n;
            }
            let cap_f32 = (staging.size as usize) / 4;
            let mut off = 0usize;
            while off < params_slab.len() {
                let n = (params_slab.len() - off).min(cap_f32);
                let bytes = n * 4;
                write_f32_le(
                    &mut staging.mapped_slice_mut()[..bytes],
                    &params_slab[off..off + n],
                );
                ctx.begin()?;
                ctx.copy_buffer(&staging, 0, &params_buf, (off * 4) as u64, bytes as u64);
                ctx.submit_and_wait()?;
                off += n;
            }
            ctx.upload_to_device(word_raw, &word_buf, 0, &mut staging)?;
        }
        drop(w16_slab);
        drop(params_slab);
        drop(staging);

        // Initial scratch buffers sized for typical waves (grow monotonically if needed).
        let init_tokens = 2048usize.min(
            ((ctx.max_storage_buffer_range() / (d as u64 * 48).max(1)) as usize)
                .max(64)
                .next_multiple_of(64),
        );
        let init_spans = 128usize;
        let (act32_bytes, act16_bytes, meta_bytes, out_bytes) = scratch_sizes(
            init_tokens,
            init_spans,
            d,
            model.dimensions,
            profile.cls,
            ctx.coop_mat(),
        );
        let max_range = ctx.max_storage_buffer_range();
        ensure!(
            w16_buf.size <= max_range
                && params_buf.size <= max_range
                && word_buf.size <= max_range
                && act32_bytes <= max_range
                && act16_bytes <= max_range
                && meta_bytes <= max_range
                && out_bytes <= max_range,
            "模型或工作缓冲超出设备 maxStorageBufferRange 上限 ({max_range} B)"
        );
        let act32_buf = ctx.alloc_device_buffer(act32_bytes, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT)?;
        let act16_buf = ctx.alloc_device_buffer(act16_bytes, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT)?;
        let meta_bufs = [
            ctx.alloc_host_upload_buffer(meta_bytes, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT)?,
            ctx.alloc_host_upload_buffer(meta_bytes, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT)?,
        ];
        let out_buf = ctx.alloc_device_buffer(
            out_bytes,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
        )?;
        let readback_bufs = [
            ctx.alloc_host_readback_buffer(out_bytes, VK_BUFFER_USAGE_TRANSFER_DST_BIT)?,
            ctx.alloc_host_readback_buffer(out_bytes, VK_BUFFER_USAGE_TRANSFER_DST_BIT)?,
        ];

        for (slot, meta_buf) in meta_bufs.iter().enumerate() {
            ctx.update_bindings_slot(
                slot,
                [
                    &w16_buf,
                    &params_buf,
                    &word_buf,
                    &act32_buf,
                    &act16_buf,
                    meta_buf,
                    &out_buf,
                ],
            );
        }

        Ok(Self {
            ctx,
            model,
            profile,
            name,
            pipes,
            w16_buf,
            params_buf,
            word_buf,
            act32_buf: Some(act32_buf),
            act16_buf: Some(act16_buf),
            meta_bufs: Some(meta_bufs),
            out_buf: Some(out_buf),
            readback_bufs: Some(readback_bufs),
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
        })
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn max_wave_tokens(&self) -> usize {
        let base = if self.profile.width >= 1024 {
            8192usize
        } else {
            16384usize
        };
        let d = self.profile.width as u64;
        // act32 holds 10*m_pad*d f32 (~40*d B/tok); add headroom for b_pad*d*2.
        let range_bytes_per_tok = (d * 42).max(1);
        let range_cap = (self.ctx.max_storage_buffer_range() / range_bytes_per_tok) as usize;
        let vram_bytes_per_tok = (d * if self.ctx.coop_mat() { 52 } else { 42 }).max(1);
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

    fn ensure_scratch(&mut self, m_pad: usize, b_pad: usize, max_meta_bytes: u64) -> Result<()> {
        let (a32, a16, meta, out) = scratch_sizes(
            m_pad,
            b_pad,
            self.profile.width,
            self.model.dimensions,
            self.profile.cls,
            self.ctx.coop_mat(),
        );
        let meta = meta.max(max_meta_bytes.max(64));
        let max_range = self.ctx.max_storage_buffer_range();
        ensure!(
            a32 <= max_range && a16 <= max_range && meta <= max_range && out <= max_range,
            "波次临时缓冲超出设备 maxStorageBufferRange 上限 ({max_range} B)"
        );
        let mut dirty = false;
        // Release each undersized buffer before allocating its replacement to avoid
        // a 2x peak VRAM spike during wave growth.
        if self.act32_buf.as_ref().is_none_or(|b| a32 > b.size) {
            self.act32_buf = None;
            self.act32_buf = Some(
                self.ctx
                    .alloc_device_buffer(a32, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT)?,
            );
            dirty = true;
        }
        if self.act16_buf.as_ref().is_none_or(|b| a16 > b.size) {
            self.act16_buf = None;
            self.act16_buf = Some(
                self.ctx
                    .alloc_device_buffer(a16, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT)?,
            );
            dirty = true;
        }
        if self.meta_bufs.as_ref().is_none_or(|b| meta > b[0].size) {
            self.meta_bufs = None;
            self.meta_bufs = Some([
                self.ctx
                    .alloc_host_upload_buffer(meta, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT)?,
                self.ctx
                    .alloc_host_upload_buffer(meta, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT)?,
            ]);
            dirty = true;
        }
        if self.out_buf.as_ref().is_none_or(|b| out > b.size) {
            self.out_buf = None;
            self.readback_bufs = None;
            self.out_buf = Some(self.ctx.alloc_device_buffer(
                out,
                VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
            )?);
            self.readback_bufs = Some([
                self.ctx
                    .alloc_host_readback_buffer(out, VK_BUFFER_USAGE_TRANSFER_DST_BIT)?,
                self.ctx
                    .alloc_host_readback_buffer(out, VK_BUFFER_USAGE_TRANSFER_DST_BIT)?,
            ]);
            dirty = true;
        }
        if dirty {
            let act32_buf = self.act32_buf.as_ref().expect("act32_buf allocated");
            let act16_buf = self.act16_buf.as_ref().expect("act16_buf allocated");
            let meta_bufs = self.meta_bufs.as_ref().expect("meta_bufs allocated");
            let out_buf = self.out_buf.as_ref().expect("out_buf allocated");
            for (slot, meta_buf) in meta_bufs.iter().enumerate() {
                self.ctx.update_bindings_slot(
                    slot,
                    [
                        &self.w16_buf,
                        &self.params_buf,
                        &self.word_buf,
                        act32_buf,
                        act16_buf,
                        meta_buf,
                        out_buf,
                    ],
                );
            }
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub(crate) fn run_indices(
        &mut self,
        inputs: &[Input],
        rows: &[Encoded],
        indices: &[usize],
    ) -> Result<Vec<Prediction>> {
        if indices.is_empty() {
            return Ok(Vec::new());
        }
        self.run_waves(inputs, rows, &[indices])
    }

    /// Execute one or more waves with dual-slot host/GPU pipelining:
    /// while wave `w` runs on the GPU, wave `w+1`'s metadata and command buffer
    /// are recorded in the alternate slot, and wave `w`'s readback is decoded
    /// while wave `w+1` runs.
    pub(crate) fn run_waves(
        &mut self,
        inputs: &[Input],
        rows: &[Encoded],
        waves: &[&[usize]],
    ) -> Result<Vec<Prediction>> {
        let total_out: usize = waves.iter().map(|w| w.len()).sum();
        if total_out == 0 {
            return Ok(Vec::new());
        }
        let use_tiled_attn = self.pipes.attn_all_tiled.is_some();

        // Pre-size shared scratch for the largest wave so no wave reallocates
        // buffers while the previous wave is still executing on the GPU.
        let mut max_m_pad = 0usize;
        let mut max_b_pad = 0usize;
        let mut max_meta_bytes = 0u64;
        for &indices in waves {
            let n_spans = indices.len();
            let total_tok: usize = indices.iter().map(|&i| rows[i].len()).sum();
            let num_tiles: usize = if use_tiled_attn {
                indices.iter().map(|&i| rows[i].len().div_ceil(8)).sum()
            } else {
                0
            };
            let m_pad = total_tok.next_multiple_of(64);
            let b_pad = n_spans.next_multiple_of(64);
            max_m_pad = max_m_pad.max(m_pad);
            max_b_pad = max_b_pad.max(b_pad.max(n_spans));
            max_meta_bytes =
                max_meta_bytes.max(((total_tok * 4 + n_spans * 2 + num_tiles * 2) * 4) as u64);
        }
        self.ensure_scratch(max_m_pad, max_b_pad, max_meta_bytes)?;

        let mut preds = Vec::with_capacity(total_out);
        let mut cur_meta = self.record_wave(0, rows, waves[0])?;
        self.ctx.submit_slot(0)?;

        for w in 0..waves.len() {
            let cur_slot = w & 1;
            let next_meta = if w + 1 < waves.len() {
                let next_slot = (w + 1) & 1;
                Some((next_slot, self.record_wave(next_slot, rows, waves[w + 1])?))
            } else {
                None
            };
            self.ctx.wait_slot(cur_slot)?;
            if let Some((next_slot, _)) = &next_meta {
                self.ctx.submit_slot(*next_slot)?;
            }
            self.decode_wave(cur_slot, inputs, rows, waves[w], &cur_meta, &mut preds)?;
            if let Some((_, meta)) = next_meta {
                cur_meta = meta;
            }
        }
        Ok(preds)
    }

    fn record_wave(
        &mut self,
        slot: usize,
        rows: &[Encoded],
        indices: &[usize],
    ) -> Result<WaveMeta> {
        let d = self.profile.width;
        let n_heads = self.profile.heads;
        let head_dim = d / n_heads;
        let inv_sqrt_h = (head_dim as f32).sqrt().recip();
        let coop = self.ctx.coop_mat();
        let n_spans = indices.len();
        let total_tok: usize = indices.iter().map(|&i| rows[i].len()).sum();
        let use_tiled_attn = self.pipes.attn_all_tiled.is_some();
        let num_tiles: usize = if use_tiled_attn {
            indices.iter().map(|&i| rows[i].len().div_ceil(8)).sum()
        } else {
            0
        };
        let m_pad = total_tok.next_multiple_of(64);
        let b_pad = n_spans.next_multiple_of(64);

        // Pack metadata: word_ids | pos_ids | type_ids | tok_to_span | span_starts | span_lens [| tile_span | tile_qoff]
        self.meta_host.clear();
        let meta_word_off = 0u32;
        let meta_pos_off = total_tok as u32;
        let meta_type_off = (total_tok * 2) as u32;
        let meta_t2s_off = (total_tok * 3) as u32;
        let meta_starts_off = (total_tok * 4) as u32;
        let meta_lens_off = (total_tok * 4 + n_spans) as u32;
        let meta_tile_span_off = (total_tok * 4 + n_spans * 2) as u32;
        let meta_tile_qoff_off = (total_tok * 4 + n_spans * 2 + num_tiles) as u32;
        self.meta_host
            .resize(total_tok * 4 + n_spans * 2 + num_tiles * 2, 0);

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
                    qoff += 8;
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
        let dst = self.meta_bufs.as_mut().expect("meta_bufs allocated")[slot].mapped_slice_mut();
        for (chunk, &v) in dst.as_chunks_mut::<4>().0.iter_mut().zip(&self.meta_host) {
            *chunk = v.to_le_bytes();
        }

        // Activation slab layout in `Act_f32` (element offsets):
        let off_hidden = 0u32;
        let off_proj = (m_pad * d) as u32;
        let off_heads = (m_pad * d * 4) as u32;
        let off_residual = (m_pad * d * 5) as u32;
        let off_ff = (m_pad * d * 6) as u32;
        let off_cls = (m_pad * d * 10) as u32;
        let off_qcls = (m_pad * d * 10 + b_pad * d) as u32;

        // Activation slab layout in `Act_f16` (vec4<f16> element offsets):
        let d4 = d / 4;
        let off_act16_v4 = 0u32;
        let off_ff16_v4 = (m_pad * d4) as u32;
        let off_cls16_v4 = (m_pad * d4 * 5) as u32;

        self.ctx.begin_slot(slot)?;
        self.ctx.bind_descriptors_slot(slot);

        // 1. Embedding + LayerNorm
        self.ctx.dispatch_slot(
            slot,
            &self.pipes.embed,
            &[
                total_tok as u32,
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
                meta_word_off,
                meta_pos_off,
                meta_type_off,
                m_pad as u32,
            ],
            m_pad as u32,
            1,
            1,
        );
        self.ctx.compute_barrier_slot(slot);

        let mut cur_m = total_tok;
        let mut cur_m_pad = m_pad;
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
            let (out_m, out_m_pad, out_x_off, out_x16_off) = if let Some(q_cls) = &layer.query_cls {
                self.dispatch_gemm_slot(
                    slot,
                    &layer.proj,
                    cur_m_pad,
                    cur_m,
                    cur_x_off,
                    cur_x16_off,
                    off_proj,
                    0,
                    false,
                );
                self.ctx.dispatch_slot(
                    slot,
                    self.pipes.gather_cls.as_ref().unwrap(),
                    &[
                        n_spans as u32,
                        b_pad as u32,
                        d as u32,
                        off_hidden,
                        off_cls,
                        off_cls16_v4,
                        meta_starts_off,
                    ],
                    b_pad as u32,
                    1,
                    1,
                );
                self.ctx.compute_barrier_slot(slot);
                self.dispatch_gemm_slot(
                    slot,
                    q_cls,
                    b_pad,
                    n_spans,
                    off_cls,
                    off_cls16_v4,
                    off_qcls,
                    0,
                    false,
                );
                self.ctx.compute_barrier_slot(slot);
                self.ctx.dispatch_slot(
                    slot,
                    self.pipes.attn_cls.as_ref().unwrap(),
                    &[
                        total_tok as u32,
                        n_spans as u32,
                        n_heads as u32,
                        head_dim as u32,
                        qkv_stride as u32,
                        inv_sqrt_h.to_bits(),
                        off_proj,
                        off_qcls,
                        off_heads,
                        off_act16_v4,
                        meta_t2s_off,
                        meta_starts_off,
                        meta_lens_off,
                        b_pad as u32,
                    ],
                    b_pad as u32,
                    n_heads as u32,
                    1,
                );
                self.ctx.compute_barrier_slot(slot);
                (n_spans, b_pad, off_cls, off_cls16_v4)
            } else {
                self.dispatch_gemm_slot(
                    slot,
                    &layer.proj,
                    cur_m_pad,
                    cur_m,
                    cur_x_off,
                    cur_x16_off,
                    off_proj,
                    0,
                    false,
                );
                self.ctx.compute_barrier_slot(slot);
                if let Some(tiled) = &self.pipes.attn_all_tiled {
                    self.ctx.dispatch_slot(
                        slot,
                        tiled,
                        &[
                            num_tiles as u32,
                            n_spans as u32,
                            n_heads as u32,
                            head_dim as u32,
                            qkv_stride as u32,
                            inv_sqrt_h.to_bits(),
                            off_proj,
                            off_heads,
                            off_act16_v4,
                            meta_starts_off,
                            meta_lens_off,
                            meta_tile_span_off,
                            meta_tile_qoff_off,
                        ],
                        num_tiles as u32,
                        n_heads as u32,
                        1,
                    );
                } else {
                    self.ctx.dispatch_slot(
                        slot,
                        self.pipes.attn_all.as_ref().unwrap(),
                        &[
                            total_tok as u32,
                            n_spans as u32,
                            n_heads as u32,
                            head_dim as u32,
                            qkv_stride as u32,
                            inv_sqrt_h.to_bits(),
                            off_proj,
                            0,
                            off_heads,
                            off_act16_v4,
                            meta_t2s_off,
                            meta_starts_off,
                            meta_lens_off,
                            cur_m_pad as u32,
                        ],
                        cur_m_pad as u32,
                        n_heads as u32,
                        1,
                    );
                }
                self.ctx.compute_barrier_slot(slot);
                (cur_m, cur_m_pad, cur_x_off, cur_x16_off)
            };

            cur_m = out_m;
            cur_m_pad = out_m_pad;
            cur_x_off = out_x_off;
            cur_x16_off = out_x16_off;

            self.dispatch_gemm_slot(
                slot,
                &layer.attn_out,
                cur_m_pad,
                cur_m,
                off_heads,
                off_act16_v4,
                off_residual,
                0,
                false,
            );
            self.ctx.compute_barrier_slot(slot);

            let res_ln = self
                .pipes
                .res_ln_f16
                .as_ref()
                .unwrap_or(&self.pipes.res_ln_f32);
            self.ctx.dispatch_slot(
                slot,
                res_ln,
                &[
                    cur_m as u32,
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
                cur_m_pad as u32,
                1,
                1,
            );
            self.ctx.compute_barrier_slot(slot);

            self.dispatch_gemm_slot(
                slot,
                &layer.up,
                cur_m_pad,
                cur_m,
                off_residual,
                off_act16_v4,
                off_ff,
                off_ff16_v4,
                true,
            );
            self.ctx.compute_barrier_slot(slot);

            self.dispatch_gemm_slot(
                slot,
                &layer.down,
                cur_m_pad,
                cur_m,
                off_ff,
                off_ff16_v4,
                cur_x_off,
                0,
                false,
            );
            self.ctx.compute_barrier_slot(slot);

            let need_next_f16 = coop && !is_last;
            let res_ln2 = if need_next_f16 {
                self.pipes.res_ln_f16.as_ref().unwrap()
            } else {
                &self.pipes.res_ln_f32
            };
            self.ctx.dispatch_slot(
                slot,
                res_ln2,
                &[
                    cur_m as u32,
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
                cur_m_pad as u32,
                1,
                1,
            );
            self.ctx.compute_barrier_slot(slot);
            let _ = cur_x16_off;
        }

        // 3. Output head or pooling+L2-norm directly into binding 6 (`Out_f32`).
        let stride = self.model.dimensions;
        let out_rows = if self.profile.cls { n_spans } else { total_tok };
        if let Some(head) = &self.head {
            let src_off = if let Some(dense) = &head.dense {
                self.ctx.dispatch_slot(
                    slot,
                    self.pipes.gemm_f32_tanh.as_ref().unwrap(),
                    &[
                        out_rows as u32,
                        dense.out_dim as u32,
                        dense.in_dim as u32,
                        cur_x_off,
                        dense.w32_off,
                        dense.scale_off,
                        dense.bias_off,
                        off_residual,
                    ],
                    dense.out_dim.div_ceil(64) as u32,
                    out_rows.div_ceil(64) as u32,
                    1,
                );
                self.ctx.compute_barrier_slot(slot);
                off_residual
            } else {
                cur_x_off
            };
            self.ctx.dispatch_slot(
                slot,
                self.pipes.gemm_f32_out.as_ref().unwrap(),
                &[
                    out_rows as u32,
                    head.output.out_dim as u32,
                    head.output.in_dim as u32,
                    src_off,
                    head.output.w32_off,
                    head.output.scale_off,
                    head.output.bias_off,
                    0,
                ],
                head.output.out_dim.div_ceil(64) as u32,
                out_rows.div_ceil(64) as u32,
                1,
            );
        } else {
            self.ctx.dispatch_slot(
                slot,
                self.pipes.pool_l2.as_ref().unwrap(),
                &[
                    n_spans as u32,
                    d as u32,
                    cur_x_off,
                    0,
                    meta_starts_off,
                    meta_lens_off,
                ],
                n_spans as u32,
                1,
                1,
            );
        }

        // 4. Copy Out_f32 -> slot's cached host readback buffer.
        let copy_bytes = (out_rows * stride * 4) as u64;
        self.ctx.transfer_read_barrier_slot(slot);
        self.ctx.copy_buffer_slot(
            slot,
            self.out_buf.as_ref().expect("out_buf allocated"),
            0,
            &self
                .readback_bufs
                .as_ref()
                .expect("readback_bufs allocated")[slot],
            0,
            copy_bytes,
        );
        Ok(WaveMeta { copy_bytes, spans })
    }

    fn decode_wave(
        &self,
        slot: usize,
        inputs: &[Input],
        rows: &[Encoded],
        indices: &[usize],
        meta: &WaveMeta,
        out: &mut Vec<Prediction>,
    ) -> Result<()> {
        let stride = self.model.dimensions;
        let raw_bytes = &self
            .readback_bufs
            .as_ref()
            .expect("readback_bufs allocated")[slot]
            .mapped_slice()[..meta.copy_bytes as usize];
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
                out.push(pred);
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
                out.push(decode::prediction(
                    self.model,
                    &values[s * stride..(s + len) * stride],
                    &rows[idx],
                    &inputs[idx].text,
                )?);
            }
            Ok(())
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_gemm_slot(
        &self,
        slot: usize,
        lin: &GpuLinear,
        m_pad: usize,
        real_m: usize,
        off_a32: u32,
        off_a16_v4: u32,
        off_out32: u32,
        off_out16_v4: u32,
        fuse_gelu: bool,
    ) {
        if self.ctx.coop_mat() {
            let pipe = if fuse_gelu {
                self.pipes.gemm_coop_gelu_f16.as_ref().unwrap()
            } else {
                self.pipes.gemm_coop.as_ref().unwrap()
            };
            let gy = m_pad.div_ceil(64) as u32;
            self.ctx.dispatch_slot(
                slot,
                pipe,
                &[
                    m_pad as u32,
                    real_m as u32,
                    lin.out_dim as u32,
                    lin.in_dim as u32,
                    off_a16_v4,
                    lin.w16_off_v4,
                    lin.scale_off,
                    lin.bias_off,
                    off_out32,
                    off_out16_v4,
                ],
                lin.out_dim.div_ceil(64) as u32,
                gy,
                1,
            );
        } else {
            let pipe = if fuse_gelu {
                self.pipes.gemm_f32_gelu.as_ref().unwrap()
            } else {
                self.pipes.gemm_f32.as_ref().unwrap()
            };
            self.ctx.dispatch_slot(
                slot,
                pipe,
                &[
                    real_m as u32,
                    lin.out_dim as u32,
                    lin.in_dim as u32,
                    off_a32,
                    lin.w32_off,
                    lin.scale_off,
                    lin.bias_off,
                    off_out32,
                ],
                lin.out_dim.div_ceil(64) as u32,
                real_m.div_ceil(64) as u32,
                1,
            );
        }
    }
}

struct WaveMeta {
    copy_bytes: u64,
    spans: Vec<(usize, usize)>,
}

fn scratch_sizes(
    m_pad: usize,
    b_pad: usize,
    d: usize,
    out_dim: usize,
    cls: bool,
    coop: bool,
) -> (u64, u64, u64, u64) {
    let act32_elems = m_pad * d * 10 + b_pad * d * 2;
    let act16_bytes = if coop {
        let act16_v4_elems = m_pad * (d / 4) * 5 + b_pad * (d / 4);
        (act16_v4_elems * 8).max(64) as u64
    } else {
        64
    };
    let meta_elems = m_pad * 6 + b_pad * 2;
    let out_elems = if cls { b_pad } else { m_pad } * out_dim;
    (
        (act32_elems * 4).max(64) as u64,
        act16_bytes,
        (meta_elems * 4).max(64) as u64,
        (out_elems * 4).max(64) as u64,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for (gelu, tanh, d2h) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            let _ = ctx
                .create_pipeline(&spirv::emit_gemm_f32_tiled(gelu, tanh, d2h), None)
                .expect("compile fp32 tiled gemm");
        }
        if coop {
            for (gelu, out_f16) in [(false, false), (true, true)] {
                let _ = ctx
                    .create_pipeline(&spirv::emit_gemm_coop_f16(gelu, out_f16), Some(32))
                    .expect("compile coop 64x64 gemm");
            }
            let _ = ctx
                .create_pipeline(&spirv::emit_residual_layernorm(true, sg_reduce), sg_req)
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
            .create_pipeline(&spirv::emit_residual_layernorm(false, sg_reduce), sg_req)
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
