//! GPU-resident Kokoro iSTFTNet vocoder powered by pure-Rust SPIR-V Vulkan compute.
//!
//! Uses `VK_KHR_cooperative_matrix` 16×16×16 FP16×FP16+FP32→FP32 when available
//! (`vk-coop-f16`), with an automatic Vulkan 1.1 FP32 tiled fallback (`vk-tiled-f32`).
//! Every utterance executes inside one command buffer submission with zero intermediate
//! host-device roundtrips.

use super::{
    decoder, gpu_spirv as spv,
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
use std::collections::HashMap;

const G: &str = "decoder/generator";
const DILATIONS: [usize; 3] = [1, 3, 5];

/// Metadata of a single packed convolution weight in device memory.
#[derive(Clone, Copy)]
struct ConvDesc {
    c_in: usize,
    c_out: usize,
    k: usize,
    /// Offset in `W_f16` (in `vec4<f16>` units) when `is_coop == true`.
    w16_off_v4: u32,
    /// Offset in `Params_f32` (in `f32` units) when `is_coop == false`.
    w32_off: u32,
    scale_off: u32,
    bias_off: u32,
    is_coop: bool,
}

#[derive(Clone, Copy)]
struct AdainDesc {
    c: usize,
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

struct VocoderPipelines {
    leaky_pairs_f16: Option<Pipeline>,
    leaky_pairs_f32: Option<Pipeline>,
    adain_stats: Pipeline,
    adain_snake_f16: Option<Pipeline>,
    adain_snake_f32: Option<Pipeline>,
    conv_coop: Option<Pipeline>,
    conv_coop_res: Option<Pipeline>,
    conv_f32: Pipeline,
    conv_f32_res: Pipeline,
    conv_f32_out: Pipeline,
    elementwise: Pipeline,
}

impl VocoderPipelines {
    fn compile(ctx: &VkContext, coop: bool) -> Result<Self> {
        let mut spirvs: Vec<(Vec<u32>, Option<u32>)> = Vec::with_capacity(9);
        let mut push = |code: Vec<u32>, req: Option<u32>| -> usize {
            let idx = spirvs.len();
            spirvs.push((code, req));
            idx
        };

        let (i_lp16, i_lp32, i_as16, i_as32, i_cc, i_ccr) = if coop {
            (
                Some(push(spv::emit_leaky_pairs(true), None)),
                None,
                Some(push(spv::emit_adain_snake(true), None)),
                None,
                Some(push(spv::emit_conv1d_coop_f16(false), Some(32))),
                Some(push(spv::emit_conv1d_coop_f16(true), Some(32))),
            )
        } else {
            (
                None,
                Some(push(spv::emit_leaky_pairs(false), None)),
                None,
                Some(push(spv::emit_adain_snake(false), None)),
                None,
                None,
            )
        };
        let i_stats = push(spv::emit_adain_stats(), None);
        let i_cf32 = push(spv::emit_conv1d_f32_tiled(false, false), None);
        let i_cf32r = push(spv::emit_conv1d_f32_tiled(true, false), None);
        let i_cf32o = push(spv::emit_conv1d_f32_tiled(false, true), None);
        let i_ew = push(spv::emit_elementwise(), None);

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
            conv_coop: i_cc.map(&mut take),
            conv_coop_res: i_ccr.map(&mut take),
            conv_f32: take(i_cf32),
            conv_f32_res: take(i_cf32r),
            conv_f32_out: take(i_cf32o),
            elementwise: take(i_ew),
        })
    }
}

/// Reorder `[C_out, K * C_in]` row-major tensor into tap-major `[K, C_out, C_in]`.
fn reorder_tap_major_i8(codes: &[i8], c_out: usize, k: usize, c_in: usize) -> Vec<i8> {
    let mut out = vec![0i8; k * c_out * c_in];
    let stride_in = k * c_in;
    for r in 0..c_out {
        let src_row = &codes[r * stride_in..(r + 1) * stride_in];
        for j in 0..k {
            let src = &src_row[j * c_in..(j + 1) * c_in];
            let dst_off = (j * c_out + r) * c_in;
            out[dst_off..dst_off + c_in].copy_from_slice(src);
        }
    }
    out
}

fn reorder_tap_major_f32(data: &[f32], c_out: usize, k: usize, c_in: usize) -> Vec<f32> {
    let mut out = vec![0f32; k * c_out * c_in];
    let stride_in = k * c_in;
    for r in 0..c_out {
        let src_row = &data[r * stride_in..(r + 1) * stride_in];
        for j in 0..k {
            let src = &src_row[j * c_in..(j + 1) * c_in];
            let dst_off = (j * c_out + r) * c_in;
            out[dst_off..dst_off + c_in].copy_from_slice(src);
        }
    }
    out
}

struct DynamicBufs {
    cap_t_f0: usize,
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

    // Topology descriptors
    ups: [ConvDesc; 2],
    noise_convs: [ConvDesc; 2],
    noise_res: [BlockDesc; 2],
    resblocks: [BlockDesc; 6],
    conv_post: ConvDesc,
    adain_names: Vec<(String, usize)>,
    adain_total_floats: usize,

    // Reusable per-utterance host + device scratch
    dyn_bufs: Option<DynamicBufs>,
    adain_host_scratch: Vec<f32>,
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
        let mut adain_names: Vec<(String, usize)> = Vec::with_capacity(48);
        let mut adain_total_floats = 0usize;

        let mut pack_conv =
            |key: &str, c_in: usize, bias: &[f32], allow_coop: bool| -> Result<ConvDesc> {
                let raw = raw_convs
                    .get(key)
                    .with_context(|| format!("缺少声码器权重 {key}"))?;
                let c_out = raw.rows;
                ensure!(
                    raw.cols.is_multiple_of(c_in),
                    "声码器权重维度不匹配: {key} ({}x{}, c_in={c_in})",
                    raw.rows,
                    raw.cols
                );
                let k = raw.cols / c_in;
                ensure!(
                    bias.len() == c_out,
                    "声码器偏置维度不匹配: {key} (bias={}, c_out={c_out})",
                    bias.len()
                );
                let use_coop =
                    coop && allow_coop && c_out.is_multiple_of(64) && c_in.is_multiple_of(32);

                let scale_off = params_slab.len() as u32;
                params_slab.extend_from_slice(&raw.scales);
                let bias_off = params_slab.len() as u32;
                params_slab.extend_from_slice(bias);

                if use_coop {
                    ensure!(
                        w16_slab.len().is_multiple_of(4),
                        "FP16 权重偏移未按 vec4 对齐"
                    );
                    let w16_off_v4 = (w16_slab.len() / 4) as u32;
                    let base = w16_slab.len();
                    let count = k * c_out * c_in;
                    w16_slab.resize(base + count, 0);
                    if let Some(codes) = &raw.codes {
                        let tap = reorder_tap_major_i8(codes, c_out, k, c_in);
                        convert_i8_to_f16_batch(&tap, &mut w16_slab[base..base + count]);
                    } else if let Some(data) = &raw.f32_data {
                        let tap = reorder_tap_major_f32(data, c_out, k, c_in);
                        convert_f32_to_f16_batch(&tap, &mut w16_slab[base..base + count]);
                    }
                    Ok(ConvDesc {
                        c_in,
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
                        // Scales already folded into dequantized weights; store unit scales.
                        for s in &mut params_slab[scale_off as usize..scale_off as usize + c_out] {
                            *s = 1.0;
                        }
                        params_slab.extend(reorder_tap_major_f32(&deq, c_out, k, c_in));
                    } else if let Some(data) = &raw.f32_data {
                        params_slab.extend(reorder_tap_major_f32(data, c_out, k, c_in));
                    }
                    Ok(ConvDesc {
                        c_in,
                        c_out,
                        k,
                        w16_off_v4: 0,
                        w32_off,
                        scale_off,
                        bias_off,
                        is_coop: false,
                    })
                }
            };

        let ups0_b = w.a(&format!("{G}/ups.0.b")).repeat(10);
        let ups1_b = w.a(&format!("{G}/ups.1.b")).repeat(6);
        let ups = [
            pack_conv(&format!("{G}/ups.0.w"), 1024, &ups0_b, true)?,
            pack_conv(&format!("{G}/ups.1.w"), 512, &ups1_b, true)?,
        ];
        let noise_convs = [
            pack_conv(
                &format!("{G}/noise_convs.0.w"),
                22,
                w.a(&format!("{G}/noise_convs.0.b")),
                false,
            )?,
            pack_conv(
                &format!("{G}/noise_convs.1.w"),
                22,
                w.a(&format!("{G}/noise_convs.1.b")),
                false,
            )?,
        ];

        let mut pack_adain = |params_slab: &mut Vec<f32>,
                              name: &str,
                              layer: usize,
                              j: usize,
                              c: usize|
         -> AdainDesc {
            let fc_path = format!("{G}/{name}/adain{layer}.{j}/fc");
            let fc_off = adain_total_floats as u32;
            adain_total_floats += 2 * c;
            adain_names.push((fc_path, c));

            let alpha_key = format!("decoder.generator.{name}.alpha{layer}.{j}");
            let alpha = w.a(&alpha_key);
            let alpha_off = params_slab.len() as u32;
            params_slab.extend_from_slice(&alpha[..c]);
            let recip_off = params_slab.len() as u32;
            params_slab.extend(alpha[..c].iter().map(|&a| 1.0 / a));

            AdainDesc {
                c,
                fc_off,
                alpha_off,
                recip_off,
            }
        };

        let mut pack_block = |name: &str, c: usize| -> Result<BlockDesc> {
            let conv1 = [
                pack_conv(
                    &format!("{G}/{name}/convs1.0.w"),
                    c,
                    w.get_a(&format!("{G}/{name}/convs1.0.b")).unwrap_or(&[]),
                    true,
                )?,
                pack_conv(
                    &format!("{G}/{name}/convs1.1.w"),
                    c,
                    w.get_a(&format!("{G}/{name}/convs1.1.b")).unwrap_or(&[]),
                    true,
                )?,
                pack_conv(
                    &format!("{G}/{name}/convs1.2.w"),
                    c,
                    w.get_a(&format!("{G}/{name}/convs1.2.b")).unwrap_or(&[]),
                    true,
                )?,
            ];
            let conv2 = [
                pack_conv(
                    &format!("{G}/{name}/convs2.0.w"),
                    c,
                    w.get_a(&format!("{G}/{name}/convs2.0.b")).unwrap_or(&[]),
                    true,
                )?,
                pack_conv(
                    &format!("{G}/{name}/convs2.1.w"),
                    c,
                    w.get_a(&format!("{G}/{name}/convs2.1.b")).unwrap_or(&[]),
                    true,
                )?,
                pack_conv(
                    &format!("{G}/{name}/convs2.2.w"),
                    c,
                    w.get_a(&format!("{G}/{name}/convs2.2.b")).unwrap_or(&[]),
                    true,
                )?,
            ];
            Ok(BlockDesc {
                adain1: [
                    AdainDesc {
                        c,
                        fc_off: 0,
                        alpha_off: 0,
                        recip_off: 0,
                    },
                    AdainDesc {
                        c,
                        fc_off: 0,
                        alpha_off: 0,
                        recip_off: 0,
                    },
                    AdainDesc {
                        c,
                        fc_off: 0,
                        alpha_off: 0,
                        recip_off: 0,
                    },
                ],
                adain2: [
                    AdainDesc {
                        c,
                        fc_off: 0,
                        alpha_off: 0,
                        recip_off: 0,
                    },
                    AdainDesc {
                        c,
                        fc_off: 0,
                        alpha_off: 0,
                        recip_off: 0,
                    },
                    AdainDesc {
                        c,
                        fc_off: 0,
                        alpha_off: 0,
                        recip_off: 0,
                    },
                ],
                conv1,
                conv2,
            })
        };

        let mut noise_res = [
            pack_block("noise_res.0", 256)?,
            pack_block("noise_res.1", 128)?,
        ];
        let mut resblocks = [
            pack_block("resblocks.0", 256)?,
            pack_block("resblocks.1", 256)?,
            pack_block("resblocks.2", 256)?,
            pack_block("resblocks.3", 128)?,
            pack_block("resblocks.4", 128)?,
            pack_block("resblocks.5", 128)?,
        ];
        drop(pack_block);
        let conv_post = pack_conv(
            &format!("{G}/conv_post.w"),
            128,
            w.a(&format!("{G}/conv_post.b")),
            false,
        )?;
        drop(pack_conv);
        for (i, blk) in noise_res.iter_mut().enumerate() {
            let name = format!("noise_res.{i}");
            let c = blk.adain1[0].c;
            for j in 0..3 {
                blk.adain1[j] = pack_adain(&mut params_slab, &name, 1, j, c);
                blk.adain2[j] = pack_adain(&mut params_slab, &name, 2, j, c);
            }
        }
        for (i, blk) in resblocks.iter_mut().enumerate() {
            let name = format!("resblocks.{i}");
            let c = blk.adain1[0].c;
            for j in 0..3 {
                blk.adain1[j] = pack_adain(&mut params_slab, &name, 1, j, c);
                blk.adain2[j] = pack_adain(&mut params_slab, &name, 2, j, c);
            }
        }

        let w16_bytes = (w16_slab.len() * 2).max(64) as u64;
        let params_bytes = (params_slab.len() * 4).max(64) as u64;
        let max_range = ctx.max_storage_buffer_range();
        ensure!(
            w16_bytes <= max_range && params_bytes <= max_range,
            "Kokoro 权重缓冲区超出显卡单缓冲区上限"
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
            "W8-F32+vocoder-FP16"
        } else {
            "W8-F32+vocoder-FP32"
        }
    }

    pub(super) fn device_name(&self) -> &str {
        self.ctx.device_name()
    }

    fn ensure_bufs(&mut self, t_f0: usize) -> Result<usize> {
        let cap_t_f0 = if let Some(b) = &self.dyn_bufs {
            if b.cap_t_f0 >= t_f0 {
                return Ok(b.cap_t_f0);
            }
            t_f0.max(b.cap_t_f0 * 2).next_multiple_of(64)
        } else {
            t_f0.max(256).next_multiple_of(64)
        };
        let t_0 = cap_t_f0 * 10;
        let t_1 = cap_t_f0 * 60 + 1;
        let slot_elems = ((cap_t_f0 + 1) * 2560)
            .max((t_0 + 1) * 768)
            .max(t_1 * 128)
            .next_multiple_of(256);
        let src_elems = t_1 * 22;
        let act32_elems = 7 * slot_elems + src_elems + 512;
        let act32_bytes = (act32_elems * 4) as u64;
        let act16_bytes = if self.coop {
            (slot_elems * 2).max(64) as u64
        } else {
            64
        };
        let adain_bytes = (self.adain_total_floats * 4).max(64) as u64;
        let stage_bytes = ((self.adain_total_floats + cap_t_f0 * 512 + src_elems) * 4) as u64;
        let out_bytes = (src_elems * 4).max(64) as u64;

        let max_range = self.ctx.max_storage_buffer_range();
        ensure!(
            act32_bytes <= max_range && act16_bytes <= max_range && out_bytes <= max_range,
            "单句语音过长，超出显卡单缓冲区上限"
        );

        let stage_host = self
            .ctx
            .alloc_host_staging_buffer(stage_bytes, VK_BUFFER_USAGE_TRANSFER_SRC_BIT)?;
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
            cap_t_f0,
            stage_host,
            adain_dev,
            act_f32_dev,
            act_f16_dev,
            out_f32_dev,
            readback_host,
        });
        Ok(cap_t_f0)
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
        write_out_buf: bool,
    ) {
        if desc.is_coop && s == 1 && t_in == t_out && !write_out_buf {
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
            let pipe = if write_out_buf {
                &pipes.conv_f32_out
            } else if res_off.is_some() {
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
        let stats_push = [t as u32, desc.c as u32, x_off, desc.fc_off, stat_off];
        ctx.dispatch_slot(0, &pipes.adain_stats, &stats_push, desc.c as u32, 1, 1);
        ctx.compute_barrier_slot(0);

        let snake_push = [
            t as u32,
            desc.c as u32,
            x_off,
            stat_off,
            desc.alpha_off,
            desc.recip_off,
            dst_off,
        ];
        if coop {
            let items = (t * desc.c) / 4;
            ctx.dispatch_slot(
                0,
                pipes.adain_snake_f16.as_ref().unwrap(),
                &snake_push,
                items.div_ceil(256) as u32,
                1,
                1,
            );
        } else {
            let items = t * desc.c;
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
        // j=0: res=in_off  -> dst=out_off
        // j=1: res=out_off -> dst=alt_off
        // j=2: res=alt_off -> dst=out_off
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
                false,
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
                false,
            );
            ctx.compute_barrier_slot(0);
        }
    }

    pub(super) fn generate(&mut self, w: &Weights, x: &Mat, f0: &Mat, s: &Mat) -> Result<Vec<f32>> {
        let source = decoder::harmonics(w, f0);
        let t_f0 = x.t();
        let t_0 = t_f0 * 10;
        let t_1 = source.t();
        ensure!(
            x.c == 512 && source.c == 22 && t_1 == t_f0 * 60 + 1,
            "Kokoro GPU 声码器输入维度异常"
        );

        // Precompute all 48 tiny AdaIN fc(style) projections on CPU (< 0.3 ms total).
        self.adain_host_scratch.clear();
        for (path, c) in &self.adain_names {
            let affine = w.linear(path, s);
            ensure!(affine.v.len() == 2 * *c, "AdaIN 投影维度异常: {path}");
            self.adain_host_scratch.extend_from_slice(&affine.v);
        }

        let cap_t_f0 = self.ensure_bufs(t_f0)?;
        let cap_t_0 = cap_t_f0 * 10;
        let cap_t_1 = cap_t_f0 * 60 + 1;
        let slot_elems = ((cap_t_f0 + 1) * 2560)
            .max((cap_t_0 + 1) * 768)
            .max(cap_t_1 * 128)
            .next_multiple_of(256) as u32;
        let cap_src_elems = (cap_t_1 * 22) as u32;

        let slot_x = 0u32;
        let slot_up = slot_elems;
        let slot_a = 2 * slot_elems;
        let slot_b = 3 * slot_elems;
        let slot_tmp = 4 * slot_elems;
        let slot_sum = 5 * slot_elems;
        let slot_act_f32 = 6 * slot_elems;
        let slot_src = 7 * slot_elems;
        let stat_off = slot_src + cap_src_elems;
        let act_off = if self.coop { 0 } else { slot_act_f32 };

        let bufs = self.dyn_bufs.as_mut().unwrap();
        let adain_bytes = (self.adain_host_scratch.len() * 4) as u64;
        let x_bytes = (x.v.len() * 4) as u64;
        let src_bytes = (source.v.len() * 4) as u64;
        {
            let m = bufs.stage_host.mapped_slice_mut();
            write_f32_le(&mut m[..adain_bytes as usize], &self.adain_host_scratch);
            let x_start = adain_bytes as usize;
            write_f32_le(&mut m[x_start..x_start + x_bytes as usize], &x.v);
            let src_start = x_start + x_bytes as usize;
            write_f32_le(&mut m[src_start..src_start + src_bytes as usize], &source.v);
        }

        let ctx = &self.ctx;
        let pipes = &self.pipes;
        let coop = self.coop;
        ctx.begin_slot(0)?;
        ctx.bind_descriptors_slot(0);

        // Upload AdaIN fc vectors, initial x, and harmonic STFT source.
        ctx.copy_buffer_slot(0, &bufs.stage_host, 0, &bufs.adain_dev, 0, adain_bytes);
        ctx.copy_buffer_slot(
            0,
            &bufs.stage_host,
            adain_bytes,
            &bufs.act_f32_dev,
            u64::from(slot_x) * 4,
            x_bytes,
        );
        ctx.copy_buffer_slot(
            0,
            &bufs.stage_host,
            adain_bytes + x_bytes,
            &bufs.act_f32_dev,
            u64::from(slot_src) * 4,
            src_bytes,
        );
        ctx.transfer_to_compute_barrier_slot(0);

        let stages = [
            (t_f0, t_0, 512usize, 256usize, 10usize, 6usize, 0usize),
            (t_0, t_1, 256, 128, 6, 1, 1),
        ];
        for (t_in, t_out, c_in, c_out, stride, ns, level) in stages {
            // 1. leaky(0.1) + pairs[t_in + 1, 2 * c_in]
            let pairs_dst = act_off;
            let lp_push = [
                t_in as u32,
                c_in as u32,
                slot_x,
                pairs_dst,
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

            // 2. ups.{level} conv -> slot_a, then slice into slot_up
            Self::rec_conv(
                ctx,
                pipes,
                &self.ups[level],
                t_in + 1,
                t_in + 1,
                1,
                1,
                0,
                pairs_dst,
                slot_a,
                None,
                false,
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
                // Read directly from `slot_a` so both transfer copies are independent.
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

            // 3. noise_convs.{level} + noise_res.{level} -> slot_b
            let nc = &self.noise_convs[level];
            let n_pad = if ns == 1 { 0 } else { 3 };
            Self::rec_conv(
                ctx, pipes, nc, t_1, t_out, 1, ns, n_pad, slot_src, slot_a, None, false,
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

            // 4. x_in = up + noise (in-place in slot_up)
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

            // 5. Three parallel resblocks averaged into slot_x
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

        // Final leaky(0.01) -> conv_post -> Out_f32 -> readback_host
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
            0,
            None,
            true,
        );
        ctx.transfer_read_barrier_slot(0);
        ctx.copy_buffer_slot(0, &bufs.out_f32_dev, 0, &bufs.readback_host, 0, src_bytes);
        ctx.submit_and_wait_slot(0)?;

        let spec_v: Vec<f32> = bufs.readback_host.mapped_slice()[..src_bytes as usize]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        Ok(decoder::istft(w, Mat { v: spec_v, c: 22 }))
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
        let tap = reorder_tap_major_f32(&data, c_out, k, c_in);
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
        let tap_i8 = reorder_tap_major_i8(&codes, c_out, k, c_in);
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
        let pipes = VocoderPipelines::compile(&ctx, coop)?;
        let dummy = ctx.alloc_device_buffer(64, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT)?;
        let cap_elems = 128 * 256usize;
        let act32_dev = ctx.alloc_device_buffer(
            (cap_elems * 4 * 4) as u64,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT
                | VK_BUFFER_USAGE_TRANSFER_DST_BIT
                | VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
        )?;
        let act16_dev = ctx.alloc_device_buffer(
            (cap_elems * 2).max(64) as u64,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        )?;
        let adain_dev = ctx.alloc_device_buffer(
            (512 * 4) as u64,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        )?;
        let w16_dev = ctx.alloc_device_buffer(
            (64 * 64 * 3 * 2) as u64,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        )?;
        let params_dev = ctx.alloc_device_buffer(
            (64 * 64 * 12 * 4 + 4096) as u64,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        )?;
        let out_dev = ctx.alloc_device_buffer(
            (cap_elems * 4) as u64,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
        )?;
        let readback = ctx
            .alloc_host_readback_buffer((cap_elems * 4) as u64, VK_BUFFER_USAGE_TRANSFER_DST_BIT)?;
        ctx.update_bindings_slot(
            0,
            [
                &w16_dev,
                &params_dev,
                &adain_dev,
                &act32_dev,
                &act16_dev,
                &dummy,
                &out_dev,
            ],
        );

        let upload_f32 = |dst: &Buffer, data: &[f32]| -> Result<()> {
            let bytes = (data.len() * 4) as u64;
            let mut stg = ctx.alloc_host_staging_buffer(bytes, VK_BUFFER_USAGE_TRANSFER_SRC_BIT)?;
            write_f32_le(stg.mapped_slice_mut(), data);
            ctx.begin_slot(0)?;
            ctx.copy_buffer_slot(0, &stg, 0, dst, 0, bytes);
            ctx.submit_and_wait_slot(0)
        };

        // 1. AdaIN stats + Snake + Conv1d (coop FP16 if available, else tiled FP32)
        let t = 70usize;
        let c = 64usize;
        let k = 3usize;
        let d = 3usize;
        let pad = (k / 2) * d;
        let x: Vec<f32> = (0..t * c)
            .map(|i| (((i * 37) % 199) as f32 - 99.0) * 0.02)
            .collect();
        let fc_s: Vec<f32> = (0..c).map(|i| (i as f32 - 32.0) * 0.01).collect();
        let fc_b: Vec<f32> = (0..c).map(|i| (i as f32 - 16.0) * 0.005).collect();
        let alpha: Vec<f32> = (0..c).map(|i| 0.5 + (i as f32) * 0.02).collect();
        let recip: Vec<f32> = alpha.iter().map(|&a| 1.0 / a).collect();
        let w_codes: Vec<i8> = (0..c * k * c)
            .map(|i| (((i * 19 + 7) % 63) as i32 - 31) as i8)
            .collect();
        let w_scales: Vec<f32> = (0..c).map(|i| 0.005 + (i % 7) as f32 * 0.001).collect();
        let bias: Vec<f32> = (0..c).map(|i| (i as f32 - 30.0) * 0.002).collect();

        let mut mean = vec![0.0f32; c];
        let mut var = vec![0.0f32; c];
        for row in x.chunks_exact(c) {
            for i in 0..c {
                mean[i] += row[i];
            }
        }
        for m in &mut mean {
            *m /= t as f32;
        }
        for row in x.chunks_exact(c) {
            for i in 0..c {
                let df = row[i] - mean[i];
                var[i] += df * df;
            }
        }
        let eff_s: Vec<f32> = (0..c)
            .map(|i| (1.0 + fc_s[i]) / (var[i] / t as f32 + 1e-5).sqrt())
            .collect();
        let eff_b: Vec<f32> = (0..c).map(|i| fc_b[i] - mean[i] * eff_s[i]).collect();
        let mut snake_ref = vec![0.0f32; t * c];
        for ti in 0..t {
            for ci in 0..c {
                let v = x[ti * c + ci] * eff_s[ci] + eff_b[ci];
                let sn = (alpha[ci] * v).sin();
                snake_ref[ti * c + ci] = v + sn * sn * recip[ci];
            }
        }
        let mut conv_ref = vec![0.0f32; t * c];
        for ti in 0..t {
            for co in 0..c {
                let mut acc = 0.0f32;
                for j in 0..k {
                    let t_in = (ti + j * d) as isize - pad as isize;
                    if t_in >= 0 && (t_in as usize) < t {
                        for ci in 0..c {
                            acc += snake_ref[t_in as usize * c + ci]
                                * f32::from(w_codes[(co * k + j) * c + ci]);
                        }
                    }
                }
                conv_ref[ti * c + co] = acc * w_scales[co] + bias[co] + x[ti * c + co];
            }
        }

        let mut adain_vec = fc_s;
        adain_vec.extend_from_slice(&fc_b);
        upload_f32(&adain_dev, &adain_vec)?;
        upload_f32(&act32_dev, &x)?;

        let mut params = Vec::new();
        let scale_off = params.len() as u32;
        params.extend_from_slice(&w_scales);
        let bias_off = params.len() as u32;
        params.extend_from_slice(&bias);
        let alpha_off = params.len() as u32;
        params.extend_from_slice(&alpha);
        let recip_off = params.len() as u32;
        params.extend_from_slice(&recip);
        let w32_off = params.len() as u32;
        let tap_i8 = reorder_tap_major_i8(&w_codes, c, k, c);
        if !coop {
            params.extend(tap_i8.iter().map(|&v| f32::from(v)));
        }
        upload_f32(&params_dev, &params)?;

        if coop {
            let mut w16 = vec![0u16; tap_i8.len()];
            convert_i8_to_f16_batch(&tap_i8, &mut w16);
            let bytes = (w16.len() * 2) as u64;
            let mut stg = ctx.alloc_host_staging_buffer(bytes, VK_BUFFER_USAGE_TRANSFER_SRC_BIT)?;
            write_u16_le(stg.mapped_slice_mut(), &w16);
            ctx.begin_slot(0)?;
            ctx.copy_buffer_slot(0, &stg, 0, &w16_dev, 0, bytes);
            ctx.submit_and_wait_slot(0)?;
        }

        let desc = ConvDesc {
            c_in: c,
            c_out: c,
            k,
            w16_off_v4: 0,
            w32_off,
            scale_off,
            bias_off,
            is_coop: coop,
        };
        let adesc = AdainDesc {
            c,
            fc_off: 0,
            alpha_off,
            recip_off,
        };
        let stat_off = (cap_elems * 3) as u32;
        let tmp_off = cap_elems as u32;
        let out_off = (cap_elems * 2) as u32;
        ctx.begin_slot(0)?;
        ctx.bind_descriptors_slot(0);
        GpuVocoder::rec_adain_snake(
            &ctx,
            &pipes,
            coop,
            &adesc,
            t,
            0,
            stat_off,
            if coop { 0 } else { tmp_off },
        );
        GpuVocoder::rec_conv(
            &ctx,
            &pipes,
            &desc,
            t,
            t,
            d,
            1,
            pad,
            if coop { 0 } else { tmp_off },
            out_off,
            Some(0),
            false,
        );
        ctx.transfer_read_barrier_slot(0);
        ctx.copy_buffer_slot(
            0,
            &act32_dev,
            u64::from(out_off) * 4,
            &readback,
            0,
            (t * c * 4) as u64,
        );
        ctx.submit_and_wait_slot(0)?;

        let got: Vec<f32> = readback.mapped_slice()[..t * c * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let max_err = got
            .iter()
            .zip(&conv_ref)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        let tol = if coop { 5e-2 } else { 1e-3 };
        assert!(
            max_err < tol,
            "conv1d (coop={coop}) max_err={max_err} >= {tol}"
        );
        Ok(())
    }
}
