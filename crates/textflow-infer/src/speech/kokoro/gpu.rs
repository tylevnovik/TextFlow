//! Full-pipeline GPU-resident Kokoro engine powered by pure-Rust SPIR-V Vulkan compute.
//!
//! Uses `VK_KHR_cooperative_matrix` 16×16×16 FP16×FP16+FP32→FP32 when available
//! (`vk-coop-f16`), with an automatic Vulkan 1.1 FP32 tiled fallback (`vk-tiled-f32`).
//! - `run_albert`: executes all 12 ALBERT layers + `bert_encoder` in one submission,
//!   overlapped with CPU `phones()` via `rayon::join`.
//! - `decode_and_generate`: executes `F0/N/encode/decode.0..3 -> zero-copy crop ->
//!   harmonics + forward STFT -> two-stage iSTFTNet vocoder -> inverse STFT` inside
//!   **one single `vkQueueSubmit`**, reading back only the final 24 kHz waveform.

use super::{
    gpu_spirv as spv,
    matrix::{Mat, RawConvWeight, Weights},
};
use crate::specialized::gpu::{
    convert_f32_to_f16_batch, convert_i8_to_f16_batch, create_pipelines_cached,
    vk::{
        Buffer, Pipeline, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        VK_BUFFER_USAGE_TRANSFER_SRC_BIT, VkContext,
    },
    write_f32_le, write_u16_le,
};
use anyhow::{Context, Result, ensure};
use std::{collections::HashMap, f32::consts::FRAC_1_SQRT_2};

const G: &str = "decoder/generator";
const L: &str = "bert/encoder/albert_layer_groups.0/albert_layers.0";
const LP: &str = "bert.encoder.albert_layer_groups.0.albert_layers.0";
const DILATIONS: [usize; 3] = [1, 3, 5];

#[derive(Clone, Copy)]
struct ConvDesc {
    c_in: usize,
    c_out: usize,
    k: usize,
    w16_off_v4: u32,
    w32_off: u32,
    scale_off: u32,
    bias_off: u32,
    is_coop: bool,
}

#[derive(Clone, Copy)]
struct AdainDesc {
    c_real: usize,
    c_pad: usize,
    fc_off: u32,
    alpha_off: u32,
    recip_off: u32,
}

#[derive(Clone, Copy)]
struct BlockDesc {
    adain1: [AdainDesc; 3],
    adain2: [AdainDesc; 3],
    conv1: [ConvDesc; 3],
    conv2: [ConvDesc; 3],
}

#[derive(Clone, Copy)]
struct ResBlockDesc {
    norm1: AdainDesc,
    norm2: AdainDesc,
    conv1: ConvDesc,
    conv2: ConvDesc,
    conv1x1: Option<ConvDesc>,
    pool_filt_off: u32,
    pool_bias_off: u32,
    up: bool,
}

#[derive(Clone, Copy)]
struct AlbertDesc {
    emb_map: ConvDesc,
    qkv: ConvDesc,
    attn_dense: ConvDesc,
    attn_ln_g: u32,
    attn_ln_b: u32,
    ffn: ConvDesc,
    ffn_out: ConvDesc,
    ffn_ln_g: u32,
    ffn_ln_b: u32,
    bert_enc: ConvDesc,
}

#[derive(Clone, Copy)]
struct DecodeDesc {
    f0: [ResBlockDesc; 3],
    n: [ResBlockDesc; 3],
    f0_proj: ConvDesc,
    n_proj: ConvDesc,
    f0_conv: ConvDesc,
    n_conv: ConvDesc,
    asr_res: ConvDesc,
    encode: ResBlockDesc,
    decode: [ResBlockDesc; 4],
}

struct VocoderPipelines {
    leaky_pairs_f16: Option<Pipeline>,
    leaky_pairs_f32: Option<Pipeline>,
    adain_stats: Pipeline,
    adain_snake_f16: Option<Pipeline>,
    adain_snake_f32: Option<Pipeline>,
    adain_leaky_f16: Option<Pipeline>,
    adain_leaky_f32: Option<Pipeline>,
    pool_up2x_f16: Option<Pipeline>,
    pool_up2x_f32: Option<Pipeline>,
    cat4_pad_f16: Option<Pipeline>,
    cat4_pad_f32: Option<Pipeline>,
    conv_coop: Option<Pipeline>,
    conv_coop_res: Option<Pipeline>,
    conv_f32: Pipeline,
    conv_f32_res: Pipeline,
    elementwise: Pipeline,
    harm_steps: Pipeline,
    harm_synth: Pipeline,
    stft_fwd: Pipeline,
    istft_frames: Pipeline,
    istft_ola: Pipeline,
    albert_attn_f16: Option<Pipeline>,
    albert_attn_f32: Option<Pipeline>,
    layernorm_f16: Option<Pipeline>,
    layernorm_f32: Option<Pipeline>,
    gelu_f16: Option<Pipeline>,
    gelu_f32: Option<Pipeline>,
}

impl VocoderPipelines {
    fn compile(ctx: &VkContext, coop: bool) -> Result<Self> {
        let mut spirvs: Vec<(Vec<u32>, Option<u32>)> = Vec::with_capacity(22);
        let mut push = |code: Vec<u32>, req: Option<u32>| -> usize {
            let idx = spirvs.len();
            spirvs.push((code, req));
            idx
        };

        let (
            i_lp16,
            i_lp32,
            i_as16,
            i_as32,
            i_al16,
            i_pu16,
            i_pu32,
            i_c416,
            i_c432,
            i_cc,
            i_ccr,
            i_aa16,
            i_aa32,
            i_ln16,
            i_ln32,
            i_ge16,
            i_ge32,
        ) = if coop {
            (
                Some(push(spv::emit_leaky_pairs(true), None)),
                None,
                Some(push(spv::emit_adain_snake(true), None)),
                None,
                Some(push(spv::emit_adain_leaky(true), None)),
                Some(push(spv::emit_pool_up2x(true), None)),
                None,
                Some(push(spv::emit_cat4_pad(true), None)),
                None,
                Some(push(spv::emit_conv1d_coop_f16(false), Some(32))),
                Some(push(spv::emit_conv1d_coop_f16(true), Some(32))),
                Some(push(spv::emit_albert_attn(true), None)),
                None,
                Some(push(spv::emit_layernorm_f16(true), None)),
                None,
                Some(push(spv::emit_gelu_tanh(true), None)),
                None,
            )
        } else {
            (
                None,
                Some(push(spv::emit_leaky_pairs(false), None)),
                None,
                Some(push(spv::emit_adain_snake(false), None)),
                None,
                None,
                Some(push(spv::emit_pool_up2x(false), None)),
                None,
                Some(push(spv::emit_cat4_pad(false), None)),
                None,
                None,
                None,
                Some(push(spv::emit_albert_attn(false), None)),
                None,
                Some(push(spv::emit_layernorm_f16(false), None)),
                None,
                Some(push(spv::emit_gelu_tanh(false), None)),
            )
        };
        let i_stats = push(spv::emit_adain_stats(), None);
        let i_al32 = push(spv::emit_adain_leaky(false), None);
        let i_cf32 = push(spv::emit_conv1d_f32_tiled(false, false), None);
        let i_cf32r = push(spv::emit_conv1d_f32_tiled(true, false), None);
        let i_ew = push(spv::emit_elementwise(), None);
        let i_hs = push(spv::emit_harmonics_steps(), None);
        let i_hy = push(spv::emit_harmonics_synth(), None);
        let i_sf = push(spv::emit_stft_forward(), None);
        let i_if = push(spv::emit_istft_frames(), None);
        let i_io = push(spv::emit_istft_ola(), None);

        let specs: Vec<(&[u32], Option<u32>)> =
            spirvs.iter().map(|(c, r)| (c.as_slice(), *r)).collect();
        let pipes = create_pipelines_cached(ctx, &specs)?;
        let mut slots: Vec<Option<Pipeline>> = pipes.into_iter().map(Some).collect();
        let mut take = |i: usize| slots[i].take().unwrap();

        Ok(Self {
            leaky_pairs_f16: i_lp16.map(&mut take),
            leaky_pairs_f32: i_lp32.map(&mut take),
            adain_stats: take(i_stats),
            adain_snake_f16: i_as16.map(&mut take),
            adain_snake_f32: i_as32.map(&mut take),
            adain_leaky_f16: i_al16.map(&mut take),
            adain_leaky_f32: Some(take(i_al32)),
            pool_up2x_f16: i_pu16.map(&mut take),
            pool_up2x_f32: i_pu32.map(&mut take),
            cat4_pad_f16: i_c416.map(&mut take),
            cat4_pad_f32: i_c432.map(&mut take),
            conv_coop: i_cc.map(&mut take),
            conv_coop_res: i_ccr.map(&mut take),
            conv_f32: take(i_cf32),
            conv_f32_res: take(i_cf32r),
            elementwise: take(i_ew),
            harm_steps: take(i_hs),
            harm_synth: take(i_hy),
            stft_fwd: take(i_sf),
            istft_frames: take(i_if),
            istft_ola: take(i_io),
            albert_attn_f16: i_aa16.map(&mut take),
            albert_attn_f32: i_aa32.map(&mut take),
            layernorm_f16: i_ln16.map(&mut take),
            layernorm_f32: i_ln32.map(&mut take),
            gelu_f16: i_ge16.map(&mut take),
            gelu_f32: i_ge32.map(&mut take),
        })
    }
}

fn reorder_tap_major_i8_pad(
    codes: &[i8],
    c_out: usize,
    k: usize,
    c_in: usize,
    c_in_pad: usize,
) -> Vec<i8> {
    let mut out = vec![0i8; k * c_out * c_in_pad];
    let stride_in = k * c_in;
    for r in 0..c_out {
        let src_row = &codes[r * stride_in..(r + 1) * stride_in];
        for j in 0..k {
            let src = &src_row[j * c_in..(j + 1) * c_in];
            let dst_off = (j * c_out + r) * c_in_pad;
            out[dst_off..dst_off + c_in].copy_from_slice(src);
        }
    }
    out
}

fn reorder_tap_major_f32_pad(
    data: &[f32],
    c_out: usize,
    k: usize,
    c_in: usize,
    c_in_pad: usize,
) -> Vec<f32> {
    let mut out = vec![0f32; k * c_out * c_in_pad];
    let stride_in = k * c_in;
    for r in 0..c_out {
        let src_row = &data[r * stride_in..(r + 1) * stride_in];
        for j in 0..k {
            let src = &src_row[j * c_in..(j + 1) * c_in];
            let dst_off = (j * c_out + r) * c_in_pad;
            out[dst_off..dst_off + c_in].copy_from_slice(src);
        }
    }
    out
}

struct DynamicBufs {
    cap_slot_elems: u32,
    cap_src_elems: u32,
    cap_out_elems: u32,
    cap_stage_bytes: u64,
    stage_host: Buffer,
    adain_dev: Buffer,
    act_f32_dev: Buffer,
    #[allow(dead_code)] // kept alive while bound to descriptor binding 4
    act_f16_dev: Buffer,
    out_f32_dev: Buffer,
    readback_host: Buffer,
}

pub(super) struct GpuVocoder {
    ctx: VkContext,
    coop: bool,
    pipes: VocoderPipelines,

    // Immutable device-local weights
    w16_buf: Buffer,
    params_buf: Buffer,
    dummy_buf: Buffer,

    // Static parameter offsets
    m_source_off: u32,
    dft_fwd_off: u32,
    dft_bwd_off: u32,

    // Topology descriptors
    albert: AlbertDesc,
    decode: DecodeDesc,
    ups: [ConvDesc; 2],
    noise_convs: [ConvDesc; 2],
    noise_res: [BlockDesc; 2],
    resblocks: [BlockDesc; 6],
    conv_post: ConvDesc,
    // `(fc_path, c_real, is_prosody)`
    adain_names: Vec<(String, usize, bool)>,
    adain_total_floats: usize,

    // Reusable per-utterance host + device scratch
    dyn_bufs: Option<DynamicBufs>,
    adain_host_scratch: Vec<f32>,
}

fn concat_qkv(
    q: &RawConvWeight,
    k: &RawConvWeight,
    v: &RawConvWeight,
    bq: &[f32],
    bk: &[f32],
    bv: &[f32],
) -> (RawConvWeight, Vec<f32>) {
    let mut scales = Vec::with_capacity(q.scales.len() + k.scales.len() + v.scales.len());
    scales.extend_from_slice(&q.scales);
    scales.extend_from_slice(&k.scales);
    scales.extend_from_slice(&v.scales);
    let mut bias = Vec::with_capacity(bq.len() + bk.len() + bv.len());
    bias.extend_from_slice(bq);
    bias.extend_from_slice(bk);
    bias.extend_from_slice(bv);
    let codes = if let (Some(cq), Some(ck), Some(cv)) = (&q.codes, &k.codes, &v.codes) {
        let mut c = Vec::with_capacity(cq.len() + ck.len() + cv.len());
        c.extend_from_slice(cq);
        c.extend_from_slice(ck);
        c.extend_from_slice(cv);
        Some(c)
    } else {
        None
    };
    let f32_data = if codes.is_none() {
        let to_f32 = |r: &RawConvWeight| -> Vec<f32> {
            if let Some(d) = &r.f32_data {
                d.clone()
            } else {
                r.codes
                    .as_ref()
                    .unwrap()
                    .iter()
                    .enumerate()
                    .map(|(i, &q)| f32::from(q) * r.scales[i / r.cols])
                    .collect()
            }
        };
        let mut d = to_f32(q);
        d.extend(to_f32(k));
        d.extend(to_f32(v));
        Some(d)
    } else {
        None
    };
    (
        RawConvWeight {
            rows: q.rows + k.rows + v.rows,
            cols: q.cols,
            scales,
            codes,
            f32_data,
        },
        bias,
    )
}

#[allow(clippy::too_many_arguments)]
fn pack_raw_conv(
    key: &str,
    raw: &RawConvWeight,
    c_in: usize,
    c_in_pad: usize,
    bias: &[f32],
    allow_coop: bool,
    coop: bool,
    w16_slab: &mut Vec<u16>,
    params_slab: &mut Vec<f32>,
) -> Result<ConvDesc> {
    let c_out = raw.rows;
    ensure!(
        raw.cols.is_multiple_of(c_in) && c_in_pad >= c_in,
        "权重维度不匹配: {key} ({}x{}, c_in={c_in}, pad={c_in_pad})",
        raw.rows,
        raw.cols
    );
    let k = raw.cols / c_in;
    ensure!(
        bias.is_empty() || bias.len() == c_out,
        "偏置维度不匹配: {key} (bias={}, c_out={c_out})",
        bias.len()
    );
    let use_coop = coop && allow_coop && c_out.is_multiple_of(64) && c_in_pad.is_multiple_of(32);

    let scale_off = params_slab.len() as u32;
    params_slab.extend_from_slice(&raw.scales);
    let bias_off = params_slab.len() as u32;
    if bias.is_empty() {
        params_slab.resize(params_slab.len() + c_out, 0.0);
    } else {
        params_slab.extend_from_slice(bias);
    }

    if use_coop {
        ensure!(
            w16_slab.len().is_multiple_of(4),
            "FP16 权重偏移未按 vec4 对齐"
        );
        let w16_off_v4 = (w16_slab.len() / 4) as u32;
        let base = w16_slab.len();
        let count = k * c_out * c_in_pad;
        w16_slab.resize(base + count, 0);
        if let Some(codes) = &raw.codes {
            let tap = reorder_tap_major_i8_pad(codes, c_out, k, c_in, c_in_pad);
            convert_i8_to_f16_batch(&tap, &mut w16_slab[base..base + count]);
        } else if let Some(data) = &raw.f32_data {
            let tap = reorder_tap_major_f32_pad(data, c_out, k, c_in, c_in_pad);
            convert_f32_to_f16_batch(&tap, &mut w16_slab[base..base + count]);
        }
        Ok(ConvDesc {
            c_in: c_in_pad,
            c_out,
            k,
            w16_off_v4,
            w32_off: 0,
            scale_off,
            bias_off,
            is_coop: true,
        })
    } else {
        let w32_off = params_slab.len() as u32;
        if let Some(codes) = &raw.codes {
            let deq: Vec<f32> = codes
                .iter()
                .enumerate()
                .map(|(i, &q)| f32::from(q) * raw.scales[i / raw.cols])
                .collect();
            for s in &mut params_slab[scale_off as usize..scale_off as usize + c_out] {
                *s = 1.0;
            }
            params_slab.extend(reorder_tap_major_f32_pad(&deq, c_out, k, c_in, c_in_pad));
        } else if let Some(data) = &raw.f32_data {
            params_slab.extend(reorder_tap_major_f32_pad(data, c_out, k, c_in, c_in_pad));
        }
        Ok(ConvDesc {
            c_in: c_in_pad,
            c_out,
            k,
            w16_off_v4: 0,
            w32_off,
            scale_off,
            bias_off,
            is_coop: false,
        })
    }
}

impl GpuVocoder {
    pub(super) fn new(
        ctx: VkContext,
        w: &Weights,
        raw_convs: HashMap<String, RawConvWeight>,
    ) -> Result<Self> {
        let coop = ctx.coop_mat();
        let pipes = VocoderPipelines::compile(&ctx, coop)?;

        let mut w16_slab: Vec<u16> = Vec::new();
        let mut params_slab: Vec<f32> = Vec::new();
        let mut adain_names: Vec<(String, usize, bool)> = Vec::with_capacity(80);
        let mut adain_total_floats = 0usize;

        let get_raw = |key: &str| -> Result<&RawConvWeight> {
            raw_convs
                .get(key)
                .with_context(|| format!("缺少 GPU 权重 {key}"))
        };
        let get_bias = |key: &str| -> &[f32] { w.get_a(key).unwrap_or(&[]) };
        let push_f32 = |ps: &mut Vec<f32>, slice: &[f32]| -> u32 {
            let off = ps.len() as u32;
            ps.extend_from_slice(slice);
            off
        };
        let mut push_adain = |fc_path: String,
                              c_real: usize,
                              c_pad: usize,
                              is_prosody: bool,
                              alpha: Option<&[f32]>,
                              ps: &mut Vec<f32>|
         -> AdainDesc {
            let fc_off = adain_total_floats as u32;
            adain_total_floats += 2 * c_real;
            adain_names.push((fc_path, c_real, is_prosody));
            let (alpha_off, recip_off) = if let Some(a) = alpha {
                let ao = ps.len() as u32;
                ps.extend_from_slice(&a[..c_real]);
                let ro = ps.len() as u32;
                ps.extend(a[..c_real].iter().map(|&v| 1.0 / v));
                (ao, ro)
            } else {
                (0, 0)
            };
            AdainDesc {
                c_real,
                c_pad,
                fc_off,
                alpha_off,
                recip_off,
            }
        };

        // Static harmonic source + STFT DFT tables
        let m_source_off = params_slab.len() as u32;
        params_slab.extend_from_slice(w.a("decoder/generator/m_source/l_linear.w"));
        params_slab.push(w.a("decoder.generator.m_source.l_linear.bias")[0]);
        let dft_fwd_off = params_slab.len() as u32;
        params_slab.extend_from_slice(w.a("decoder.generator.stft.weight_forward_real"));
        params_slab.extend_from_slice(w.a("decoder.generator.stft.weight_forward_imag"));
        let dft_bwd_off = params_slab.len() as u32;
        params_slab.extend_from_slice(w.a("decoder.generator.stft.weight_backward_real"));
        params_slab.extend_from_slice(w.a("decoder.generator.stft.weight_backward_imag"));

        // 1. ALBERT
        let (qkv_raw, qkv_bias) = concat_qkv(
            get_raw(&format!("{L}/attention/query.w"))?,
            get_raw(&format!("{L}/attention/key.w"))?,
            get_raw(&format!("{L}/attention/value.w"))?,
            w.a(&format!("{LP}.attention.query.bias")),
            w.a(&format!("{LP}.attention.key.bias")),
            w.a(&format!("{LP}.attention.value.bias")),
        );
        let albert = AlbertDesc {
            emb_map: pack_raw_conv(
                "bert/encoder/embedding_hidden_mapping_in.w",
                get_raw("bert/encoder/embedding_hidden_mapping_in.w")?,
                128,
                128,
                w.a("bert.encoder.embedding_hidden_mapping_in.bias"),
                true,
                coop,
                &mut w16_slab,
                &mut params_slab,
            )?,
            qkv: pack_raw_conv(
                "albert_qkv",
                &qkv_raw,
                768,
                768,
                &qkv_bias,
                true,
                coop,
                &mut w16_slab,
                &mut params_slab,
            )?,
            attn_dense: pack_raw_conv(
                &format!("{L}/attention/dense.w"),
                get_raw(&format!("{L}/attention/dense.w"))?,
                768,
                768,
                w.a(&format!("{LP}.attention.dense.bias")),
                true,
                coop,
                &mut w16_slab,
                &mut params_slab,
            )?,
            attn_ln_g: push_f32(
                &mut params_slab,
                w.a(&format!("{LP}.attention.LayerNorm.weight")),
            ),
            attn_ln_b: push_f32(
                &mut params_slab,
                w.a(&format!("{LP}.attention.LayerNorm.bias")),
            ),
            ffn: pack_raw_conv(
                &format!("{L}/ffn.w"),
                get_raw(&format!("{L}/ffn.w"))?,
                768,
                768,
                w.a(&format!("{LP}.ffn.bias")),
                true,
                coop,
                &mut w16_slab,
                &mut params_slab,
            )?,
            ffn_out: pack_raw_conv(
                &format!("{L}/ffn_output.w"),
                get_raw(&format!("{L}/ffn_output.w"))?,
                2048,
                2048,
                w.a(&format!("{LP}.ffn_output.bias")),
                true,
                coop,
                &mut w16_slab,
                &mut params_slab,
            )?,
            ffn_ln_g: push_f32(
                &mut params_slab,
                w.a(&format!("{LP}.full_layer_layer_norm.weight")),
            ),
            ffn_ln_b: push_f32(
                &mut params_slab,
                w.a(&format!("{LP}.full_layer_layer_norm.bias")),
            ),
            bert_enc: pack_raw_conv(
                "bert_encoder.w",
                get_raw("bert_encoder.w")?,
                768,
                768,
                w.a("bert_encoder.bias"),
                true,
                coop,
                &mut w16_slab,
                &mut params_slab,
            )?,
        };

        // 2. Decode (F0/N/encode/decode.0..3)
        let f0_proj = pack_raw_conv(
            "F0_proj.w",
            get_raw("F0_proj.w")?,
            256,
            256,
            w.a("F0_proj.b"),
            false,
            coop,
            &mut w16_slab,
            &mut params_slab,
        )?;
        let n_proj = pack_raw_conv(
            "N_proj.w",
            get_raw("N_proj.w")?,
            256,
            256,
            w.a("N_proj.b"),
            false,
            coop,
            &mut w16_slab,
            &mut params_slab,
        )?;
        let f0_conv = pack_raw_conv(
            "decoder/F0_conv.w",
            get_raw("decoder/F0_conv.w")?,
            1,
            1,
            w.a("decoder/F0_conv.b"),
            false,
            coop,
            &mut w16_slab,
            &mut params_slab,
        )?;
        let n_conv = pack_raw_conv(
            "decoder/N_conv.w",
            get_raw("decoder/N_conv.w")?,
            1,
            1,
            w.a("decoder/N_conv.b"),
            false,
            coop,
            &mut w16_slab,
            &mut params_slab,
        )?;
        let asr_res = pack_raw_conv(
            "decoder/asr_res/asr_res.0.w",
            get_raw("decoder/asr_res/asr_res.0.w")?,
            512,
            512,
            w.a("decoder/asr_res/asr_res.0.b"),
            true,
            coop,
            &mut w16_slab,
            &mut params_slab,
        )?;

        let mut pack_res = |path: &str,
                            c_in_real: usize,
                            c_in_pad: usize,
                            c_out: usize,
                            up: bool,
                            project: bool,
                            is_prosody: bool|
         -> Result<ResBlockDesc> {
            let norm1 = push_adain(
                format!("{path}/norm1/fc"),
                c_in_real,
                c_in_pad,
                is_prosody,
                None,
                &mut params_slab,
            );
            let norm2 = push_adain(
                format!("{path}/norm2/fc"),
                c_out,
                c_out,
                is_prosody,
                None,
                &mut params_slab,
            );
            let conv1 = pack_raw_conv(
                &format!("{path}/conv1.w"),
                get_raw(&format!("{path}/conv1.w"))?,
                c_in_real,
                c_in_pad,
                get_bias(&format!("{path}/conv1.b")),
                true,
                coop,
                &mut w16_slab,
                &mut params_slab,
            )?;
            let conv2 = pack_raw_conv(
                &format!("{path}/conv2.w"),
                get_raw(&format!("{path}/conv2.w"))?,
                c_out,
                c_out,
                get_bias(&format!("{path}/conv2.b")),
                true,
                coop,
                &mut w16_slab,
                &mut params_slab,
            )?;
            let conv1x1 = if project {
                Some(pack_raw_conv(
                    &format!("{path}/conv1x1.w"),
                    get_raw(&format!("{path}/conv1x1.w"))?,
                    c_in_real,
                    c_in_pad,
                    get_bias(&format!("{path}/conv1x1.b")),
                    true,
                    coop,
                    &mut w16_slab,
                    &mut params_slab,
                )?)
            } else {
                None
            };
            let (pool_filt_off, pool_bias_off) = if up {
                let pf = params_slab.len() as u32;
                params_slab.extend_from_slice(w.a(&format!("{path}/pool.w")));
                let pb = params_slab.len() as u32;
                params_slab.extend_from_slice(w.a(&format!("{path}/pool.b")));
                (pf, pb)
            } else {
                (0, 0)
            };
            Ok(ResBlockDesc {
                norm1,
                norm2,
                conv1,
                conv2,
                conv1x1,
                pool_filt_off,
                pool_bias_off,
                up,
            })
        };

        let decode = DecodeDesc {
            f0: [
                pack_res("F0.0", 512, 512, 512, false, false, true)?,
                pack_res("F0.1", 512, 512, 256, true, true, true)?,
                pack_res("F0.2", 256, 256, 256, false, false, true)?,
            ],
            n: [
                pack_res("N.0", 512, 512, 512, false, false, true)?,
                pack_res("N.1", 512, 512, 256, true, true, true)?,
                pack_res("N.2", 256, 256, 256, false, false, true)?,
            ],
            f0_proj,
            n_proj,
            f0_conv,
            n_conv,
            asr_res,
            encode: pack_res("decoder/encode", 514, 544, 1024, false, true, false)?,
            decode: [
                pack_res("decoder/decode.0", 1090, 1120, 1024, false, true, false)?,
                pack_res("decoder/decode.1", 1090, 1120, 1024, false, true, false)?,
                pack_res("decoder/decode.2", 1090, 1120, 1024, false, true, false)?,
                pack_res("decoder/decode.3", 1090, 1120, 512, true, true, false)?,
            ],
        };
        drop(pack_res);

        // 3. Vocoder
        let ups0_b = w.a(&format!("{G}/ups.0.b")).repeat(10);
        let ups1_b = w.a(&format!("{G}/ups.1.b")).repeat(6);
        let ups = [
            pack_raw_conv(
                &format!("{G}/ups.0.w"),
                get_raw(&format!("{G}/ups.0.w"))?,
                1024,
                1024,
                &ups0_b,
                true,
                coop,
                &mut w16_slab,
                &mut params_slab,
            )?,
            pack_raw_conv(
                &format!("{G}/ups.1.w"),
                get_raw(&format!("{G}/ups.1.w"))?,
                512,
                512,
                &ups1_b,
                true,
                coop,
                &mut w16_slab,
                &mut params_slab,
            )?,
        ];
        let noise_convs = [
            pack_raw_conv(
                &format!("{G}/noise_convs.0.w"),
                get_raw(&format!("{G}/noise_convs.0.w"))?,
                22,
                22,
                w.a(&format!("{G}/noise_convs.0.b")),
                false,
                coop,
                &mut w16_slab,
                &mut params_slab,
            )?,
            pack_raw_conv(
                &format!("{G}/noise_convs.1.w"),
                get_raw(&format!("{G}/noise_convs.1.w"))?,
                22,
                22,
                w.a(&format!("{G}/noise_convs.1.b")),
                false,
                coop,
                &mut w16_slab,
                &mut params_slab,
            )?,
        ];
        let mut pack_block = |name: &str, c: usize| -> Result<BlockDesc> {
            let adain1 = [
                push_adain(
                    format!("{G}/{name}/adain1.0/fc"),
                    c,
                    c,
                    false,
                    Some(w.a(&format!("decoder.generator.{name}.alpha1.0"))),
                    &mut params_slab,
                ),
                push_adain(
                    format!("{G}/{name}/adain1.1/fc"),
                    c,
                    c,
                    false,
                    Some(w.a(&format!("decoder.generator.{name}.alpha1.1"))),
                    &mut params_slab,
                ),
                push_adain(
                    format!("{G}/{name}/adain1.2/fc"),
                    c,
                    c,
                    false,
                    Some(w.a(&format!("decoder.generator.{name}.alpha1.2"))),
                    &mut params_slab,
                ),
            ];
            let adain2 = [
                push_adain(
                    format!("{G}/{name}/adain2.0/fc"),
                    c,
                    c,
                    false,
                    Some(w.a(&format!("decoder.generator.{name}.alpha2.0"))),
                    &mut params_slab,
                ),
                push_adain(
                    format!("{G}/{name}/adain2.1/fc"),
                    c,
                    c,
                    false,
                    Some(w.a(&format!("decoder.generator.{name}.alpha2.1"))),
                    &mut params_slab,
                ),
                push_adain(
                    format!("{G}/{name}/adain2.2/fc"),
                    c,
                    c,
                    false,
                    Some(w.a(&format!("decoder.generator.{name}.alpha2.2"))),
                    &mut params_slab,
                ),
            ];
            let conv1 = [
                pack_raw_conv(
                    &format!("{G}/{name}/convs1.0.w"),
                    get_raw(&format!("{G}/{name}/convs1.0.w"))?,
                    c,
                    c,
                    get_bias(&format!("{G}/{name}/convs1.0.b")),
                    true,
                    coop,
                    &mut w16_slab,
                    &mut params_slab,
                )?,
                pack_raw_conv(
                    &format!("{G}/{name}/convs1.1.w"),
                    get_raw(&format!("{G}/{name}/convs1.1.w"))?,
                    c,
                    c,
                    get_bias(&format!("{G}/{name}/convs1.1.b")),
                    true,
                    coop,
                    &mut w16_slab,
                    &mut params_slab,
                )?,
                pack_raw_conv(
                    &format!("{G}/{name}/convs1.2.w"),
                    get_raw(&format!("{G}/{name}/convs1.2.w"))?,
                    c,
                    c,
                    get_bias(&format!("{G}/{name}/convs1.2.b")),
                    true,
                    coop,
                    &mut w16_slab,
                    &mut params_slab,
                )?,
            ];
            let conv2 = [
                pack_raw_conv(
                    &format!("{G}/{name}/convs2.0.w"),
                    get_raw(&format!("{G}/{name}/convs2.0.w"))?,
                    c,
                    c,
                    get_bias(&format!("{G}/{name}/convs2.0.b")),
                    true,
                    coop,
                    &mut w16_slab,
                    &mut params_slab,
                )?,
                pack_raw_conv(
                    &format!("{G}/{name}/convs2.1.w"),
                    get_raw(&format!("{G}/{name}/convs2.1.w"))?,
                    c,
                    c,
                    get_bias(&format!("{G}/{name}/convs2.1.b")),
                    true,
                    coop,
                    &mut w16_slab,
                    &mut params_slab,
                )?,
                pack_raw_conv(
                    &format!("{G}/{name}/convs2.2.w"),
                    get_raw(&format!("{G}/{name}/convs2.2.w"))?,
                    c,
                    c,
                    get_bias(&format!("{G}/{name}/convs2.2.b")),
                    true,
                    coop,
                    &mut w16_slab,
                    &mut params_slab,
                )?,
            ];
            Ok(BlockDesc {
                adain1,
                adain2,
                conv1,
                conv2,
            })
        };

        let noise_res = [
            pack_block("noise_res.0", 256)?,
            pack_block("noise_res.1", 128)?,
        ];
        let resblocks = [
            pack_block("resblocks.0", 256)?,
            pack_block("resblocks.1", 256)?,
            pack_block("resblocks.2", 256)?,
            pack_block("resblocks.3", 128)?,
            pack_block("resblocks.4", 128)?,
            pack_block("resblocks.5", 128)?,
        ];
        let conv_post = pack_raw_conv(
            &format!("{G}/conv_post.w"),
            get_raw(&format!("{G}/conv_post.w"))?,
            128,
            128,
            w.a(&format!("{G}/conv_post.b")),
            false,
            coop,
            &mut w16_slab,
            &mut params_slab,
        )?;

        let w16_bytes = (w16_slab.len() * 2).max(64) as u64;
        let params_bytes = (params_slab.len() * 4).max(64) as u64;
        let max_range = ctx.max_storage_buffer_range();
        ensure!(
            w16_bytes <= max_range && params_bytes <= max_range,
            "Kokoro GPU 权重缓冲区超出显卡单缓冲区上限"
        );

        let w16_buf = ctx.alloc_device_buffer(
            w16_bytes,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        )?;
        let params_buf = ctx.alloc_device_buffer(
            params_bytes,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        )?;
        let dummy_buf = ctx.alloc_device_buffer(
            64,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        )?;

        if !w16_slab.is_empty() {
            let bytes = (w16_slab.len() * 2) as u64;
            let mut stg = ctx.alloc_host_staging_buffer(bytes, VK_BUFFER_USAGE_TRANSFER_SRC_BIT)?;
            write_u16_le(stg.mapped_slice_mut(), &w16_slab);
            ctx.begin_slot(0)?;
            ctx.copy_buffer_slot(0, &stg, 0, &w16_buf, 0, bytes);
            ctx.submit_and_wait_slot(0)?;
        }
        {
            let bytes = (params_slab.len() * 4) as u64;
            let mut stg = ctx.alloc_host_staging_buffer(bytes, VK_BUFFER_USAGE_TRANSFER_SRC_BIT)?;
            write_f32_le(stg.mapped_slice_mut(), &params_slab);
            ctx.begin_slot(0)?;
            ctx.copy_buffer_slot(0, &stg, 0, &params_buf, 0, bytes);
            ctx.submit_and_wait_slot(0)?;
        }

        let adain_host_scratch = Vec::with_capacity(adain_total_floats);
        Ok(Self {
            ctx,
            coop,
            pipes,
            w16_buf,
            params_buf,
            dummy_buf,
            m_source_off,
            dft_fwd_off,
            dft_bwd_off,
            albert,
            decode,
            ups,
            noise_convs,
            noise_res,
            resblocks,
            conv_post,
            adain_names,
            adain_total_floats,
            dyn_bufs: None,
            adain_host_scratch,
        })
    }

    pub(super) fn kernel_name(&self) -> &'static str {
        if self.coop {
            "vk-coop-f16"
        } else {
            "vk-tiled-f32"
        }
    }

    pub(super) fn precision_name(&self) -> &'static str {
        if self.coop {
            "W8-F32+gpu-FP16"
        } else {
            "W8-F32+gpu-FP32"
        }
    }

    pub(super) fn device_name(&self) -> &str {
        self.ctx.device_name()
    }

    fn ensure_bufs(
        &mut self,
        need_slot: usize,
        need_src: usize,
        need_out: usize,
        need_stage_bytes: u64,
    ) -> Result<(u32, u32)> {
        let cur = self.dyn_bufs.as_ref().map(|b| {
            (
                b.cap_slot_elems as usize,
                b.cap_src_elems as usize,
                b.cap_out_elems as usize,
                b.cap_stage_bytes,
            )
        });
        let (cap_slot, cap_src, cap_out, cap_stage) = if let Some((cs, csrc, co, cst)) = cur {
            if cs >= need_slot && csrc >= need_src && co >= need_out && cst >= need_stage_bytes {
                return Ok((cs as u32, csrc as u32));
            }
            (
                need_slot.max(cs).next_multiple_of(256),
                need_src.max(csrc).next_multiple_of(256),
                need_out.max(co).next_multiple_of(256),
                need_stage_bytes.max(cst).next_multiple_of(4096),
            )
        } else {
            (
                need_slot.max(256 * 1024).next_multiple_of(256),
                need_src.max(64 * 1024).next_multiple_of(256),
                need_out.max(64 * 1024).next_multiple_of(256),
                need_stage_bytes.max(256 * 1024).next_multiple_of(4096),
            )
        };
        // 8+1 full activation slots + small auxiliary arrays (f0, n, r, steps_int, steps_frac, stats)
        let aux_elems = 32 * 1024usize;
        let act32_elems = 9 * cap_slot + 2 * cap_src + aux_elems;
        let act32_bytes = (act32_elems * 4) as u64;
        // Two FP16 slots for decode (`exp_f16` + `skip_f16` / `x_f16`)
        let act16_bytes = if self.coop {
            (2 * cap_slot * 2).max(64) as u64
        } else {
            64
        };
        let adain_bytes = (self.adain_total_floats * 4).max(64) as u64;
        let out_bytes = (cap_out * 4).max(64) as u64;

        let max_range = self.ctx.max_storage_buffer_range();
        ensure!(
            act32_bytes <= max_range && act16_bytes <= max_range && out_bytes <= max_range,
            "单句语音过长，超出显卡单缓冲区上限"
        );

        let stage_host = self
            .ctx
            .alloc_host_staging_buffer(cap_stage, VK_BUFFER_USAGE_TRANSFER_SRC_BIT)?;
        let adain_dev = self.ctx.alloc_device_buffer(
            adain_bytes,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        )?;
        let act_f32_dev = self.ctx.alloc_device_buffer(
            act32_bytes,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT
                | VK_BUFFER_USAGE_TRANSFER_DST_BIT
                | VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
        )?;
        let act_f16_dev = self.ctx.alloc_device_buffer(
            act16_bytes,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        )?;
        let out_f32_dev = self.ctx.alloc_device_buffer(
            out_bytes,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
        )?;
        let readback_host = self
            .ctx
            .alloc_host_readback_buffer(out_bytes, VK_BUFFER_USAGE_TRANSFER_DST_BIT)?;

        self.ctx.update_bindings_slot(
            0,
            [
                &self.w16_buf,
                &self.params_buf,
                &adain_dev,
                &act_f32_dev,
                &act_f16_dev,
                &self.dummy_buf,
                &out_f32_dev,
            ],
        );

        self.dyn_bufs = Some(DynamicBufs {
            cap_slot_elems: cap_slot as u32,
            cap_src_elems: cap_src as u32,
            cap_out_elems: cap_out as u32,
            cap_stage_bytes: cap_stage,
            stage_host,
            adain_dev,
            act_f32_dev,
            act_f16_dev,
            out_f32_dev,
            readback_host,
        });
        Ok((cap_slot as u32, cap_src as u32))
    }

    #[allow(clippy::too_many_arguments)]
    fn rec_conv(
        ctx: &VkContext,
        pipes: &VocoderPipelines,
        desc: &ConvDesc,
        t_in: usize,
        t_out: usize,
        d: usize,
        s: usize,
        pad: usize,
        x_off: u32,
        out_off: u32,
        res_off: Option<u32>,
        post_scale: f32,
    ) {
        let ps = post_scale.to_bits();
        if desc.is_coop && s == 1 && t_in == t_out {
            let pipe = if res_off.is_some() {
                pipes.conv_coop_res.as_ref().unwrap()
            } else {
                pipes.conv_coop.as_ref().unwrap()
            };
            let push = [
                t_out as u32,
                desc.c_in as u32,
                desc.c_out as u32,
                desc.k as u32,
                d as u32,
                pad as u32,
                x_off,
                desc.w16_off_v4,
                desc.scale_off,
                desc.bias_off,
                out_off,
                res_off.unwrap_or(0),
                ps,
            ];
            ctx.dispatch_slot(
                0,
                pipe,
                &push,
                (desc.c_out / 64) as u32,
                t_out.div_ceil(64) as u32,
                1,
            );
        } else {
            let pipe = if res_off.is_some() {
                &pipes.conv_f32_res
            } else {
                &pipes.conv_f32
            };
            let push = [
                t_in as u32,
                t_out as u32,
                desc.c_in as u32,
                desc.c_out as u32,
                desc.k as u32,
                d as u32,
                s as u32,
                pad as u32,
                x_off,
                desc.w32_off,
                desc.scale_off,
                desc.bias_off,
                out_off,
                res_off.unwrap_or(0),
                ps,
            ];
            ctx.dispatch_slot(
                0,
                pipe,
                &push,
                desc.c_out.div_ceil(64) as u32,
                t_out.div_ceil(64) as u32,
                1,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rec_adain_snake(
        ctx: &VkContext,
        pipes: &VocoderPipelines,
        coop: bool,
        desc: &AdainDesc,
        t: usize,
        x_off: u32,
        stat_off: u32,
        dst_off: u32,
    ) {
        let stats_push = [
            t as u32,
            desc.c_real as u32,
            x_off,
            desc.fc_off,
            stat_off,
            desc.c_pad as u32,
        ];
        ctx.dispatch_slot(0, &pipes.adain_stats, &stats_push, desc.c_real as u32, 1, 1);
        ctx.compute_barrier_slot(0);

        let snake_push = [
            t as u32,
            desc.c_real as u32,
            x_off,
            stat_off,
            desc.alpha_off,
            desc.recip_off,
            dst_off,
        ];
        if coop {
            let items = (t * desc.c_real) / 4;
            ctx.dispatch_slot(
                0,
                pipes.adain_snake_f16.as_ref().unwrap(),
                &snake_push,
                items.div_ceil(256) as u32,
                1,
                1,
            );
        } else {
            let items = t * desc.c_real;
            ctx.dispatch_slot(
                0,
                pipes.adain_snake_f32.as_ref().unwrap(),
                &snake_push,
                items.div_ceil(256) as u32,
                1,
                1,
            );
        }
        ctx.compute_barrier_slot(0);
    }

    #[allow(clippy::too_many_arguments)]
    fn rec_adain_leaky(
        ctx: &VkContext,
        pipes: &VocoderPipelines,
        coop: bool,
        desc: &AdainDesc,
        t: usize,
        x_off: u32,
        stat_off: u32,
        dst_off: u32,
        out_f16: bool,
    ) {
        let stats_push = [
            t as u32,
            desc.c_real as u32,
            x_off,
            desc.fc_off,
            stat_off,
            desc.c_pad as u32,
        ];
        ctx.dispatch_slot(0, &pipes.adain_stats, &stats_push, desc.c_real as u32, 1, 1);
        ctx.compute_barrier_slot(0);

        let push = [
            t as u32,
            desc.c_real as u32,
            desc.c_pad as u32,
            x_off,
            stat_off,
            dst_off,
            0.2f32.to_bits(),
        ];
        if coop && out_f16 {
            let items = (t * desc.c_pad) / 4;
            ctx.dispatch_slot(
                0,
                pipes.adain_leaky_f16.as_ref().unwrap(),
                &push,
                items.div_ceil(256) as u32,
                1,
                1,
            );
        } else {
            let items = t * desc.c_pad;
            ctx.dispatch_slot(
                0,
                pipes.adain_leaky_f32.as_ref().unwrap(),
                &push,
                items.div_ceil(256) as u32,
                1,
                1,
            );
        }
        ctx.compute_barrier_slot(0);
    }

    /// Runs a residual AdaIN+Snake+Conv1d block. Final output always resides in `out_off`.
    #[allow(clippy::too_many_arguments)]
    fn rec_block(
        ctx: &VkContext,
        pipes: &VocoderPipelines,
        coop: bool,
        blk: &BlockDesc,
        t: usize,
        in_off: u32,
        out_off: u32,
        alt_off: u32,
        tmp_off: u32,
        act_off: u32,
        stat_off: u32,
    ) {
        let pairs = [(in_off, out_off), (out_off, alt_off), (alt_off, out_off)];
        for (j, (&dil, &(cur_off, dst_off))) in DILATIONS.iter().zip(&pairs).enumerate() {
            let c1 = &blk.conv1[j];
            let c2 = &blk.conv2[j];
            Self::rec_adain_snake(
                ctx,
                pipes,
                coop,
                &blk.adain1[j],
                t,
                cur_off,
                stat_off,
                act_off,
            );
            Self::rec_conv(
                ctx,
                pipes,
                c1,
                t,
                t,
                dil,
                1,
                (c1.k / 2) * dil,
                act_off,
                tmp_off,
                None,
                1.0,
            );
            ctx.compute_barrier_slot(0);

            Self::rec_adain_snake(
                ctx,
                pipes,
                coop,
                &blk.adain2[j],
                t,
                tmp_off,
                stat_off,
                act_off,
            );
            Self::rec_conv(
                ctx,
                pipes,
                c2,
                t,
                t,
                1,
                1,
                c2.k / 2,
                act_off,
                dst_off,
                Some(cur_off),
                1.0,
            );
            ctx.compute_barrier_slot(0);
        }
    }

    /// Execute the 12-layer ALBERT + `bert_encoder` on GPU in one command submission.
    pub(super) fn run_albert(&mut self, w: &Weights, ids: &[usize]) -> Result<Mat> {
        let t_tok = ids.len();
        ensure!(t_tok >= 1, "ALBERT 输入序列为空");
        // Embedding lookup + LayerNorm on CPU (128-wide, < 0.05 ms)
        let word = w.a("bert.embeddings.word_embeddings.weight");
        let pos = w.a("bert.embeddings.position_embeddings.weight");
        let tok = w.a("bert.embeddings.token_type_embeddings.weight");
        let ln_w = w.a("bert.embeddings.LayerNorm.weight");
        let ln_b = w.a("bert.embeddings.LayerNorm.bias");
        let mut emb = vec![0.0f32; t_tok * 128];
        for (t, row) in emb.as_chunks_mut::<128>().0.iter_mut().enumerate() {
            let id = ids[t];
            let mut sum = 0.0f32;
            for i in 0..128 {
                let v = word[id * 128 + i] + pos[t * 128 + i] + tok[i];
                row[i] = v;
                sum += v;
            }
            let mu = sum / 128.0;
            let var = row.iter().map(|v| (v - mu) * (v - mu)).sum::<f32>() / 128.0;
            let inv = 1.0 / (var + 1e-12).sqrt();
            for i in 0..128 {
                row[i] = (row[i] - mu) * inv * ln_w[i] + ln_b[i];
            }
        }
        let emb_bytes = (emb.len() * 4) as u64;
        let emb_f16_bytes = if self.coop { (emb.len() * 2) as u64 } else { 0 };
        let need_slot = (t_tok * 2304).next_multiple_of(256);
        let need_out = (t_tok * 512).next_multiple_of(256);
        let (slot_elems, _) =
            self.ensure_bufs(need_slot, 1024, need_out, emb_bytes + emb_f16_bytes)?;

        let slot_x = 0u32;
        let slot_b = slot_elems;
        let slot_qkv = 2 * slot_elems;
        let slot_ctx = 3 * slot_elems;
        let slot_ff = 4 * slot_elems;
        let slot_act = 5 * slot_elems;
        let act_f16_v4 = 0u32;

        let bufs = self.dyn_bufs.as_mut().unwrap();
        if self.coop {
            let mut emb16 = vec![0u16; emb.len()];
            convert_f32_to_f16_batch(&emb, &mut emb16);
            write_u16_le(
                &mut bufs.stage_host.mapped_slice_mut()[..emb_f16_bytes as usize],
                &emb16,
            );
        } else {
            write_f32_le(
                &mut bufs.stage_host.mapped_slice_mut()[..emb_bytes as usize],
                &emb,
            );
        }

        let ctx = &self.ctx;
        let pipes = &self.pipes;
        let coop = self.coop;
        let albert = &self.albert;
        ctx.begin_slot(0)?;
        ctx.bind_descriptors_slot(0);
        if coop {
            ctx.copy_buffer_slot(0, &bufs.stage_host, 0, &bufs.act_f16_dev, 0, emb_f16_bytes);
        } else {
            ctx.copy_buffer_slot(
                0,
                &bufs.stage_host,
                0,
                &bufs.act_f32_dev,
                u64::from(slot_act) * 4,
                emb_bytes,
            );
        }
        ctx.transfer_to_compute_barrier_slot(0);

        // embedding_hidden_mapping_in: [T, 128] -> [T, 768] in slot_x
        Self::rec_conv(
            ctx,
            pipes,
            &albert.emb_map,
            t_tok,
            t_tok,
            1,
            1,
            0,
            if coop { act_f16_v4 } else { slot_act },
            slot_x,
            None,
            1.0,
        );
        ctx.compute_barrier_slot(0);
        // Copy initial x into Act_f16 if coop (via layernorm? No, embedding_hidden_mapping_in is NOT followed by LN!
        // Run identity? Use `gelu`? No — use `elementwise` mode 0? No, we need f16 conversion!
        // Simplest: run `adain_leaky`? No, we can emit `copy_f32_to_f16` OR run `emb_map` with FP32! Wait:
        // `albert_attn` expects `x` in `f16` only when `coop`. Adding a 3-line helper or running `cat4_pad(T, 768,0,0,0,768)`
        // converts ANY `[T, 768]` f32 buffer to `Act_f16` in ONE dispatch! GENIUS!)
        if coop {
            let push = [
                t_tok as u32,
                768,
                0,
                0,
                0,
                768,
                slot_x,
                0,
                0,
                0,
                slot_act, // scratch copy
                act_f16_v4,
            ];
            let items = (t_tok * 768) / 4;
            ctx.dispatch_slot(
                0,
                pipes.cat4_pad_f16.as_ref().unwrap(),
                &push,
                items.div_ceil(256) as u32,
                1,
                1,
            );
            ctx.compute_barrier_slot(0);
        }

        let x_cur = slot_x;
        let x_alt = slot_b;
        for _ in 0..12 {
            // QKV: [T, 768] -> [T, 2304]
            Self::rec_conv(
                ctx,
                pipes,
                &albert.qkv,
                t_tok,
                t_tok,
                1,
                1,
                0,
                if coop { act_f16_v4 } else { x_cur },
                slot_qkv,
                None,
                1.0,
            );
            ctx.compute_barrier_slot(0);

            // Multi-head attention -> slot_ctx (+ Act_f16 if coop)
            let attn_push = [t_tok as u32, slot_qkv, slot_ctx, act_f16_v4];
            if coop {
                ctx.dispatch_slot(
                    0,
                    pipes.albert_attn_f16.as_ref().unwrap(),
                    &attn_push,
                    12,
                    t_tok as u32,
                    1,
                );
            } else {
                ctx.dispatch_slot(
                    0,
                    pipes.albert_attn_f32.as_ref().unwrap(),
                    &attn_push,
                    12,
                    t_tok as u32,
                    1,
                );
            }
            ctx.compute_barrier_slot(0);

            // dense + residual -> x_alt
            Self::rec_conv(
                ctx,
                pipes,
                &albert.attn_dense,
                t_tok,
                t_tok,
                1,
                1,
                0,
                if coop { act_f16_v4 } else { slot_ctx },
                x_alt,
                Some(x_cur),
                1.0,
            );
            ctx.compute_barrier_slot(0);

            // Attention LayerNorm in-place on x_alt (+ Act_f16 if coop)
            let ln1_push = [
                t_tok as u32,
                768,
                x_alt,
                albert.attn_ln_g,
                albert.attn_ln_b,
                act_f16_v4,
                1e-12f32.to_bits(),
            ];
            if coop {
                ctx.dispatch_slot(
                    0,
                    pipes.layernorm_f16.as_ref().unwrap(),
                    &ln1_push,
                    t_tok as u32,
                    1,
                    1,
                );
            } else {
                ctx.dispatch_slot(
                    0,
                    pipes.layernorm_f32.as_ref().unwrap(),
                    &ln1_push,
                    t_tok as u32,
                    1,
                    1,
                );
            }
            ctx.compute_barrier_slot(0);

            // FFN: [T, 768] -> [T, 2048]
            Self::rec_conv(
                ctx,
                pipes,
                &albert.ffn,
                t_tok,
                t_tok,
                1,
                1,
                0,
                if coop { act_f16_v4 } else { x_alt },
                slot_ff,
                None,
                1.0,
            );
            ctx.compute_barrier_slot(0);

            // GELU tanh -> Act_f16 (if coop) or slot_ctx (if f32)
            let ff_len = (t_tok * 2048) as u32;
            if coop {
                ctx.dispatch_slot(
                    0,
                    pipes.gelu_f16.as_ref().unwrap(),
                    &[ff_len, slot_ff, act_f16_v4],
                    (ff_len / 4).div_ceil(256),
                    1,
                    1,
                );
            } else {
                ctx.dispatch_slot(
                    0,
                    pipes.gelu_f32.as_ref().unwrap(),
                    &[ff_len, slot_ff, slot_ctx],
                    ff_len.div_ceil(256),
                    1,
                    1,
                );
            }
            ctx.compute_barrier_slot(0);

            // FFN out + residual -> x_cur
            Self::rec_conv(
                ctx,
                pipes,
                &albert.ffn_out,
                t_tok,
                t_tok,
                1,
                1,
                0,
                if coop { act_f16_v4 } else { slot_ctx },
                x_cur,
                Some(x_alt),
                1.0,
            );
            ctx.compute_barrier_slot(0);

            // Full LayerNorm in-place on x_cur (+ Act_f16 if coop)
            let ln2_push = [
                t_tok as u32,
                768,
                x_cur,
                albert.ffn_ln_g,
                albert.ffn_ln_b,
                act_f16_v4,
                1e-12f32.to_bits(),
            ];
            if coop {
                ctx.dispatch_slot(
                    0,
                    pipes.layernorm_f16.as_ref().unwrap(),
                    &ln2_push,
                    t_tok as u32,
                    1,
                    1,
                );
            } else {
                ctx.dispatch_slot(
                    0,
                    pipes.layernorm_f32.as_ref().unwrap(),
                    &ln2_push,
                    t_tok as u32,
                    1,
                    1,
                );
            }
            ctx.compute_barrier_slot(0);
        }

        // bert_encoder: [T, 768] -> [T, 512] in slot_ctx
        Self::rec_conv(
            ctx,
            pipes,
            &albert.bert_enc,
            t_tok,
            t_tok,
            1,
            1,
            0,
            if coop { act_f16_v4 } else { x_cur },
            slot_ctx,
            None,
            1.0,
        );
        let out_bytes = (t_tok * 512 * 4) as u64;
        ctx.transfer_read_barrier_slot(0);
        ctx.copy_buffer_slot(
            0,
            &bufs.act_f32_dev,
            u64::from(slot_ctx) * 4,
            &bufs.readback_host,
            0,
            out_bytes,
        );
        ctx.submit_and_wait_slot(0)?;

        let v: Vec<f32> = bufs.readback_host.mapped_slice()[..out_bytes as usize]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        Ok(Mat { v, c: 512 })
    }

    /// Execute `decode() -> zero-copy crop -> harmonics+STFT -> vocoder -> istft()`
    /// inside a **single `vkQueueSubmit`**, reading back only the final 24 kHz waveform.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn decode_and_generate(
        &mut self,
        w: &Weights,
        asr: &Mat,
        h: &Mat,
        prosody: &Mat,
        style: &Mat,
        lead: usize,
        tail: usize,
    ) -> Result<Vec<f32>> {
        let t_e = asr.t();
        let t_full = t_e * 2;
        let t_crop = t_full - lead * 2 - tail * 2;
        let t_0 = t_crop * 10;
        let t_1 = t_crop * 60 + 1;
        let audio_len = (t_1 - 1) * 5;
        ensure!(
            asr.c == 512 && h.c == 512 && h.t() == t_e && t_crop >= 1,
            "Kokoro 全链路 GPU 输入维度异常"
        );

        // Precompute all AdaIN/Norm fc projections on CPU (< 0.5 ms total).
        self.adain_host_scratch.clear();
        for (path, c_real, is_prosody) in &self.adain_names {
            let cond = if *is_prosody { prosody } else { style };
            let affine = w.linear(path, cond);
            ensure!(affine.v.len() == 2 * *c_real, "AdaIN 投影维度异常: {path}");
            self.adain_host_scratch.extend_from_slice(&affine.v);
        }

        let need_slot = ((t_crop + 1) * 2560)
            .max((t_0 + 1) * 768)
            .max(t_1 * 128)
            .max(t_full * 1120)
            .max(t_crop * 300)
            .max(t_1 * 20)
            .max(16 * 1024)
            .next_multiple_of(256);
        let need_src = (t_1 * 22).max(1024);
        let adain_bytes = (self.adain_host_scratch.len() * 4) as u64;
        let asr_bytes = (asr.v.len() * 4) as u64;
        let h_bytes = (h.v.len() * 4) as u64;
        let need_stage = adain_bytes + asr_bytes + h_bytes;
        let (slot_elems, cap_src_elems) =
            self.ensure_bufs(need_slot, need_src, audio_len, need_stage)?;

        let slot_x = 0u32;
        let slot_up = slot_elems;
        let slot_a = 2 * slot_elems;
        let slot_b = 3 * slot_elems;
        let slot_tmp = 4 * slot_elems;
        let slot_sum = 5 * slot_elems;
        let slot_act = 6 * slot_elems;
        let slot_asr = 7 * slot_elems;
        let slot_proj = 8 * slot_elems;
        let slot_src = 9 * slot_elems;
        let slot_spec = slot_src + cap_src_elems;
        let aux_base = slot_spec + cap_src_elems;
        let slot_f0_full = aux_base; // max 4096
        let slot_n_full = slot_f0_full + 4096; // max 4096
        let slot_f_conv = slot_n_full + 4096; // max 2048
        let slot_n_conv = slot_f_conv + 2048; // max 2048
        let slot_steps_int = slot_n_conv + 2048; // max 4096
        let slot_steps_frac = slot_steps_int + 4096; // max 4096
        let stat_off = slot_steps_frac + 4096; // max 2240 (2 * 1120)
        let skip_f16_v4 = slot_elems / 4; // second half of Act_f16 (in vec4<f16> units)

        let bufs = self.dyn_bufs.as_mut().unwrap();
        {
            let m = bufs.stage_host.mapped_slice_mut();
            write_f32_le(&mut m[..adain_bytes as usize], &self.adain_host_scratch);
            let asr_off_b = adain_bytes as usize;
            write_f32_le(&mut m[asr_off_b..asr_off_b + asr_bytes as usize], &asr.v);
            let h_off_b = asr_off_b + asr_bytes as usize;
            write_f32_le(&mut m[h_off_b..h_off_b + h_bytes as usize], &h.v);
        }

        let ctx = &self.ctx;
        let pipes = &self.pipes;
        let coop = self.coop;
        let dec = &self.decode;

        // Local helper for a decode residual block that guarantees output lands in `out_off`
        // without aliasing `skip_f32_off`.
        let run_res = |blk: &ResBlockDesc,
                       t_in: usize,
                       x_off: u32,
                       x_f16: u32,
                       out_off: u32,
                       tmp_off: u32,
                       act_off: u32,
                       skip_f32: u32,
                       skip_f16: u32|
         -> usize {
            let t_out = if blk.up { t_in * 2 } else { t_in };
            let c1_f16 = coop && blk.conv1.is_coop;
            let c2_f16 = coop && blk.conv2.is_coop;

            let (c1_x, res_in, proj_in) = if blk.up {
                Self::rec_adain_leaky(
                    ctx, pipes, false, &blk.norm1, t_in, x_off, stat_off, act_off, false,
                );
                let exp_dst = if c1_f16 { 0 } else { tmp_off };
                let want_s16 = if coop && blk.conv1x1.is_some() {
                    skip_f16
                } else {
                    u32::MAX
                };
                let pu_push = [
                    t_in as u32,
                    blk.norm1.c_real as u32,
                    blk.norm1.c_pad as u32,
                    act_off,
                    x_off,
                    blk.pool_filt_off,
                    blk.pool_bias_off,
                    exp_dst,
                    skip_f32,
                    want_s16,
                ];
                if c1_f16 {
                    let items = (t_out * blk.norm1.c_pad) / 4;
                    ctx.dispatch_slot(
                        0,
                        pipes.pool_up2x_f16.as_ref().unwrap(),
                        &pu_push,
                        items.div_ceil(256) as u32,
                        1,
                        1,
                    );
                } else {
                    let items = t_out * blk.norm1.c_pad;
                    ctx.dispatch_slot(
                        0,
                        pipes.pool_up2x_f32.as_ref().unwrap(),
                        &pu_push,
                        items.div_ceil(256) as u32,
                        1,
                        1,
                    );
                }
                ctx.compute_barrier_slot(0);
                (exp_dst, skip_f32, if coop { skip_f16 } else { skip_f32 })
            } else {
                let c1_x = if c1_f16 { 0 } else { act_off };
                Self::rec_adain_leaky(
                    ctx, pipes, coop, &blk.norm1, t_in, x_off, stat_off, c1_x, c1_f16,
                );
                (c1_x, x_off, if coop { x_f16 } else { x_off })
            };

            let conv1_out = if blk.up && !c1_f16 { act_off } else { tmp_off };
            Self::rec_conv(
                ctx, pipes, &blk.conv1, t_out, t_out, 1, 1, 1, c1_x, conv1_out, None, 1.0,
            );
            // Project residual into dedicated `slot_proj` so neither `coop` nor `f32` aliases `proj_in` or `out_off`.
            let res_for_c2 = if let Some(c1x1) = &blk.conv1x1 {
                Self::rec_conv(
                    ctx, pipes, c1x1, t_out, t_out, 1, 1, 0, proj_in, slot_proj, None, 1.0,
                );
                slot_proj
            } else {
                res_in
            };
            ctx.compute_barrier_slot(0);

            let c2_x = if c2_f16 {
                0
            } else if conv1_out == act_off {
                tmp_off
            } else {
                act_off
            };
            Self::rec_adain_leaky(
                ctx, pipes, coop, &blk.norm2, t_out, conv1_out, stat_off, c2_x, c2_f16,
            );
            // Output directly into `out_off` (guaranteed != `res_for_c2`).
            Self::rec_conv(
                ctx,
                pipes,
                &blk.conv2,
                t_out,
                t_out,
                1,
                1,
                1,
                c2_x,
                out_off,
                Some(res_for_c2),
                FRAC_1_SQRT_2,
            );
            ctx.compute_barrier_slot(0);
            t_out
        };

        ctx.begin_slot(0)?;
        ctx.bind_descriptors_slot(0);

        // Upload AdaIN fc vectors, `asr`, and `h`.
        ctx.copy_buffer_slot(0, &bufs.stage_host, 0, &bufs.adain_dev, 0, adain_bytes);
        ctx.copy_buffer_slot(
            0,
            &bufs.stage_host,
            adain_bytes,
            &bufs.act_f32_dev,
            u64::from(slot_asr) * 4,
            asr_bytes,
        );
        ctx.copy_buffer_slot(
            0,
            &bufs.stage_host,
            adain_bytes + asr_bytes,
            &bufs.act_f32_dev,
            u64::from(slot_x) * 4,
            h_bytes,
        );
        ctx.transfer_to_compute_barrier_slot(0);

        // === Stage A: F0 & N predictors ===
        // F0: h(slot_x) -> F0.0(slot_a) -> F0.1(slot_b) -> F0.2(slot_a) -> F0_proj(slot_f0_full) -> F0_conv(slot_f_conv)
        run_res(
            &dec.f0[0],
            t_e,
            slot_x,
            0,
            slot_a,
            slot_tmp,
            slot_act,
            slot_sum,
            skip_f16_v4,
        );
        run_res(
            &dec.f0[1],
            t_e,
            slot_a,
            0,
            slot_b,
            slot_tmp,
            slot_act,
            slot_sum,
            skip_f16_v4,
        );
        run_res(
            &dec.f0[2],
            t_full,
            slot_b,
            0,
            slot_a,
            slot_tmp,
            slot_act,
            slot_sum,
            skip_f16_v4,
        );
        Self::rec_conv(
            ctx,
            pipes,
            &dec.f0_proj,
            t_full,
            t_full,
            1,
            1,
            0,
            slot_a,
            slot_f0_full,
            None,
            1.0,
        );
        ctx.compute_barrier_slot(0);
        Self::rec_conv(
            ctx,
            pipes,
            &dec.f0_conv,
            t_full,
            t_e,
            1,
            2,
            1,
            slot_f0_full,
            slot_f_conv,
            None,
            1.0,
        );
        ctx.compute_barrier_slot(0);

        // N: h(slot_x) -> N.0(slot_a) -> N.1(slot_b) -> N.2(slot_a) -> N_proj(slot_n_full) -> N_conv(slot_n_conv)
        run_res(
            &dec.n[0],
            t_e,
            slot_x,
            0,
            slot_a,
            slot_tmp,
            slot_act,
            slot_sum,
            skip_f16_v4,
        );
        run_res(
            &dec.n[1],
            t_e,
            slot_a,
            0,
            slot_b,
            slot_tmp,
            slot_act,
            slot_sum,
            skip_f16_v4,
        );
        run_res(
            &dec.n[2],
            t_full,
            slot_b,
            0,
            slot_a,
            slot_tmp,
            slot_act,
            slot_sum,
            skip_f16_v4,
        );
        Self::rec_conv(
            ctx,
            pipes,
            &dec.n_proj,
            t_full,
            t_full,
            1,
            1,
            0,
            slot_a,
            slot_n_full,
            None,
            1.0,
        );
        ctx.compute_barrier_slot(0);
        Self::rec_conv(
            ctx,
            pipes,
            &dec.n_conv,
            t_full,
            t_e,
            1,
            2,
            1,
            slot_n_full,
            slot_n_conv,
            None,
            1.0,
        );
        ctx.compute_barrier_slot(0);

        // asr_res: slot_asr [T_e, 512] -> slot_up [T_e, 64]
        if coop {
            let push = [t_e as u32, 512, 0, 0, 0, 512, slot_asr, 0, 0, 0, slot_a, 0];
            let items = (t_e * 512) / 4;
            ctx.dispatch_slot(
                0,
                pipes.cat4_pad_f16.as_ref().unwrap(),
                &push,
                items.div_ceil(256) as u32,
                1,
                1,
            );
            ctx.compute_barrier_slot(0);
        }
        Self::rec_conv(
            ctx,
            pipes,
            &dec.asr_res,
            t_e,
            t_e,
            1,
            1,
            0,
            if coop { 0 } else { slot_asr },
            slot_up,
            None,
            1.0,
        );
        ctx.compute_barrier_slot(0);

        // === Stage B: encode + decode.0..3 ===
        // encode: cat(asr[512], f[1], n[1]) -> 544 in slot_a (+ f16@skip_f16_v4) -> slot_x [T_e, 1024]
        let enc_cat = [
            t_e as u32,
            512,
            1,
            1,
            0,
            544,
            slot_asr,
            slot_f_conv,
            slot_n_conv,
            0,
            slot_a,
            if coop { skip_f16_v4 } else { u32::MAX },
        ];
        if coop {
            let items = (t_e * 544) / 4;
            ctx.dispatch_slot(
                0,
                pipes.cat4_pad_f16.as_ref().unwrap(),
                &enc_cat,
                items.div_ceil(256) as u32,
                1,
                1,
            );
        } else {
            let items = t_e * 544;
            ctx.dispatch_slot(
                0,
                pipes.cat4_pad_f32.as_ref().unwrap(),
                &enc_cat,
                items.div_ceil(256) as u32,
                1,
                1,
            );
        }
        ctx.compute_barrier_slot(0);
        run_res(
            &dec.encode,
            t_e,
            slot_a,
            skip_f16_v4,
            slot_x,
            slot_tmp,
            slot_act,
            slot_sum,
            skip_f16_v4,
        );

        // decode.0..3: cat(x[1024], r[64], f[1], n[1]) -> 1120 in slot_a -> slot_x (or slot_b for ping-pong)
        for (i, blk) in dec.decode.iter().enumerate() {
            let cat_push = [
                t_e as u32,
                1024,
                64,
                1,
                1,
                1120,
                slot_x,
                slot_up,
                slot_f_conv,
                slot_n_conv,
                slot_a,
                if coop && i < 3 { skip_f16_v4 } else { u32::MAX },
            ];
            if coop {
                let items = (t_e * 1120) / 4;
                ctx.dispatch_slot(
                    0,
                    pipes.cat4_pad_f16.as_ref().unwrap(),
                    &cat_push,
                    items.div_ceil(256) as u32,
                    1,
                    1,
                );
            } else {
                let items = t_e * 1120;
                ctx.dispatch_slot(
                    0,
                    pipes.cat4_pad_f32.as_ref().unwrap(),
                    &cat_push,
                    items.div_ceil(256) as u32,
                    1,
                    1,
                );
            }
            ctx.compute_barrier_slot(0);
            run_res(
                blk,
                t_e,
                slot_a,
                skip_f16_v4,
                slot_x,
                slot_tmp,
                slot_act,
                slot_sum,
                skip_f16_v4,
            );
        }

        // === Stage C: Zero-copy crop + harmonics + forward STFT ===
        let x_crop_off = slot_x + (lead * 2 * 512) as u32;
        let f0_crop_off = slot_f0_full + (lead * 2) as u32;
        let wave_off = slot_a; // length t_crop * 300 <= slot_elems
        ctx.dispatch_slot(
            0,
            &pipes.harm_steps,
            &[t_crop as u32, f0_crop_off, slot_steps_int, slot_steps_frac],
            1,
            1,
            1,
        );
        ctx.compute_barrier_slot(0);
        ctx.dispatch_slot(
            0,
            &pipes.harm_synth,
            &[
                t_crop as u32,
                f0_crop_off,
                slot_steps_int,
                slot_steps_frac,
                self.m_source_off,
                wave_off,
            ],
            t_crop.div_ceil(64) as u32,
            1,
            1,
        );
        ctx.compute_barrier_slot(0);
        ctx.dispatch_slot(
            0,
            &pipes.stft_fwd,
            &[
                (t_crop * 300) as u32,
                t_1 as u32,
                wave_off,
                self.dft_fwd_off,
                slot_src,
            ],
            t_1.div_ceil(256) as u32,
            1,
            1,
        );
        ctx.compute_barrier_slot(0);

        // === Stage D: Two-stage iSTFTNet vocoder ===
        let act_off = if coop { 0 } else { slot_act };
        let stages = [
            (
                t_crop, t_0, 512usize, 256usize, 10usize, 6usize, 0usize, x_crop_off,
            ),
            (t_0, t_1, 256, 128, 6, 1, 1, slot_x),
        ];
        for (t_in, t_out, c_in, c_out, stride, ns, level, cur_x_off) in stages {
            let lp_push = [
                t_in as u32,
                c_in as u32,
                cur_x_off,
                act_off,
                0.1f32.to_bits(),
            ];
            if coop {
                let items = ((t_in + 1) * (2 * c_in)) / 4;
                ctx.dispatch_slot(
                    0,
                    pipes.leaky_pairs_f16.as_ref().unwrap(),
                    &lp_push,
                    items.div_ceil(256) as u32,
                    1,
                    1,
                );
            } else {
                let items = (t_in + 1) * (2 * c_in);
                ctx.dispatch_slot(
                    0,
                    pipes.leaky_pairs_f32.as_ref().unwrap(),
                    &lp_push,
                    items.div_ceil(256) as u32,
                    1,
                    1,
                );
            }
            ctx.compute_barrier_slot(0);

            Self::rec_conv(
                ctx,
                pipes,
                &self.ups[level],
                t_in + 1,
                t_in + 1,
                1,
                1,
                0,
                act_off,
                slot_a,
                None,
                1.0,
            );
            ctx.transfer_read_barrier_slot(0);
            let first = c_out * (stride / 2);
            let extra = usize::from(level == 1);
            let copy_elems = t_in * stride * c_out;
            ctx.copy_buffer_slot(
                0,
                &bufs.act_f32_dev,
                u64::from(slot_a + first as u32) * 4,
                &bufs.act_f32_dev,
                u64::from(slot_up + (extra * c_out) as u32) * 4,
                (copy_elems * 4) as u64,
            );
            if level == 1 {
                ctx.copy_buffer_slot(
                    0,
                    &bufs.act_f32_dev,
                    u64::from(slot_a + (first + c_out) as u32) * 4,
                    &bufs.act_f32_dev,
                    u64::from(slot_up) * 4,
                    (c_out * 4) as u64,
                );
            }
            ctx.transfer_to_compute_barrier_slot(0);

            let nc = &self.noise_convs[level];
            let n_pad = if ns == 1 { 0 } else { 3 };
            Self::rec_conv(
                ctx, pipes, nc, t_1, t_out, 1, ns, n_pad, slot_src, slot_a, None, 1.0,
            );
            ctx.compute_barrier_slot(0);
            Self::rec_block(
                ctx,
                pipes,
                coop,
                &self.noise_res[level],
                t_out,
                slot_a,
                slot_b,
                slot_x,
                slot_tmp,
                act_off,
                stat_off,
            );

            let len_out = (t_out * c_out) as u32;
            ctx.dispatch_slot(
                0,
                &pipes.elementwise,
                &[1, len_out, slot_up, slot_b, slot_up, 0],
                len_out.div_ceil(256),
                1,
                1,
            );
            ctx.compute_barrier_slot(0);

            let r0 = &self.resblocks[level * 3];
            let r1 = &self.resblocks[level * 3 + 1];
            let r2 = &self.resblocks[level * 3 + 2];
            Self::rec_block(
                ctx, pipes, coop, r0, t_out, slot_up, slot_sum, slot_b, slot_tmp, act_off, stat_off,
            );
            Self::rec_block(
                ctx, pipes, coop, r1, t_out, slot_up, slot_a, slot_b, slot_tmp, act_off, stat_off,
            );
            ctx.dispatch_slot(
                0,
                &pipes.elementwise,
                &[1, len_out, slot_sum, slot_a, slot_sum, 0],
                len_out.div_ceil(256),
                1,
                1,
            );
            ctx.compute_barrier_slot(0);
            Self::rec_block(
                ctx, pipes, coop, r2, t_out, slot_up, slot_a, slot_b, slot_tmp, act_off, stat_off,
            );
            ctx.dispatch_slot(
                0,
                &pipes.elementwise,
                &[
                    2,
                    len_out,
                    slot_sum,
                    slot_a,
                    slot_x,
                    (1.0f32 / 3.0).to_bits(),
                ],
                len_out.div_ceil(256),
                1,
                1,
            );
            ctx.compute_barrier_slot(0);
        }

        // === Stage E: leaky(0.01) -> conv_post -> GPU istft -> readback final PCM ===
        let final_len = (t_1 * 128) as u32;
        ctx.dispatch_slot(
            0,
            &pipes.elementwise,
            &[0, final_len, slot_x, 0, slot_a, 0.01f32.to_bits()],
            final_len.div_ceil(256),
            1,
            1,
        );
        ctx.compute_barrier_slot(0);
        Self::rec_conv(
            ctx,
            pipes,
            &self.conv_post,
            t_1,
            t_1,
            1,
            1,
            3,
            slot_a,
            slot_spec,
            None,
            1.0,
        );
        ctx.compute_barrier_slot(0);
        let frames_off = slot_a;
        ctx.dispatch_slot(
            0,
            &pipes.istft_frames,
            &[t_1 as u32, slot_spec, self.dft_bwd_off, frames_off],
            t_1.div_ceil(256) as u32,
            1,
            1,
        );
        ctx.compute_barrier_slot(0);
        ctx.dispatch_slot(
            0,
            &pipes.istft_ola,
            &[t_1 as u32, audio_len as u32, frames_off, 0],
            audio_len.div_ceil(256) as u32,
            1,
            1,
        );
        let audio_bytes = (audio_len * 4) as u64;
        ctx.transfer_read_barrier_slot(0);
        ctx.copy_buffer_slot(0, &bufs.out_f32_dev, 0, &bufs.readback_host, 0, audio_bytes);
        ctx.submit_and_wait_slot(0)?;

        Ok(bufs.readback_host.mapped_slice()[..audio_bytes as usize]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reorder_tap_major_matches_reference() {
        let c_out = 2;
        let k = 3;
        let c_in = 4;
        let data: Vec<f32> = (0..(c_out * k * c_in)).map(|i| i as f32).collect();
        let tap = reorder_tap_major_f32_pad(&data, c_out, k, c_in, c_in);
        for j in 0..k {
            for r in 0..c_out {
                for c in 0..c_in {
                    assert_eq!(
                        tap[(j * c_out + r) * c_in + c],
                        data[(r * k + j) * c_in + c]
                    );
                }
            }
        }
        let codes: Vec<i8> = (0..(c_out * k * c_in)).map(|i| i as i8).collect();
        let tap_i8 = reorder_tap_major_i8_pad(&codes, c_out, k, c_in, c_in);
        for j in 0..k {
            for r in 0..c_out {
                for c in 0..c_in {
                    assert_eq!(
                        tap_i8[(j * c_out + r) * c_in + c],
                        codes[(r * k + j) * c_in + c]
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "requires Vulkan GPU and TEXTFLOW_TEST_VULKAN=1"]
    fn vulkan_vocoder_kernels_match_cpu_reference() -> Result<()> {
        if std::env::var_os("TEXTFLOW_TEST_VULKAN").as_deref() != Some(std::ffi::OsStr::new("1")) {
            return Ok(());
        }
        let ctx = VkContext::create()?;
        let coop = ctx.coop_mat();
        let _pipes = VocoderPipelines::compile(&ctx, coop)?;
        let Some(model_path) = std::env::var_os("TEXTFLOW_KOKORO_TEST_TFK") else {
            return Ok(());
        };
        let bytes = std::fs::read(model_path)?;
        let w_cpu = Weights::read(&bytes)?;
        let (w_gpu, raw) = Weights::read_with_gpu(&bytes, true)?;
        let mut gpu = GpuVocoder::new(ctx, &w_gpu, raw)?;
        let cos = |a: &[f32], b: &[f32]| -> (f64, f32) {
            let (mut dot, mut na, mut nb, mut max_e) = (0.0f64, 0.0f64, 0.0f64, 0.0f32);
            for (&x, &y) in a.iter().zip(b) {
                dot += f64::from(x) * f64::from(y);
                na += f64::from(x) * f64::from(x);
                nb += f64::from(y) * f64::from(y);
                max_e = max_e.max((x - y).abs());
            }
            (dot / (na.sqrt() * nb.sqrt()).max(1e-30), max_e)
        };
        let rms = |x: &[f32]| {
            (x.iter().map(|v| f64::from(*v) * f64::from(*v)).sum::<f64>() / x.len().max(1) as f64)
                .sqrt()
        };

        let ids_short: Vec<usize> = vec![0, 43, 50, 61, 47, 56, 62, 16, 43, 50, 61, 47, 56, 62, 0];
        let ids_long: Vec<usize> = (0..150)
            .map(|i| if i == 0 || i == 149 { 0 } else { 1 + (i % 60) })
            .collect();
        for ids in [&ids_short, &ids_long] {
            let cpu_l = super::super::encoder::language(&w_cpu, ids);
            let gpu_l = gpu.run_albert(&w_gpu, ids)?;
            assert_eq!(cpu_l.v.len(), gpu_l.v.len());
            let (l_cos, l_max) = cos(&cpu_l.v, &gpu_l.v);
            assert!(
                l_cos >= 0.9999,
                "ALBERT t={} coop={coop} cos={l_cos:.6} max_err={l_max:.6}",
                ids.len()
            );
        }

        let t_e = 16usize;
        let phon = Mat {
            v: (0..t_e * 512)
                .map(|i| ((i % 97) as f32 - 48.0) * 0.01)
                .collect(),
            c: 512,
        };
        let h = Mat {
            v: (0..t_e * 512)
                .map(|i| ((i % 89) as f32 - 44.0) * 0.01)
                .collect(),
            c: 512,
        };
        let style = Mat {
            v: (0..128).map(|i| ((i % 31) as f32 - 15.0) * 0.01).collect(),
            c: 128,
        };
        let prosody = Mat {
            v: (0..128).map(|i| ((i % 29) as f32 - 14.0) * 0.01).collect(),
            c: 128,
        };
        let (cx, cf0) = super::super::decoder::decode(&w_cpu, &phon, &h, &prosody, &style);
        let cpu_wav = super::super::decoder::generate(&w_cpu, cx, &cf0, &style);
        let gpu_wav = gpu.decode_and_generate(&w_gpu, &phon, &h, &prosody, &style, 0, 0)?;
        assert_eq!(cpu_wav.len(), gpu_wav.len());
        assert!(gpu_wav.iter().all(|v| v.is_finite()));
        let ratio = rms(&gpu_wav) / rms(&cpu_wav).max(1e-12);
        assert!(
            (0.75..=1.35).contains(&ratio),
            "decode_and_generate coop={coop} rms ratio={ratio:.4}"
        );
        Ok(())
    }
}
