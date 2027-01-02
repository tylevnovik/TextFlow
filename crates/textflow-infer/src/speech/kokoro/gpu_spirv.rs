//! Pure-Rust SPIR-V 1.6 / 1.3 compute shader emitters for the Kokoro iSTFTNet vocoder.
//!
//! Zero external crates, zero unsafe code. Reuses the shared 7-binding descriptor
//! set (`set = 0`) and 64-byte push constant range from `specialized::gpu::vk`:
//! - binding 0: `W_f16`     (`vec4<f16>[]` CoopMat tap-major weights `[k, C_out, C_in]`)
//! - binding 1: `Params_f32`(`f32[]` scales, biases, alpha, recip_alpha, FP32 conv weights)
//! - binding 2: `AdaIN_f32` (`f32[]` per-utterance precomputed `fc(style)` vectors)
//! - binding 3: `Act_f32`   (`f32[]` ping-pong activation slab + effective AdaIN stats)
//! - binding 4: `Act_f16`   (`vec4<f16>[]` FP16 activation slab for CoopMat inputs)
//! - binding 5: `Dummy_u32` (`u32[]` unused 64B placeholder)
//! - binding 6: `Out_f32`   (`f32[]` `conv_post` spectrogram `[T_1, 22]` for host readback)

use crate::specialized::gpu::spirv::*;

/// Helper: conditionally load an `f32` from a storage buffer, returning `fallback` when `!cond`.
#[allow(clippy::too_many_arguments)]
fn cond_load_f32(
    s: &mut Spv,
    t_f32: u32,
    _t_bool: u32,
    t_pf32_sb: u32,
    buf: u32,
    c_0: u32,
    cond: u32,
    idx: u32,
    fallback: u32,
) -> (u32, u32) {
    let lbl_t = s.alloc();
    let lbl_f = s.alloc();
    let lbl_m = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_m, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[cond, lbl_t, lbl_f]);
    s.op_f(OP_LABEL, &[lbl_t]);
    let val = s.ld_sb(t_f32, t_pf32_sb, buf, c_0, idx);
    s.op_f(OP_BRANCH, &[lbl_m]);
    s.op_f(OP_LABEL, &[lbl_f]);
    s.op_f(OP_BRANCH, &[lbl_m]);
    s.op_f(OP_LABEL, &[lbl_m]);
    (s.res(OP_PHI, t_f32, &[val, lbl_t, fallback, lbl_f]), lbl_m)
}

/// Emit `leaky_pairs`: applies leaky ReLU to `x[T, C]` and packs adjacent frame pairs
/// into `pairs[T + 1, 2 * C]` where `pairs[t, 0..C] = x[t-1]` and `pairs[t, C..2C] = x[t]`.
///
/// Local size: `(256, 1, 1)`.
/// Push constants (5 × u32):
/// `[0]=T, [1]=C, [2]=src_off_f32, [3]=dst_off, [4]=slope_bits`.
/// When `out_f16 == true`, each thread writes 1 `vec4<f16>` to binding 4 (`dst_off` is in vec4s).
/// When `out_f16 == false`, each thread writes 1 `f32` to binding 3 (`dst_off` is in floats).
pub(super) fn emit_leaky_pairs(out_f16: bool) -> Vec<u32> {
    let mut s = Spv::new(if out_f16 { 0x0001_0600 } else { 0x0001_0300 });
    s.cap(CAP_SHADER);
    if out_f16 {
        s.cap(CAP_FLOAT16);
        s.cap(CAP_STORAGE_BUFFER_16BIT);
        s.cap(CAP_STORAGE_UNIFORM_16);
        s.ext("SPV_KHR_16bit_storage");
    }
    let glsl = s.import_glsl();
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);
    let (t_f16, t_vf16_4) = if out_f16 {
        let h = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[h, 16]);
        let v = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[v, h, 4]);
        (h, v)
    } else {
        (0, 0)
    };

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_4 = s.cu32(t_u32, 4);
    let c_f0 = s.cf32(t_f32, 0.0);

    let (v_act32, t_pf32_sb) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, t_pv4_sb) = if out_f16 {
        s.storage_buf(t_vf16_4, 8, 4)
    } else {
        (0, 0)
    };
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 5);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let v_gid = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_gid, SC_INPUT]);
    s.deco(v_gid, DEC_BUILTIN, &[BI_GLOBAL_INVOCATION_ID]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.push(v_gid);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(
        &mut s.exec_modes,
        OP_EXECUTION_MODE,
        &[fn_id, 17, 256, 1, 1],
    );

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_t = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_c = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_src_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_dst_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_slope_bits = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_slope = s.res(OP_BITCAST, t_f32, &[r_slope_bits]);

    let gid = s.ld(t_vu3, v_gid);
    let idx = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[gid, 0]);
    let t_out = s.iadd(t_u32, r_t, c_1);
    let two_c = s.shl(t_u32, r_c, c_1);
    let total_elems = s.imul(t_u32, t_out, two_c);
    let total_items = if out_f16 {
        s.shr(t_u32, total_elems, c_2)
    } else {
        total_elems
    };
    let in_bounds = s.ult(t_bool, idx, total_items);
    let lbl_body = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_end, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[in_bounds, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    if out_f16 {
        let base_elem = s.shl(t_u32, idx, c_2);
        let t_idx = s.udiv(t_u32, base_elem, two_c);
        let col0 = s.umod(t_u32, base_elem, two_c);
        let is_left = s.ult(t_bool, col0, r_c);
        let t_prev = s.isub(t_u32, t_idx, c_1);
        let src_t = s.res(OP_SELECT, t_u32, &[is_left, t_prev, t_idx]);
        let col_right = s.isub(t_u32, col0, r_c);
        let src_col0 = s.res(OP_SELECT, t_u32, &[is_left, col0, col_right]);
        let left_ok = s.bin(OP_UGREATER_THAN_EQUAL, t_bool, t_idx, c_1);
        let right_ok = s.ult(t_bool, t_idx, r_t);
        let valid = s.res(OP_SELECT, t_bool, &[is_left, left_ok, right_ok]);
        let src_row = s.imul(t_u32, src_t, r_c);
        let src_base0 = s.iadd(t_u32, r_src_off, src_row);
        let src_base = s.iadd(t_u32, src_base0, src_col0);

        let lbl_load = s.alloc();
        let lbl_zero = s.alloc();
        let lbl_store = s.alloc();
        let c_vf16_0 = s.alloc();
        Spv::emit(&mut s.types, OP_CONSTANT_NULL, &[t_vf16_4, c_vf16_0]);
        s.op_f(OP_SELECTION_MERGE, &[lbl_store, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[valid, lbl_load, lbl_zero]);

        s.op_f(OP_LABEL, &[lbl_load]);
        let mut hs = [0u32; 4];
        for k in 0..4u32 {
            let si = if k == 0 {
                src_base
            } else {
                let kc = s.cu32(t_u32, k);
                s.iadd(t_u32, src_base, kc)
            };
            let v = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, si);
            let vs = s.fmul(t_f32, v, r_slope);
            let lv = s.ext_f(glsl, t_f32, GLSL_FMAX, &[v, vs]);
            hs[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, lv);
        }
        let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
        s.op_f(OP_BRANCH, &[lbl_store]);

        s.op_f(OP_LABEL, &[lbl_zero]);
        s.op_f(OP_BRANCH, &[lbl_store]);

        s.op_f(OP_LABEL, &[lbl_store]);
        let out_v = s.res(OP_PHI, t_vf16_4, &[hv, lbl_load, c_vf16_0, lbl_zero]);
        let di = s.iadd(t_u32, r_dst_off, idx);
        s.st_sb(t_pv4_sb, v_act16, c_0, di, out_v);
    } else {
        let t_idx = s.udiv(t_u32, idx, two_c);
        let col = s.umod(t_u32, idx, two_c);
        let is_left = s.ult(t_bool, col, r_c);
        let t_prev = s.isub(t_u32, t_idx, c_1);
        let src_t = s.res(OP_SELECT, t_u32, &[is_left, t_prev, t_idx]);
        let col_right = s.isub(t_u32, col, r_c);
        let src_col = s.res(OP_SELECT, t_u32, &[is_left, col, col_right]);
        let left_ok = s.bin(OP_UGREATER_THAN_EQUAL, t_bool, t_idx, c_1);
        let right_ok = s.ult(t_bool, t_idx, r_t);
        let valid = s.res(OP_SELECT, t_bool, &[is_left, left_ok, right_ok]);
        let src_row = s.imul(t_u32, src_t, r_c);
        let si0 = s.iadd(t_u32, r_src_off, src_row);
        let si = s.iadd(t_u32, si0, src_col);
        let (v, _) = cond_load_f32(
            &mut s, t_f32, t_bool, t_pf32_sb, v_act32, c_0, valid, si, c_f0,
        );
        let vs = s.fmul(t_f32, v, r_slope);
        let lv = s.ext_f(glsl, t_f32, GLSL_FMAX, &[v, vs]);
        let di = s.iadd(t_u32, r_dst_off, idx);
        s.st_sb(t_pf32_sb, v_act32, c_0, di, lv);
    }
    s.op_f(OP_BRANCH, &[lbl_end]);

    s.op_f(OP_LABEL, &[lbl_end]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit deterministic per-channel AdaIN mean/variance reduction (no atomics).
///
/// Local size: `(256, 1, 1)`, Grid: `(C_real, 1, 1)`.
/// Push constants (6 × u32):
/// `[0]=T, [1]=C_real, [2]=x_off_f32, [3]=fc_off_f32, [4]=stat_off_f32, [5]=stride_c`.
/// Writes `eff_scale[c]` to `Act_f32[stat_off + c]` and `eff_bias[c]` to `Act_f32[stat_off + C_real + c]`.
pub(super) fn emit_adain_stats() -> Vec<u32> {
    let mut s = Spv::new(0x0001_0300);
    s.cap(CAP_SHADER);
    let glsl = s.import_glsl();
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_4 = s.cu32(t_u32, 4);
    let c_5 = s.cu32(t_u32, 5);
    let c_256 = s.cu32(t_u32, 256);
    let c_f0 = s.cf32(t_f32, 0.0);
    let c_f1 = s.cf32(t_f32, 1.0);
    let c_eps = s.cf32(t_f32, 1e-5);

    let (v_adain, t_pf32_sb) = s.storage_buf(t_f32, 4, 2);
    let (v_act32, _) = s.storage_buf(t_f32, 4, 3);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 6);
    let (v_sh, t_pf32_wg) = s.wg_array(t_f32, c_256);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let t_pu32_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pu32_in, SC_INPUT, t_u32]);
    let v_wg = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_wg, SC_INPUT]);
    s.deco(v_wg, DEC_BUILTIN, &[BI_WORKGROUP_ID]);
    let v_li = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pu32_in, v_li, SC_INPUT]);
    s.deco(v_li, DEC_BUILTIN, &[BI_LOCAL_INVOCATION_INDEX]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.extend_from_slice(&[v_wg, v_li]);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(
        &mut s.exec_modes,
        OP_EXECUTION_MODE,
        &[fn_id, 17, 256, 1, 1],
    );

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_t = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_c = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_x_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_fc_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_stat_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_stride_c = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);

    let wg = s.ld(t_vu3, v_wg);
    let ch = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 0]);
    let tid = s.ld(t_u32, v_li);
    let base_ch = s.iadd(t_u32, r_x_off, ch);
    let r_t_f = s.res(OP_CONVERT_UTOF, t_f32, &[r_t]);
    let inv_t = s.fdiv(t_f32, c_f1, r_t_f);

    // Helper closure for deterministic binary-tree reduction in `sh[256]`.
    // Returns `(sum, exit_label)` so following `OpPhi` instructions reference
    // the actual predecessor basic block.
    let reduce_sh = |s: &mut Spv, val: u32| -> (u32, u32) {
        s.st_wg(t_pf32_wg, v_sh, tid, val);
        s.barrier_wg(t_u32);
        let mut cur_lbl = 0u32;
        for step in [128u32, 64, 32, 16, 8, 4, 2, 1] {
            let cs = s.cu32(t_u32, step);
            let active = s.ult(t_bool, tid, cs);
            let lbl_a = s.alloc();
            let lbl_d = s.alloc();
            s.op_f(OP_SELECTION_MERGE, &[lbl_d, 0]);
            s.op_f(OP_BRANCH_CONDITIONAL, &[active, lbl_a, lbl_d]);
            s.op_f(OP_LABEL, &[lbl_a]);
            let a = s.ld_wg(t_f32, t_pf32_wg, v_sh, tid);
            let oi = s.iadd(t_u32, tid, cs);
            let b = s.ld_wg(t_f32, t_pf32_wg, v_sh, oi);
            let sum = s.fadd(t_f32, a, b);
            s.st_wg(t_pf32_wg, v_sh, tid, sum);
            s.op_f(OP_BRANCH, &[lbl_d]);
            s.op_f(OP_LABEL, &[lbl_d]);
            s.barrier_wg(t_u32);
            cur_lbl = lbl_d;
        }
        (s.ld_wg(t_f32, t_pf32_wg, v_sh, c_0), cur_lbl)
    };

    // Pass 1: sum -> mean
    let lbl_m_hdr = s.alloc();
    let lbl_m_body = s.alloc();
    let lbl_m_cont = s.alloc();
    let lbl_m_end = s.alloc();
    s.op_f(OP_BRANCH, &[lbl_m_hdr]);

    s.op_f(OP_LABEL, &[lbl_m_hdr]);
    let phi_t1 = s.alloc();
    let phi_s1 = s.alloc();
    let t1_next = s.alloc();
    let s1_next = s.alloc();
    s.op_f(
        OP_PHI,
        &[t_u32, phi_t1, tid, lbl_entry, t1_next, lbl_m_cont],
    );
    s.op_f(
        OP_PHI,
        &[t_f32, phi_s1, c_f0, lbl_entry, s1_next, lbl_m_cont],
    );
    let cond1 = s.ult(t_bool, phi_t1, r_t);
    s.op_f(OP_LOOP_MERGE, &[lbl_m_end, lbl_m_cont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[cond1, lbl_m_body, lbl_m_end]);

    s.op_f(OP_LABEL, &[lbl_m_body]);
    let off1 = s.imul(t_u32, phi_t1, r_stride_c);
    let idx1 = s.iadd(t_u32, base_ch, off1);
    let x1 = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, idx1);
    s.op_f(OP_FADD, &[t_f32, s1_next, phi_s1, x1]);
    s.op_f(OP_BRANCH, &[lbl_m_cont]);

    s.op_f(OP_LABEL, &[lbl_m_cont]);
    s.op_f(OP_IADD, &[t_u32, t1_next, phi_t1, c_256]);
    s.op_f(OP_BRANCH, &[lbl_m_hdr]);

    s.op_f(OP_LABEL, &[lbl_m_end]);
    let (total_sum, lbl_after_m) = reduce_sh(&mut s, phi_s1);
    let mean = s.fmul(t_f32, total_sum, inv_t);

    // Pass 2: variance
    let lbl_v_hdr = s.alloc();
    let lbl_v_body = s.alloc();
    let lbl_v_cont = s.alloc();
    let lbl_v_end = s.alloc();
    s.op_f(OP_BRANCH, &[lbl_v_hdr]);

    s.op_f(OP_LABEL, &[lbl_v_hdr]);
    let phi_t2 = s.alloc();
    let phi_s2 = s.alloc();
    let t2_next = s.alloc();
    let s2_next = s.alloc();
    s.op_f(
        OP_PHI,
        &[t_u32, phi_t2, tid, lbl_after_m, t2_next, lbl_v_cont],
    );
    s.op_f(
        OP_PHI,
        &[t_f32, phi_s2, c_f0, lbl_after_m, s2_next, lbl_v_cont],
    );
    let cond2 = s.ult(t_bool, phi_t2, r_t);
    s.op_f(OP_LOOP_MERGE, &[lbl_v_end, lbl_v_cont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[cond2, lbl_v_body, lbl_v_end]);

    s.op_f(OP_LABEL, &[lbl_v_body]);
    let off2 = s.imul(t_u32, phi_t2, r_stride_c);
    let idx2 = s.iadd(t_u32, base_ch, off2);
    let x2 = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, idx2);
    let diff = s.fsub(t_f32, x2, mean);
    let sq = s.fmul(t_f32, diff, diff);
    s.op_f(OP_FADD, &[t_f32, s2_next, phi_s2, sq]);
    s.op_f(OP_BRANCH, &[lbl_v_cont]);

    s.op_f(OP_LABEL, &[lbl_v_cont]);
    s.op_f(OP_IADD, &[t_u32, t2_next, phi_t2, c_256]);
    s.op_f(OP_BRANCH, &[lbl_v_hdr]);

    s.op_f(OP_LABEL, &[lbl_v_end]);
    let (total_var, _) = reduce_sh(&mut s, phi_s2);

    // Thread 0 computes and stores eff_scale[c] and eff_bias[c].
    let is_t0 = s.bin(OP_IEQUAL, t_bool, tid, c_0);
    let lbl_w = s.alloc();
    let lbl_done = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_done, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[is_t0, lbl_w, lbl_done]);

    s.op_f(OP_LABEL, &[lbl_w]);
    let var = s.fmul(t_f32, total_var, inv_t);
    let var_eps = s.fadd(t_f32, var, c_eps);
    let rsqrt = s.ext_f(glsl, t_f32, GLSL_INVERSE_SQRT, &[var_eps]);
    let fc_si = s.iadd(t_u32, r_fc_off, ch);
    let fc_bi = s.iadd(t_u32, fc_si, r_c);
    let fc_s = s.ld_sb(t_f32, t_pf32_sb, v_adain, c_0, fc_si);
    let fc_b = s.ld_sb(t_f32, t_pf32_sb, v_adain, c_0, fc_bi);
    let one_plus_s = s.fadd(t_f32, c_f1, fc_s);
    let eff_s = s.fmul(t_f32, one_plus_s, rsqrt);
    let ms = s.fmul(t_f32, mean, eff_s);
    let eff_b = s.fsub(t_f32, fc_b, ms);
    let st_si = s.iadd(t_u32, r_stat_off, ch);
    let st_bi = s.iadd(t_u32, st_si, r_c);
    s.st_sb(t_pf32_sb, v_act32, c_0, st_si, eff_s);
    s.st_sb(t_pf32_sb, v_act32, c_0, st_bi, eff_b);
    s.op_f(OP_BRANCH, &[lbl_done]);

    s.op_f(OP_LABEL, &[lbl_done]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit `adain_snake`: `v = x * eff_s[c] + eff_b[c]; y = v + sin(alpha[c] * v)^2 * recip_alpha[c]`.
///
/// Local size: `(256, 1, 1)`.
/// Push constants (7 × u32):
/// `[0]=T, [1]=C, [2]=x_off_f32, [3]=stat_off_f32, [4]=alpha_off_f32, [5]=recip_off_f32, [6]=dst_off`.
/// When `out_f16 == true`, each thread handles 1 `vec4<f16>` (4 adjacent channels) and writes to binding 4.
/// When `out_f16 == false`, each thread handles 1 `f32` and writes to binding 3.
pub(super) fn emit_adain_snake(out_f16: bool) -> Vec<u32> {
    let mut s = Spv::new(if out_f16 { 0x0001_0600 } else { 0x0001_0300 });
    s.cap(CAP_SHADER);
    if out_f16 {
        s.cap(CAP_FLOAT16);
        s.cap(CAP_STORAGE_BUFFER_16BIT);
        s.cap(CAP_STORAGE_UNIFORM_16);
        s.ext("SPV_KHR_16bit_storage");
    }
    let glsl = s.import_glsl();
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);
    let (t_f16, t_vf16_4) = if out_f16 {
        let h = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[h, 16]);
        let v = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[v, h, 4]);
        (h, v)
    } else {
        (0, 0)
    };

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_4 = s.cu32(t_u32, 4);
    let c_5 = s.cu32(t_u32, 5);
    let c_6 = s.cu32(t_u32, 6);

    let (v_params, t_pf32_sb) = s.storage_buf(t_f32, 4, 1);
    let (v_act32, _) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, t_pv4_sb) = if out_f16 {
        s.storage_buf(t_vf16_4, 8, 4)
    } else {
        (0, 0)
    };
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 7);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let v_gid = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_gid, SC_INPUT]);
    s.deco(v_gid, DEC_BUILTIN, &[BI_GLOBAL_INVOCATION_ID]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.push(v_gid);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(
        &mut s.exec_modes,
        OP_EXECUTION_MODE,
        &[fn_id, 17, 256, 1, 1],
    );

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_t = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_c = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_x_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_stat_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_alpha_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_recip_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let r_dst_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_6);

    let gid = s.ld(t_vu3, v_gid);
    let idx = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[gid, 0]);
    let total_elems = s.imul(t_u32, r_t, r_c);
    let total_items = if out_f16 {
        s.shr(t_u32, total_elems, c_2)
    } else {
        total_elems
    };
    let in_bounds = s.ult(t_bool, idx, total_items);
    let lbl_body = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_end, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[in_bounds, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    if out_f16 {
        let base_elem = s.shl(t_u32, idx, c_2);
        let ch0 = s.umod(t_u32, base_elem, r_c);
        let xi_base = s.iadd(t_u32, r_x_off, base_elem);
        let mut hs = [0u32; 4];
        for k in 0..4u32 {
            let kc = s.cu32(t_u32, k);
            let ch = if k == 0 { ch0 } else { s.iadd(t_u32, ch0, kc) };
            let xi = if k == 0 {
                xi_base
            } else {
                s.iadd(t_u32, xi_base, kc)
            };
            let st_s = s.iadd(t_u32, r_stat_off, ch);
            let st_b = s.iadd(t_u32, st_s, r_c);
            let ai = s.iadd(t_u32, r_alpha_off, ch);
            let ri = s.iadd(t_u32, r_recip_off, ch);

            let x = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, xi);
            let eff_s = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, st_s);
            let eff_b = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, st_b);
            let alpha = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, ai);
            let recip = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, ri);

            let xs = s.fmul(t_f32, x, eff_s);
            let v = s.fadd(t_f32, xs, eff_b);
            let av = s.fmul(t_f32, alpha, v);
            let sn = s.ext_f(glsl, t_f32, GLSL_SIN, &[av]);
            let sn2 = s.fmul(t_f32, sn, sn);
            let term = s.fmul(t_f32, sn2, recip);
            let y = s.fadd(t_f32, v, term);
            hs[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, y);
        }
        let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
        let di = s.iadd(t_u32, r_dst_off, idx);
        s.st_sb(t_pv4_sb, v_act16, c_0, di, hv);
    } else {
        let ch = s.umod(t_u32, idx, r_c);
        let xi = s.iadd(t_u32, r_x_off, idx);
        let st_s = s.iadd(t_u32, r_stat_off, ch);
        let st_b = s.iadd(t_u32, st_s, r_c);
        let ai = s.iadd(t_u32, r_alpha_off, ch);
        let ri = s.iadd(t_u32, r_recip_off, ch);

        let x = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, xi);
        let eff_s = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, st_s);
        let eff_b = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, st_b);
        let alpha = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, ai);
        let recip = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, ri);

        let xs = s.fmul(t_f32, x, eff_s);
        let v = s.fadd(t_f32, xs, eff_b);
        let av = s.fmul(t_f32, alpha, v);
        let sn = s.ext_f(glsl, t_f32, GLSL_SIN, &[av]);
        let sn2 = s.fmul(t_f32, sn, sn);
        let term = s.fmul(t_f32, sn2, recip);
        let y = s.fadd(t_f32, v, term);
        let di = s.iadd(t_u32, r_dst_off, idx);
        s.st_sb(t_pf32_sb, v_act32, c_0, di, y);
    }
    s.op_f(OP_BRANCH, &[lbl_end]);

    s.op_f(OP_LABEL, &[lbl_end]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit `VK_KHR_cooperative_matrix` 64×64×32 FP16×FP16+FP32→FP32 dilated Conv1d
/// (`stride == 1`, `C_out % 64 == 0`, `C_in % 32 == 0`).
///
/// Covers `ups.0`, `ups.1` (with `K=1, dilation=1, pad=0`) and all 48 `noise_res`/`resblocks` convs.
/// Local size: `(128, 1, 1)`, Grid: `(C_out / 64, T.div_ceil(64), 1)`.
/// Push constants (13 × u32 = 52 B):
/// `[0]=T, [1]=C_in, [2]=C_out, [3]=K, [4]=dilation, [5]=pad, [6]=off_a16_v4, [7]=off_w16_v4,
///  [8]=off_scale, [9]=off_bias, [10]=off_out_f32, [11]=off_res_f32, [12]=post_scale_bits`.
pub(super) fn emit_conv1d_coop_f16(fuse_residual: bool) -> Vec<u32> {
    let mut s = Spv::new(0x0001_0600);
    for c in [
        CAP_SHADER,
        CAP_FLOAT16,
        CAP_STORAGE_BUFFER_16BIT,
        CAP_STORAGE_UNIFORM_16,
        CAP_VULKAN_MEMORY_MODEL,
        CAP_VULKAN_MEMORY_MODEL_DEV_SCOPE,
        CAP_COOP_MAT_KHR,
    ] {
        s.cap(c);
    }
    s.ext("SPV_KHR_cooperative_matrix");
    s.ext("SPV_KHR_16bit_storage");
    s.ext("SPV_KHR_vulkan_memory_model");
    s.mem_model(3); // Vulkan

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f16 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f16, 16]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);
    let t_vf16_4 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vf16_4, t_f16, 4]);

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_4 = s.cu32(t_u32, 4);
    let c_5 = s.cu32(t_u32, 5);
    let c_6 = s.cu32(t_u32, 6);
    let c_7 = s.cu32(t_u32, 7);
    let c_8 = s.cu32(t_u32, 8);
    let c_9 = s.cu32(t_u32, 9);
    let c_10 = s.cu32(t_u32, 10);
    let c_11 = s.cu32(t_u32, 11);
    let c_12 = s.cu32(t_u32, 12);
    let c_15 = s.cu32(t_u32, 15);
    let c_16 = s.cu32(t_u32, 16);
    let c_64 = s.cu32(t_u32, 64);
    let c_lds_ab_len = s.cu32(t_u32, 64 * 10);
    let c_lds_c_len = s.cu32(t_u32, 64 * 64);

    let c_vf16_0 = s.alloc();
    Spv::emit(&mut s.types, OP_CONSTANT_NULL, &[t_vf16_4, c_vf16_0]);

    let t_mat_a = s.alloc();
    Spv::emit(
        &mut s.types,
        OP_TYPE_COOP_MAT_KHR,
        &[t_mat_a, t_f16, c_3, c_16, c_16, c_0],
    );
    let t_mat_b = s.alloc();
    Spv::emit(
        &mut s.types,
        OP_TYPE_COOP_MAT_KHR,
        &[t_mat_b, t_f16, c_3, c_16, c_16, c_1],
    );
    let t_mat_c = s.alloc();
    Spv::emit(
        &mut s.types,
        OP_TYPE_COOP_MAT_KHR,
        &[t_mat_c, t_f32, c_3, c_16, c_16, c_2],
    );
    let c_mat_c0 = s.alloc();
    Spv::emit(&mut s.types, OP_CONSTANT_NULL, &[t_mat_c, c_mat_c0]);

    let (v_w, t_pv4_sb) = s.storage_buf(t_vf16_4, 8, 0);
    let (v_params, t_pf32_sb) = s.storage_buf(t_f32, 4, 1);
    let (v_act32, _) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, _) = s.storage_buf(t_vf16_4, 8, 4);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 13);

    let (v_as, t_pv4_wg) = s.wg_array(t_vf16_4, c_lds_ab_len);
    let (v_bs, _) = s.wg_array(t_vf16_4, c_lds_ab_len);
    let (v_cs, t_pf32_wg) = s.wg_array(t_f32, c_lds_c_len);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let t_pu32_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pu32_in, SC_INPUT, t_u32]);
    let v_wg = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_wg, SC_INPUT]);
    s.deco(v_wg, DEC_BUILTIN, &[BI_WORKGROUP_ID]);
    let v_li = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pu32_in, v_li, SC_INPUT]);
    s.deco(v_li, DEC_BUILTIN, &[BI_LOCAL_INVOCATION_INDEX]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.extend_from_slice(&[v_wg, v_li]);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(
        &mut s.exec_modes,
        OP_EXECUTION_MODE,
        &[fn_id, 17, 128, 1, 1],
    );

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_t = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_cin = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_cout = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_k = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_dil = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_pad = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let r_off_a = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_6);
    let r_off_w = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_7);
    let r_off_scale = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_8);
    let r_off_bias = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_9);
    let r_off_out = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_10);
    let r_off_res = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_11);
    let r_ps_bits = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_12);
    let r_post_scale = s.res(OP_BITCAST, t_f32, &[r_ps_bits]);

    let r_cin4 = s.shr(t_u32, r_cin, c_2);

    let wg = s.ld(t_vu3, v_wg);
    let wg_x = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 0]);
    let wg_y = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 1]);
    let tid = s.ld(t_u32, v_li);
    let tile_m = s.shl(t_u32, wg_y, c_6);
    let tile_n = s.shl(t_u32, wg_x, c_6);

    let sg = s.shr(t_u32, tid, c_5);
    let sg_hi = s.shr(t_u32, sg, c_1);
    let sg_lo = s.band(t_u32, sg, c_1);
    let sg_m = s.shl(t_u32, sg_hi, c_5);
    let sg_n = s.shl(t_u32, sg_lo, c_5);

    let row0 = s.shr(t_u32, tid, c_3);
    let col4 = s.band(t_u32, tid, c_7);

    // Outer loop over kernel taps `j in 0..K`.
    let lbl_j_hdr = s.alloc();
    let lbl_j_body = s.alloc();
    let lbl_j_cont = s.alloc();
    let lbl_j_end = s.alloc();
    s.op_f(OP_BRANCH, &[lbl_j_hdr]);

    s.op_f(OP_LABEL, &[lbl_j_hdr]);
    let phi_j = s.alloc();
    let j_next = s.alloc();
    let phi_cj = [[s.alloc(), s.alloc()], [s.alloc(), s.alloc()]];
    let cj_next = [[s.alloc(), s.alloc()], [s.alloc(), s.alloc()]];
    s.op_f(OP_PHI, &[t_u32, phi_j, c_0, lbl_entry, j_next, lbl_j_cont]);
    for mi in 0..2 {
        for ni in 0..2 {
            s.op_f(
                OP_PHI,
                &[
                    t_mat_c,
                    phi_cj[mi][ni],
                    c_mat_c0,
                    lbl_entry,
                    cj_next[mi][ni],
                    lbl_j_cont,
                ],
            );
        }
    }
    let j_cond = s.ult(t_bool, phi_j, r_k);
    s.op_f(OP_LOOP_MERGE, &[lbl_j_end, lbl_j_cont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[j_cond, lbl_j_body, lbl_j_end]);

    s.op_f(OP_LABEL, &[lbl_j_body]);
    let j_dil = s.imul(t_u32, phi_j, r_dil);
    let j_wbase0 = s.imul(t_u32, phi_j, r_cout);
    let j_wbase = s.imul(t_u32, j_wbase0, r_cin4);
    let j_wbase_off = s.iadd(t_u32, r_off_w, j_wbase);

    // Precompute per-row input time indices `t_in` and bounds flag once per tap `j`.
    let mut row_tin = [0u32; 4];
    let mut row_ok = [0u32; 4];
    let mut row_lds = [0u32; 4];
    let mut row_wb = [0u32; 4];
    for r in 0..4u32 {
        let rc = s.cu32(t_u32, r * 16);
        let rr = s.iadd(t_u32, row0, rc);
        let l0 = s.imul(t_u32, rr, c_10);
        row_lds[r as usize] = s.iadd(t_u32, l0, col4);

        let gm = s.iadd(t_u32, tile_m, rr);
        let gm_j = s.iadd(t_u32, gm, j_dil);
        let t_in = s.isub(t_u32, gm_j, r_pad);
        let ok = s.ult(t_bool, t_in, r_t);
        row_tin[r as usize] = t_in;
        row_ok[r as usize] = ok;

        let gn = s.iadd(t_u32, tile_n, rr);
        let gnw = s.imul(t_u32, gn, r_cin4);
        let wb0 = s.iadd(t_u32, j_wbase_off, gnw);
        row_wb[r as usize] = s.iadd(t_u32, wb0, col4);
    }

    // Inner loop over input channels in steps of 32 halves (8 vec4<f16>).
    let lbl_k_hdr = s.alloc();
    let lbl_k_body = s.alloc();
    let lbl_k_cont = s.alloc();
    let lbl_k_end = s.alloc();
    s.op_f(OP_BRANCH, &[lbl_k_hdr]);

    s.op_f(OP_LABEL, &[lbl_k_hdr]);
    let phi_k4 = s.alloc();
    let k4_next = s.alloc();
    let phi_ck = [[s.alloc(), s.alloc()], [s.alloc(), s.alloc()]];
    let ck_next = [[s.alloc(), s.alloc()], [s.alloc(), s.alloc()]];
    s.op_f(
        OP_PHI,
        &[t_u32, phi_k4, c_0, lbl_j_body, k4_next, lbl_k_cont],
    );
    for mi in 0..2 {
        for ni in 0..2 {
            s.op_f(
                OP_PHI,
                &[
                    t_mat_c,
                    phi_ck[mi][ni],
                    phi_cj[mi][ni],
                    lbl_j_body,
                    ck_next[mi][ni],
                    lbl_k_cont,
                ],
            );
        }
    }
    let k_cond = s.ult(t_bool, phi_k4, r_cin4);
    s.op_f(OP_LOOP_MERGE, &[lbl_k_end, lbl_k_cont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[k_cond, lbl_k_body, lbl_k_end]);

    s.op_f(OP_LABEL, &[lbl_k_body]);
    let k4_col = s.iadd(t_u32, phi_k4, col4);
    for r in 0..4 {
        let lbl_lt = s.alloc();
        let lbl_lf = s.alloc();
        let lbl_lm = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_lm, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[row_ok[r], lbl_lt, lbl_lf]);
        s.op_f(OP_LABEL, &[lbl_lt]);
        let ta = s.imul(t_u32, row_tin[r], r_cin4);
        let ga0 = s.iadd(t_u32, r_off_a, ta);
        let ga = s.iadd(t_u32, ga0, k4_col);
        let av = s.ld_sb(t_vf16_4, t_pv4_sb, v_act16, c_0, ga);
        s.op_f(OP_BRANCH, &[lbl_lm]);
        s.op_f(OP_LABEL, &[lbl_lf]);
        s.op_f(OP_BRANCH, &[lbl_lm]);
        s.op_f(OP_LABEL, &[lbl_lm]);
        let a_val = s.res(OP_PHI, t_vf16_4, &[av, lbl_lt, c_vf16_0, lbl_lf]);
        s.st_wg(t_pv4_wg, v_as, row_lds[r], a_val);

        let gb = s.iadd(t_u32, row_wb[r], phi_k4);
        let b_val = s.ld_sb(t_vf16_4, t_pv4_sb, v_w, c_0, gb);
        s.st_wg(t_pv4_wg, v_bs, row_lds[r], b_val);
    }
    s.barrier_wg(t_u32);

    let mut cur_c = phi_ck;
    for ki in 0..2 {
        let mut ma = [0u32; 2];
        let mut mb = [0u32; 2];
        for (mi, dst) in ma.iter_mut().enumerate() {
            let ar = if mi == 0 {
                sg_m
            } else {
                s.iadd(t_u32, sg_m, c_16)
            };
            let al = s.imul(t_u32, ar, c_10);
            let a_off = if ki == 0 { al } else { s.iadd(t_u32, al, c_4) };
            let p = s.ac(t_pv4_wg, &[v_as, a_off]);
            *dst = s.res(OP_COOP_MAT_LOAD_KHR, t_mat_a, &[p, c_0, c_10]);
        }
        for (ni, dst) in mb.iter_mut().enumerate() {
            let br = if ni == 0 {
                sg_n
            } else {
                s.iadd(t_u32, sg_n, c_16)
            };
            let bl = s.imul(t_u32, br, c_10);
            let b_off = if ki == 0 { bl } else { s.iadd(t_u32, bl, c_4) };
            let p = s.ac(t_pv4_wg, &[v_bs, b_off]);
            *dst = s.res(OP_COOP_MAT_LOAD_KHR, t_mat_b, &[p, c_1, c_10]);
        }
        let nxt = if ki == 1 {
            ck_next
        } else {
            [[s.alloc(), s.alloc()], [s.alloc(), s.alloc()]]
        };
        for mi in 0..2 {
            for ni in 0..2 {
                s.op_f(
                    OP_COOP_MAT_MUL_ADD_KHR,
                    &[t_mat_c, nxt[mi][ni], ma[mi], mb[ni], cur_c[mi][ni]],
                );
            }
        }
        cur_c = nxt;
    }
    s.barrier_wg(t_u32);
    s.op_f(OP_BRANCH, &[lbl_k_cont]);

    s.op_f(OP_LABEL, &[lbl_k_cont]);
    s.op_f(OP_IADD, &[t_u32, k4_next, phi_k4, c_8]);
    s.op_f(OP_BRANCH, &[lbl_k_hdr]);

    s.op_f(OP_LABEL, &[lbl_k_end]);
    for mi in 0..2 {
        for ni in 0..2 {
            s.op_f(OP_COPY_OBJECT, &[t_mat_c, cj_next[mi][ni], phi_ck[mi][ni]]);
        }
    }
    s.op_f(OP_BRANCH, &[lbl_j_cont]);

    s.op_f(OP_LABEL, &[lbl_j_cont]);
    s.op_f(OP_IADD, &[t_u32, j_next, phi_j, c_1]);
    s.op_f(OP_BRANCH, &[lbl_j_hdr]);

    s.op_f(OP_LABEL, &[lbl_j_end]);
    for (mi, row_c) in phi_cj.iter().enumerate() {
        let cr = if mi == 0 {
            sg_m
        } else {
            s.iadd(t_u32, sg_m, c_16)
        };
        let cs_row = s.shl(t_u32, cr, c_6);
        for (ni, &mat_c) in row_c.iter().enumerate() {
            let cc = if ni == 0 {
                sg_n
            } else {
                s.iadd(t_u32, sg_n, c_16)
            };
            let cs_off = s.iadd(t_u32, cs_row, cc);
            let p_cs = s.ac(t_pf32_wg, &[v_cs, cs_off]);
            s.op_f(OP_COOP_MAT_STORE_KHR, &[p_cs, mat_c, c_0, c_64]);
        }
    }
    s.barrier_wg(t_u32);

    let base_lc4 = s.band(t_u32, tid, c_15);
    let base_lc0 = s.shl(t_u32, base_lc4, c_2);
    let base_col0 = s.iadd(t_u32, tile_n, base_lc0);
    let mut scales_hoisted = [0u32; 4];
    let mut biases_hoisted = [0u32; 4];
    for k in 0..4u32 {
        let col = if k == 0 {
            base_col0
        } else {
            let kc = s.cu32(t_u32, k);
            s.iadd(t_u32, base_col0, kc)
        };
        let ps = s.iadd(t_u32, r_off_scale, col);
        scales_hoisted[k as usize] = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, ps);
        let pb = s.iadd(t_u32, r_off_bias, col);
        biases_hoisted[k as usize] = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, pb);
    }

    for it in 0..8u32 {
        let idx4 = if it == 0 {
            tid
        } else {
            let off_it = s.cu32(t_u32, it * 128);
            s.iadd(t_u32, tid, off_it)
        };
        let lr = s.shr(t_u32, idx4, c_4);
        let row = s.iadd(t_u32, tile_m, lr);
        let in_m = s.ult(t_bool, row, r_t);
        let lbl_store = s.alloc();
        let lbl_after = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_after, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[in_m, lbl_store, lbl_after]);

        s.op_f(OP_LABEL, &[lbl_store]);
        let cs_r = s.shl(t_u32, lr, c_6);
        let cs_base = s.iadd(t_u32, cs_r, base_lc0);
        let dst_r = s.imul(t_u32, row, r_cout);
        let rcol = s.iadd(t_u32, dst_r, base_col0);
        let dst_base = s.iadd(t_u32, r_off_out, rcol);
        let res_base = if fuse_residual {
            s.iadd(t_u32, r_off_res, rcol)
        } else {
            0
        };
        for k in 0..4u32 {
            let kc = s.cu32(t_u32, k);
            let ck = if k == 0 {
                cs_base
            } else {
                s.iadd(t_u32, cs_base, kc)
            };
            let acc = s.ld_wg(t_f32, t_pf32_wg, v_cs, ck);
            let scaled = s.fmul(t_f32, acc, scales_hoisted[k as usize]);
            let mut v = s.fadd(t_f32, scaled, biases_hoisted[k as usize]);
            if fuse_residual {
                let ri = if k == 0 {
                    res_base
                } else {
                    s.iadd(t_u32, res_base, kc)
                };
                let rv = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, ri);
                v = s.fadd(t_f32, v, rv);
            }
            v = s.fmul(t_f32, v, r_post_scale);
            let off = if k == 0 {
                dst_base
            } else {
                s.iadd(t_u32, dst_base, kc)
            };
            s.st_sb(t_pf32_sb, v_act32, c_0, off, v);
        }
        s.op_f(OP_BRANCH, &[lbl_after]);
        s.op_f(OP_LABEL, &[lbl_after]);
    }

    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit universal Vulkan 1.1 FP32 tiled Conv1d (`BM=64, BN=64, BK=16`, workgroup `(16,16,1)`).
///
/// Supports arbitrary `(T_in, T_out, C_in, C_out, K, dilation, stride, pad)`.
/// Always used for `noise_convs.0`, `noise_convs.1`, and `conv_post` (`write_out_buf = true`),
/// and for all vocoder layers when CoopMat is unavailable or `TEXTFLOW_GPU_FORCE_TILED=1`.
/// Push constants (15 × u32 = 60 B):
/// `[0]=T_in, [1]=T_out, [2]=C_in, [3]=C_out, [4]=K, [5]=dilation, [6]=stride, [7]=pad,
///  [8]=off_x_f32, [9]=off_w_f32, [10]=off_scale, [11]=off_bias, [12]=off_out_f32, [13]=off_res_f32, [14]=post_scale_bits`.
pub(super) fn emit_conv1d_f32_tiled(fuse_residual: bool, write_out_buf: bool) -> Vec<u32> {
    let mut s = Spv::new(0x0001_0300);
    s.cap(CAP_SHADER);
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_4 = s.cu32(t_u32, 4);
    let c_5 = s.cu32(t_u32, 5);
    let c_6 = s.cu32(t_u32, 6);
    let c_7 = s.cu32(t_u32, 7);
    let c_8 = s.cu32(t_u32, 8);
    let c_9 = s.cu32(t_u32, 9);
    let c_10 = s.cu32(t_u32, 10);
    let c_11 = s.cu32(t_u32, 11);
    let c_12 = s.cu32(t_u32, 12);
    let c_13 = s.cu32(t_u32, 13);
    let c_14 = s.cu32(t_u32, 14);
    let c_15 = s.cu32(t_u32, 15);
    let c_16 = s.cu32(t_u32, 16);
    let c_64 = s.cu32(t_u32, 64);
    let c_f0 = s.cf32(t_f32, 0.0);
    let c_lds_len = s.cu32(t_u32, 64 * 16);

    let (v_params, t_pf32_sb) = s.storage_buf(t_f32, 4, 1);
    let (v_act32, _) = s.storage_buf(t_f32, 4, 3);
    let (v_out, _) = if write_out_buf {
        s.storage_buf(t_f32, 4, 6)
    } else {
        (v_act32, 0)
    };
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 15);

    let (v_as, t_pf32_wg) = s.wg_array(t_f32, c_lds_len);
    let (v_bs, _) = s.wg_array(t_f32, c_lds_len);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let t_pu32_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pu32_in, SC_INPUT, t_u32]);
    let v_wg = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_wg, SC_INPUT]);
    s.deco(v_wg, DEC_BUILTIN, &[BI_WORKGROUP_ID]);
    let v_lid = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_lid, SC_INPUT]);
    s.deco(v_lid, DEC_BUILTIN, &[BI_LOCAL_INVOCATION_ID]);
    let v_li = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pu32_in, v_li, SC_INPUT]);
    s.deco(v_li, DEC_BUILTIN, &[BI_LOCAL_INVOCATION_INDEX]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.extend_from_slice(&[v_wg, v_lid, v_li]);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(
        &mut s.exec_modes,
        OP_EXECUTION_MODE,
        &[fn_id, 17, 16, 16, 1],
    );

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_tin = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_tout = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_cin = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_cout = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_k = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_dil = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let r_stride = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_6);
    let r_pad = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_7);
    let r_off_x = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_8);
    let r_off_w = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_9);
    let r_off_scale = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_10);
    let r_off_bias = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_11);
    let r_off_out = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_12);
    let r_off_res = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_13);
    let r_ps_bits = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_14);
    let r_post_scale = s.res(OP_BITCAST, t_f32, &[r_ps_bits]);

    let wg = s.ld(t_vu3, v_wg);
    let wg_x = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 0]);
    let wg_y = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 1]);
    let lid = s.ld(t_vu3, v_lid);
    let tx = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[lid, 0]);
    let ty = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[lid, 1]);
    let tid = s.ld(t_u32, v_li);

    let tile_m = s.imul(t_u32, wg_y, c_64);
    let tile_n = s.imul(t_u32, wg_x, c_64);
    let l_row0 = s.shr(t_u32, tid, c_4);
    let l_col = s.band(t_u32, tid, c_15);

    // Outer loop over kernel taps `j in 0..K`.
    let lbl_j_hdr = s.alloc();
    let lbl_j_body = s.alloc();
    let lbl_j_cont = s.alloc();
    let lbl_j_end = s.alloc();
    s.op_f(OP_BRANCH, &[lbl_j_hdr]);

    s.op_f(OP_LABEL, &[lbl_j_hdr]);
    let phi_j = s.alloc();
    let j_next = s.alloc();
    s.op_f(OP_PHI, &[t_u32, phi_j, c_0, lbl_entry, j_next, lbl_j_cont]);
    let phi_acc_j: [[u32; 4]; 4] = std::array::from_fn(|_| std::array::from_fn(|_| s.alloc()));
    let acc_j_next: [[u32; 4]; 4] = std::array::from_fn(|_| std::array::from_fn(|_| s.alloc()));
    for r in 0..4 {
        for c in 0..4 {
            s.op_f(
                OP_PHI,
                &[
                    t_f32,
                    phi_acc_j[r][c],
                    c_f0,
                    lbl_entry,
                    acc_j_next[r][c],
                    lbl_j_cont,
                ],
            );
        }
    }
    let j_cond = s.ult(t_bool, phi_j, r_k);
    s.op_f(OP_LOOP_MERGE, &[lbl_j_end, lbl_j_cont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[j_cond, lbl_j_body, lbl_j_end]);

    s.op_f(OP_LABEL, &[lbl_j_body]);
    let j_dil = s.imul(t_u32, phi_j, r_dil);
    let j_wbase0 = s.imul(t_u32, phi_j, r_cout);
    let j_wbase = s.imul(t_u32, j_wbase0, r_cin);
    let j_wbase_off = s.iadd(t_u32, r_off_w, j_wbase);

    // Inner loop over input channels in steps of 16.
    let lbl_k_hdr = s.alloc();
    let lbl_k_body = s.alloc();
    let lbl_k_cont = s.alloc();
    let lbl_k_end = s.alloc();
    s.op_f(OP_BRANCH, &[lbl_k_hdr]);

    s.op_f(OP_LABEL, &[lbl_k_hdr]);
    let phi_k = s.alloc();
    let k_next = s.alloc();
    s.op_f(OP_PHI, &[t_u32, phi_k, c_0, lbl_j_body, k_next, lbl_k_cont]);
    let phi_acc_k: [[u32; 4]; 4] = std::array::from_fn(|_| std::array::from_fn(|_| s.alloc()));
    let acc_k_next: [[u32; 4]; 4] = std::array::from_fn(|_| std::array::from_fn(|_| s.alloc()));
    for r in 0..4 {
        for c in 0..4 {
            s.op_f(
                OP_PHI,
                &[
                    t_f32,
                    phi_acc_k[r][c],
                    phi_acc_j[r][c],
                    lbl_j_body,
                    acc_k_next[r][c],
                    lbl_k_cont,
                ],
            );
        }
    }
    let k_cond = s.ult(t_bool, phi_k, r_cin);
    s.op_f(OP_LOOP_MERGE, &[lbl_k_end, lbl_k_cont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[k_cond, lbl_k_body, lbl_k_end]);

    s.op_f(OP_LABEL, &[lbl_k_body]);
    let gk = s.iadd(t_u32, phi_k, l_col);
    let in_k = s.ult(t_bool, gk, r_cin);
    for i in 0..4u32 {
        let rc = s.cu32(t_u32, i * 16);
        let lr = s.iadd(t_u32, l_row0, rc);
        let lr16 = s.imul(t_u32, lr, c_16);
        let lds_idx = s.iadd(t_u32, lr16, l_col);

        let gm = s.iadd(t_u32, tile_m, lr);
        let gms = s.imul(t_u32, gm, r_stride);
        let gmj = s.iadd(t_u32, gms, j_dil);
        let t_in = s.isub(t_u32, gmj, r_pad);
        let t_ok = s.ult(t_bool, t_in, r_tin);
        let in_m = s.bin(OP_LOGICAL_AND, t_bool, t_ok, in_k);
        let t_cin = s.imul(t_u32, t_in, r_cin);
        let ax0 = s.iadd(t_u32, r_off_x, t_cin);
        let ax = s.iadd(t_u32, ax0, gk);
        let (a_val, _) = cond_load_f32(
            &mut s, t_f32, t_bool, t_pf32_sb, v_act32, c_0, in_m, ax, c_f0,
        );
        s.st_wg(t_pf32_wg, v_as, lds_idx, a_val);

        let gn = s.iadd(t_u32, tile_n, lr);
        let gn_ok = s.ult(t_bool, gn, r_cout);
        let in_n = s.bin(OP_LOGICAL_AND, t_bool, gn_ok, in_k);
        let gn_cin = s.imul(t_u32, gn, r_cin);
        let bw0 = s.iadd(t_u32, j_wbase_off, gn_cin);
        let bw = s.iadd(t_u32, bw0, gk);
        let (b_val, _) = cond_load_f32(
            &mut s, t_f32, t_bool, t_pf32_sb, v_params, c_0, in_n, bw, c_f0,
        );
        let kc64 = s.shl(t_u32, l_col, c_6);
        let b_lds_idx = s.iadd(t_u32, kc64, lr);
        s.st_wg(t_pf32_wg, v_bs, b_lds_idx, b_val);
    }
    s.barrier_wg(t_u32);

    let mut cur = phi_acc_k;
    for kk in 0..16u32 {
        let kc = s.cu32(t_u32, kk);
        let kc64 = s.cu32(t_u32, kk * 64);
        let mut av = [0u32; 4];
        let mut bv = [0u32; 4];
        for i in 0..4u32 {
            let ic = s.cu32(t_u32, i * 16);
            let ar = s.iadd(t_u32, ty, ic);
            let ar16 = s.imul(t_u32, ar, c_16);
            let ai = s.iadd(t_u32, ar16, kc);
            av[i as usize] = s.ld_wg(t_f32, t_pf32_wg, v_as, ai);

            let br = s.iadd(t_u32, tx, ic);
            let bi = s.iadd(t_u32, kc64, br);
            bv[i as usize] = s.ld_wg(t_f32, t_pf32_wg, v_bs, bi);
        }
        let nxt = if kk == 15 {
            acc_k_next
        } else {
            std::array::from_fn(|_| std::array::from_fn(|_| s.alloc()))
        };
        for r in 0..4 {
            for c in 0..4 {
                let prod = s.fmul(t_f32, av[r], bv[c]);
                s.op_f(OP_FADD, &[t_f32, nxt[r][c], cur[r][c], prod]);
            }
        }
        cur = nxt;
    }
    s.barrier_wg(t_u32);
    s.op_f(OP_BRANCH, &[lbl_k_cont]);

    s.op_f(OP_LABEL, &[lbl_k_cont]);
    s.op_f(OP_IADD, &[t_u32, k_next, phi_k, c_16]);
    s.op_f(OP_BRANCH, &[lbl_k_hdr]);

    s.op_f(OP_LABEL, &[lbl_k_end]);
    for r in 0..4 {
        for c in 0..4 {
            s.op_f(OP_COPY_OBJECT, &[t_f32, acc_j_next[r][c], phi_acc_k[r][c]]);
        }
    }
    s.op_f(OP_BRANCH, &[lbl_j_cont]);

    s.op_f(OP_LABEL, &[lbl_j_cont]);
    s.op_f(OP_IADD, &[t_u32, j_next, phi_j, c_1]);
    s.op_f(OP_BRANCH, &[lbl_j_hdr]);

    s.op_f(OP_LABEL, &[lbl_j_end]);
    for c in 0..4u32 {
        let cc = s.cu32(t_u32, c * 16);
        let txc = s.iadd(t_u32, tx, cc);
        let col = s.iadd(t_u32, tile_n, txc);
        let in_n = s.ult(t_bool, col, r_cout);
        let lbl_col = s.alloc();
        let lbl_col_end = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_col_end, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[in_n, lbl_col, lbl_col_end]);
        s.op_f(OP_LABEL, &[lbl_col]);
        let si = s.iadd(t_u32, r_off_scale, col);
        let scale = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, si);
        let bi = s.iadd(t_u32, r_off_bias, col);
        let bias = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, bi);
        for r in 0..4u32 {
            let rc = s.cu32(t_u32, r * 16);
            let tyr = s.iadd(t_u32, ty, rc);
            let row = s.iadd(t_u32, tile_m, tyr);
            let in_m = s.ult(t_bool, row, r_tout);
            let lbl_st = s.alloc();
            let lbl_af = s.alloc();
            s.op_f(OP_SELECTION_MERGE, &[lbl_af, 0]);
            s.op_f(OP_BRANCH_CONDITIONAL, &[in_m, lbl_st, lbl_af]);
            s.op_f(OP_LABEL, &[lbl_st]);
            let sc = s.fmul(t_f32, phi_acc_j[r as usize][c as usize], scale);
            let mut v = s.fadd(t_f32, sc, bias);
            let rn = s.imul(t_u32, row, r_cout);
            let rnc = s.iadd(t_u32, rn, col);
            if fuse_residual {
                let ri = s.iadd(t_u32, r_off_res, rnc);
                let rv = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, ri);
                v = s.fadd(t_f32, v, rv);
            }
            v = s.fmul(t_f32, v, r_post_scale);
            let out_off = s.iadd(t_u32, r_off_out, rnc);
            s.st_sb(t_pf32_sb, v_out, c_0, out_off, v);
            s.op_f(OP_BRANCH, &[lbl_af]);
            s.op_f(OP_LABEL, &[lbl_af]);
        }
        s.op_f(OP_BRANCH, &[lbl_col_end]);
        s.op_f(OP_LABEL, &[lbl_col_end]);
    }
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit elementwise helper kernel:
/// - `mode = 0`: `dst[i] = max(src0[i], src0[i] * param)` (`leaky`)
/// - `mode = 1`: `dst[i] = src0[i] + src1[i]` (`add`)
/// - `mode = 2`: `dst[i] = (src0[i] + src1[i]) * param` (`add_scale`)
///
/// Local size: `(256, 1, 1)`.
/// Push constants (6 × u32): `[0]=mode, [1]=len, [2]=src0_off, [3]=src1_off, [4]=dst_off, [5]=param_bits`.
pub(super) fn emit_elementwise() -> Vec<u32> {
    let mut s = Spv::new(0x0001_0300);
    s.cap(CAP_SHADER);
    let glsl = s.import_glsl();
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_4 = s.cu32(t_u32, 4);
    let c_5 = s.cu32(t_u32, 5);

    let (v_act32, t_pf32_sb) = s.storage_buf(t_f32, 4, 3);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 6);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let v_gid = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_gid, SC_INPUT]);
    s.deco(v_gid, DEC_BUILTIN, &[BI_GLOBAL_INVOCATION_ID]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.push(v_gid);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(
        &mut s.exec_modes,
        OP_EXECUTION_MODE,
        &[fn_id, 17, 256, 1, 1],
    );

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_mode = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_len = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_src0 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_src1 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_dst = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_param_bits = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let r_param = s.res(OP_BITCAST, t_f32, &[r_param_bits]);

    let gid = s.ld(t_vu3, v_gid);
    let idx = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[gid, 0]);
    let in_bounds = s.ult(t_bool, idx, r_len);
    let lbl_body = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_end, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[in_bounds, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    let i0 = s.iadd(t_u32, r_src0, idx);
    let a = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, i0);
    let is_m0 = s.bin(OP_IEQUAL, t_bool, r_mode, c_0);
    let lbl_m0 = s.alloc();
    let lbl_m12 = s.alloc();
    let lbl_store = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_store, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[is_m0, lbl_m0, lbl_m12]);

    s.op_f(OP_LABEL, &[lbl_m0]);
    let ap = s.fmul(t_f32, a, r_param);
    let v0 = s.ext_f(glsl, t_f32, GLSL_FMAX, &[a, ap]);
    s.op_f(OP_BRANCH, &[lbl_store]);

    s.op_f(OP_LABEL, &[lbl_m12]);
    let i1 = s.iadd(t_u32, r_src1, idx);
    let b = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, i1);
    let sum = s.fadd(t_f32, a, b);
    let is_m2 = s.bin(OP_IEQUAL, t_bool, r_mode, c_2);
    let scaled = s.fmul(t_f32, sum, r_param);
    let v12 = s.res(OP_SELECT, t_f32, &[is_m2, scaled, sum]);
    s.op_f(OP_BRANCH, &[lbl_store]);

    s.op_f(OP_LABEL, &[lbl_store]);
    let out_val = s.res(OP_PHI, t_f32, &[v0, lbl_m0, v12, lbl_m12]);
    let di = s.iadd(t_u32, r_dst, idx);
    s.st_sb(t_pf32_sb, v_act32, c_0, di, out_val);
    s.op_f(OP_BRANCH, &[lbl_end]);

    s.op_f(OP_LABEL, &[lbl_end]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit `adain_leaky`: AdaIN with `stride_c` padding + `leaky(slope)` for `decoder::decode()`.
///
/// Local size: `(256, 1, 1)`.
/// Push constants (7 × u32):
/// `[0]=T, [1]=C_real, [2]=C_pad, [3]=x_off_f32, [4]=stat_off_f32, [5]=dst_off, [6]=slope_bits`.
pub(super) fn emit_adain_leaky(out_f16: bool) -> Vec<u32> {
    let mut s = Spv::new(if out_f16 { 0x0001_0600 } else { 0x0001_0300 });
    s.cap(CAP_SHADER);
    if out_f16 {
        s.cap(CAP_FLOAT16);
        s.cap(CAP_STORAGE_BUFFER_16BIT);
        s.cap(CAP_STORAGE_UNIFORM_16);
        s.ext("SPV_KHR_16bit_storage");
    }
    let glsl = s.import_glsl();
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);
    let (t_f16, t_vf16_4) = if out_f16 {
        let h = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[h, 16]);
        let v = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[v, h, 4]);
        (h, v)
    } else {
        (0, 0)
    };

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_4 = s.cu32(t_u32, 4);
    let c_5 = s.cu32(t_u32, 5);
    let c_6 = s.cu32(t_u32, 6);
    let c_f0 = s.cf32(t_f32, 0.0);

    let (v_act32, t_pf32_sb) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, t_pv4_sb) = if out_f16 {
        s.storage_buf(t_vf16_4, 8, 4)
    } else {
        (0, 0)
    };
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 7);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let v_gid = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_gid, SC_INPUT]);
    s.deco(v_gid, DEC_BUILTIN, &[BI_GLOBAL_INVOCATION_ID]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.push(v_gid);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(
        &mut s.exec_modes,
        OP_EXECUTION_MODE,
        &[fn_id, 17, 256, 1, 1],
    );

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_t = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_creal = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_cpad = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_x_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_stat_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_dst_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let r_slope_bits = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_6);
    let r_slope = s.res(OP_BITCAST, t_f32, &[r_slope_bits]);

    let gid = s.ld(t_vu3, v_gid);
    let idx = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[gid, 0]);
    let total_elems = s.imul(t_u32, r_t, r_cpad);
    let total_items = if out_f16 {
        s.shr(t_u32, total_elems, c_2)
    } else {
        total_elems
    };
    let in_bounds = s.ult(t_bool, idx, total_items);
    let lbl_body = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_end, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[in_bounds, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    if out_f16 {
        let base_elem = s.shl(t_u32, idx, c_2);
        let ch0 = s.umod(t_u32, base_elem, r_cpad);
        let xi_base = s.iadd(t_u32, r_x_off, base_elem);
        let mut hs = [0u32; 4];
        for k in 0..4u32 {
            let kc = s.cu32(t_u32, k);
            let ch = if k == 0 { ch0 } else { s.iadd(t_u32, ch0, kc) };
            let xi = if k == 0 {
                xi_base
            } else {
                s.iadd(t_u32, xi_base, kc)
            };
            let ok = s.ult(t_bool, ch, r_creal);
            let lbl_t = s.alloc();
            let lbl_f = s.alloc();
            let lbl_m = s.alloc();
            s.op_f(OP_SELECTION_MERGE, &[lbl_m, 0]);
            s.op_f(OP_BRANCH_CONDITIONAL, &[ok, lbl_t, lbl_f]);
            s.op_f(OP_LABEL, &[lbl_t]);
            let st_s = s.iadd(t_u32, r_stat_off, ch);
            let st_b = s.iadd(t_u32, st_s, r_creal);
            let x = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, xi);
            let eff_s = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, st_s);
            let eff_b = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, st_b);
            let xs = s.fmul(t_f32, x, eff_s);
            let v = s.fadd(t_f32, xs, eff_b);
            let vs = s.fmul(t_f32, v, r_slope);
            let lv = s.ext_f(glsl, t_f32, GLSL_FMAX, &[v, vs]);
            let hv_k = s.f32_to_f16_clamped(glsl, t_f32, t_f16, lv);
            s.op_f(OP_BRANCH, &[lbl_m]);
            s.op_f(OP_LABEL, &[lbl_f]);
            let z_h = s.res(OP_FCONVERT, t_f16, &[c_f0]);
            s.op_f(OP_BRANCH, &[lbl_m]);
            s.op_f(OP_LABEL, &[lbl_m]);
            hs[k as usize] = s.res(OP_PHI, t_f16, &[hv_k, lbl_t, z_h, lbl_f]);
        }
        let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
        let di = s.iadd(t_u32, r_dst_off, idx);
        s.st_sb(t_pv4_sb, v_act16, c_0, di, hv);
    } else {
        let ch = s.umod(t_u32, idx, r_cpad);
        let ok = s.ult(t_bool, ch, r_creal);
        let lbl_t = s.alloc();
        let lbl_f = s.alloc();
        let lbl_m = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_m, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[ok, lbl_t, lbl_f]);
        s.op_f(OP_LABEL, &[lbl_t]);
        let xi = s.iadd(t_u32, r_x_off, idx);
        let st_s = s.iadd(t_u32, r_stat_off, ch);
        let st_b = s.iadd(t_u32, st_s, r_creal);
        let x = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, xi);
        let eff_s = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, st_s);
        let eff_b = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, st_b);
        let xs = s.fmul(t_f32, x, eff_s);
        let v = s.fadd(t_f32, xs, eff_b);
        let vs = s.fmul(t_f32, v, r_slope);
        let lv = s.ext_f(glsl, t_f32, GLSL_FMAX, &[v, vs]);
        s.op_f(OP_BRANCH, &[lbl_m]);
        s.op_f(OP_LABEL, &[lbl_f]);
        s.op_f(OP_BRANCH, &[lbl_m]);
        s.op_f(OP_LABEL, &[lbl_m]);
        let out_v = s.res(OP_PHI, t_f32, &[lv, lbl_t, c_f0, lbl_f]);
        let di = s.iadd(t_u32, r_dst_off, idx);
        s.st_sb(t_pf32_sb, v_act32, c_0, di, out_v);
    }
    s.op_f(OP_BRANCH, &[lbl_end]);

    s.op_f(OP_LABEL, &[lbl_end]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit `pool_up2x`: 2x depthwise transposed upsample (`expanded`) + skip duplicate (`skip`).
///
/// Local size: `(256, 1, 1)`.
/// Push constants (10 × u32):
/// `[0]=T_in, [1]=C_real, [2]=C_pad, [3]=y_off_f32, [4]=x_off_f32, [5]=filt_off_f32,
///  [6]=bias_off_f32, [7]=exp_dst_off, [8]=skip_dst_f32, [9]=skip_dst_f16_v4` (`u32::MAX` skips f16).
pub(super) fn emit_pool_up2x(out_f16: bool) -> Vec<u32> {
    let mut s = Spv::new(if out_f16 { 0x0001_0600 } else { 0x0001_0300 });
    s.cap(CAP_SHADER);
    if out_f16 {
        s.cap(CAP_FLOAT16);
        s.cap(CAP_STORAGE_BUFFER_16BIT);
        s.cap(CAP_STORAGE_UNIFORM_16);
        s.ext("SPV_KHR_16bit_storage");
    }
    let glsl = s.import_glsl();
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);
    let (t_f16, t_vf16_4) = if out_f16 {
        let h = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[h, 16]);
        let v = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[v, h, 4]);
        (h, v)
    } else {
        (0, 0)
    };

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_4 = s.cu32(t_u32, 4);
    let c_5 = s.cu32(t_u32, 5);
    let c_6 = s.cu32(t_u32, 6);
    let c_7 = s.cu32(t_u32, 7);
    let c_8 = s.cu32(t_u32, 8);
    let c_9 = s.cu32(t_u32, 9);
    let c_umax = s.cu32(t_u32, u32::MAX);
    let c_f0 = s.cf32(t_f32, 0.0);

    let (v_params, t_pf32_sb) = s.storage_buf(t_f32, 4, 1);
    let (v_act32, _) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, t_pv4_sb) = if out_f16 {
        s.storage_buf(t_vf16_4, 8, 4)
    } else {
        (0, 0)
    };
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 10);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let v_gid = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_gid, SC_INPUT]);
    s.deco(v_gid, DEC_BUILTIN, &[BI_GLOBAL_INVOCATION_ID]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.push(v_gid);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(
        &mut s.exec_modes,
        OP_EXECUTION_MODE,
        &[fn_id, 17, 256, 1, 1],
    );

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_tin = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_creal = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_cpad = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_y_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_x_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_f_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let r_b_off = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_6);
    let r_exp_dst = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_7);
    let r_skip_f32 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_8);
    let r_skip_f16 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_9);

    let gid = s.ld(t_vu3, v_gid);
    let idx = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[gid, 0]);
    let t_out = s.shl(t_u32, r_tin, c_1);
    let total_elems = s.imul(t_u32, t_out, r_cpad);
    let total_items = if out_f16 {
        s.shr(t_u32, total_elems, c_2)
    } else {
        total_elems
    };
    let in_bounds = s.ult(t_bool, idx, total_items);
    let lbl_body = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_end, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[in_bounds, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    let emit_one = |s: &mut Spv, elem_idx: u32| -> (u32, u32) {
        let row_out = s.udiv(t_u32, elem_idx, r_cpad);
        let ch = s.umod(t_u32, elem_idx, r_cpad);
        let i = s.shr(t_u32, row_out, c_1);
        let odd = s.band(t_u32, row_out, c_1);
        let is_odd = s.bin(OP_IEQUAL, t_bool, odd, c_1);
        let ch_ok = s.ult(t_bool, ch, r_creal);

        let lbl_t = s.alloc();
        let lbl_f = s.alloc();
        let lbl_m = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_m, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[ch_ok, lbl_t, lbl_f]);

        s.op_f(OP_LABEL, &[lbl_t]);
        let ic = s.imul(t_u32, i, r_cpad);
        let base_in = s.iadd(t_u32, ic, ch);
        let yi0 = s.iadd(t_u32, r_y_off, base_in);
        let y0 = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, yi0);
        let xi0 = s.iadd(t_u32, r_x_off, base_in);
        let xv = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, xi0);
        let f_base0 = s.imul(t_u32, ch, c_3);
        let f_base = s.iadd(t_u32, r_f_off, f_base0);
        let f0 = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, f_base);
        let f1i = s.iadd(t_u32, f_base, c_1);
        let f1 = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, f1i);
        let f2i = s.iadd(t_u32, f_base, c_2);
        let f2 = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, f2i);
        let bi = s.iadd(t_u32, r_b_off, ch);
        let bv = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, bi);

        let ip1 = s.iadd(t_u32, i, c_1);
        let has_next = s.ult(t_bool, ip1, r_tin);
        let yi1 = s.iadd(t_u32, yi0, r_cpad);
        let (y1, lbl_after_t) = cond_load_f32(
            s, t_f32, t_bool, t_pf32_sb, v_act32, c_0, has_next, yi1, c_f0,
        );
        let e0_t = s.fmul(t_f32, y0, f1);
        let e0 = s.fadd(t_f32, bv, e0_t);
        let e1_a = s.fmul(t_f32, y0, f2);
        let e1_b = s.fmul(t_f32, y1, f0);
        let e1_ab = s.fadd(t_f32, e1_a, e1_b);
        let e1 = s.fadd(t_f32, bv, e1_ab);
        let ev = s.res(OP_SELECT, t_f32, &[is_odd, e1, e0]);
        s.op_f(OP_BRANCH, &[lbl_m]);

        s.op_f(OP_LABEL, &[lbl_f]);
        s.op_f(OP_BRANCH, &[lbl_m]);

        s.op_f(OP_LABEL, &[lbl_m]);
        let ev_out = s.res(OP_PHI, t_f32, &[ev, lbl_after_t, c_f0, lbl_f]);
        let xv_out = s.res(OP_PHI, t_f32, &[xv, lbl_after_t, c_f0, lbl_f]);
        (ev_out, xv_out)
    };

    if out_f16 {
        let base_elem = s.shl(t_u32, idx, c_2);
        let mut es = [0u32; 4];
        let mut xs = [0u32; 4];
        for k in 0..4u32 {
            let kc = s.cu32(t_u32, k);
            let ei = if k == 0 {
                base_elem
            } else {
                s.iadd(t_u32, base_elem, kc)
            };
            let (ev, xv) = emit_one(&mut s, ei);
            es[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, ev);
            xs[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, xv);
            let sdi = s.iadd(t_u32, r_skip_f32, ei);
            s.st_sb(t_pf32_sb, v_act32, c_0, sdi, xv);
        }
        let ehv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &es);
        let edi = s.iadd(t_u32, r_exp_dst, idx);
        s.st_sb(t_pv4_sb, v_act16, c_0, edi, ehv);

        let want_skip16 = s.bin(OP_INOT_EQUAL, t_bool, r_skip_f16, c_umax);
        let lbl_s16 = s.alloc();
        let lbl_s16_e = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_s16_e, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[want_skip16, lbl_s16, lbl_s16_e]);
        s.op_f(OP_LABEL, &[lbl_s16]);
        let xhv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &xs);
        let xdi = s.iadd(t_u32, r_skip_f16, idx);
        s.st_sb(t_pv4_sb, v_act16, c_0, xdi, xhv);
        s.op_f(OP_BRANCH, &[lbl_s16_e]);
        s.op_f(OP_LABEL, &[lbl_s16_e]);
    } else {
        let (ev, xv) = emit_one(&mut s, idx);
        let edi = s.iadd(t_u32, r_exp_dst, idx);
        let sdi = s.iadd(t_u32, r_skip_f32, idx);
        s.st_sb(t_pf32_sb, v_act32, c_0, edi, ev);
        s.st_sb(t_pf32_sb, v_act32, c_0, sdi, xv);
    }

    s.op_f(OP_BRANCH, &[lbl_end]);
    s.op_f(OP_LABEL, &[lbl_end]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit `cat4_pad`: concatenate up to 4 tensors along channel axis and zero-pad to `c_pad`.
///
/// Local size: `(256, 1, 1)`.
/// Push constants (12 × u32 = 48 B):
/// `[0]=T, [1]=c0, [2]=c1, [3]=c2, [4]=c3, [5]=c_pad, [6]=off0, [7]=off1, [8]=off2, [9]=off3,
///  [10]=dst_f32, [11]=dst_f16_v4` (`u32::MAX` skips f16).
pub(super) fn emit_cat4_pad(out_f16: bool) -> Vec<u32> {
    let mut s = Spv::new(if out_f16 { 0x0001_0600 } else { 0x0001_0300 });
    s.cap(CAP_SHADER);
    if out_f16 {
        s.cap(CAP_FLOAT16);
        s.cap(CAP_STORAGE_BUFFER_16BIT);
        s.cap(CAP_STORAGE_UNIFORM_16);
        s.ext("SPV_KHR_16bit_storage");
    }
    let glsl = s.import_glsl();
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);
    let (t_f16, t_vf16_4) = if out_f16 {
        let h = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[h, 16]);
        let v = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[v, h, 4]);
        (h, v)
    } else {
        (0, 0)
    };

    let cs: [u32; 12] = std::array::from_fn(|i| s.cu32(t_u32, i as u32));
    let c_umax = s.cu32(t_u32, u32::MAX);
    let c_f0 = s.cf32(t_f32, 0.0);

    let (v_act32, t_pf32_sb) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, t_pv4_sb) = if out_f16 {
        s.storage_buf(t_vf16_4, 8, 4)
    } else {
        (0, 0)
    };
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 12);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let v_gid = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_gid, SC_INPUT]);
    s.deco(v_gid, DEC_BUILTIN, &[BI_GLOBAL_INVOCATION_ID]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.push(v_gid);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(
        &mut s.exec_modes,
        OP_EXECUTION_MODE,
        &[fn_id, 17, 256, 1, 1],
    );

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_t = s.ld_pc(t_u32, t_pu32_pc, v_pc, cs[0]);
    let r_c0 = s.ld_pc(t_u32, t_pu32_pc, v_pc, cs[1]);
    let r_c1 = s.ld_pc(t_u32, t_pu32_pc, v_pc, cs[2]);
    let r_c2 = s.ld_pc(t_u32, t_pu32_pc, v_pc, cs[3]);
    let r_c3 = s.ld_pc(t_u32, t_pu32_pc, v_pc, cs[4]);
    let r_cpad = s.ld_pc(t_u32, t_pu32_pc, v_pc, cs[5]);
    let r_off0 = s.ld_pc(t_u32, t_pu32_pc, v_pc, cs[6]);
    let r_off1 = s.ld_pc(t_u32, t_pu32_pc, v_pc, cs[7]);
    let r_off2 = s.ld_pc(t_u32, t_pu32_pc, v_pc, cs[8]);
    let r_off3 = s.ld_pc(t_u32, t_pu32_pc, v_pc, cs[9]);
    let r_dst32 = s.ld_pc(t_u32, t_pu32_pc, v_pc, cs[10]);
    let r_dst16 = s.ld_pc(t_u32, t_pu32_pc, v_pc, cs[11]);

    let s01 = s.iadd(t_u32, r_c0, r_c1);
    let s012 = s.iadd(t_u32, s01, r_c2);
    let s0123 = s.iadd(t_u32, s012, r_c3);

    let gid = s.ld(t_vu3, v_gid);
    let idx = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[gid, 0]);
    let total_elems = s.imul(t_u32, r_t, r_cpad);
    let total_items = if out_f16 {
        s.shr(t_u32, total_elems, cs[2])
    } else {
        total_elems
    };
    let in_bounds = s.ult(t_bool, idx, total_items);
    let lbl_body = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_end, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[in_bounds, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    let load_elem = |s: &mut Spv, elem_idx: u32| -> u32 {
        let row = s.udiv(t_u32, elem_idx, r_cpad);
        let col = s.umod(t_u32, elem_idx, r_cpad);
        let in_real = s.ult(t_bool, col, s0123);
        let lbl_r = s.alloc();
        let lbl_z = s.alloc();
        let lbl_m = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_m, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[in_real, lbl_r, lbl_z]);

        s.op_f(OP_LABEL, &[lbl_r]);
        let is0 = s.ult(t_bool, col, r_c0);
        let is1 = s.ult(t_bool, col, s01);
        let is2 = s.ult(t_bool, col, s012);
        let c1_loc = s.isub(t_u32, col, r_c0);
        let c2_loc = s.isub(t_u32, col, s01);
        let c3_loc = s.isub(t_u32, col, s012);

        let src_c_23 = s.res(OP_SELECT, t_u32, &[is2, r_c2, r_c3]);
        let src_c_123 = s.res(OP_SELECT, t_u32, &[is1, r_c1, src_c_23]);
        let src_c = s.res(OP_SELECT, t_u32, &[is0, r_c0, src_c_123]);

        let src_o_23 = s.res(OP_SELECT, t_u32, &[is2, r_off2, r_off3]);
        let src_o_123 = s.res(OP_SELECT, t_u32, &[is1, r_off1, src_o_23]);
        let src_o = s.res(OP_SELECT, t_u32, &[is0, r_off0, src_o_123]);

        let loc_23 = s.res(OP_SELECT, t_u32, &[is2, c2_loc, c3_loc]);
        let loc_123 = s.res(OP_SELECT, t_u32, &[is1, c1_loc, loc_23]);
        let loc = s.res(OP_SELECT, t_u32, &[is0, col, loc_123]);

        let rc = s.imul(t_u32, row, src_c);
        let si0 = s.iadd(t_u32, src_o, rc);
        let si = s.iadd(t_u32, si0, loc);
        let val = s.ld_sb(t_f32, t_pf32_sb, v_act32, cs[0], si);
        s.op_f(OP_BRANCH, &[lbl_m]);

        s.op_f(OP_LABEL, &[lbl_z]);
        s.op_f(OP_BRANCH, &[lbl_m]);

        s.op_f(OP_LABEL, &[lbl_m]);
        s.res(OP_PHI, t_f32, &[val, lbl_r, c_f0, lbl_z])
    };

    if out_f16 {
        let base_elem = s.shl(t_u32, idx, cs[2]);
        let mut hs = [0u32; 4];
        for k in 0..4u32 {
            let ei = if k == 0 {
                base_elem
            } else {
                s.iadd(t_u32, base_elem, cs[k as usize])
            };
            let v = load_elem(&mut s, ei);
            let di = s.iadd(t_u32, r_dst32, ei);
            s.st_sb(t_pf32_sb, v_act32, cs[0], di, v);
            hs[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, v);
        }
        let want16 = s.bin(OP_INOT_EQUAL, t_bool, r_dst16, c_umax);
        let lbl_h = s.alloc();
        let lbl_he = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_he, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[want16, lbl_h, lbl_he]);
        s.op_f(OP_LABEL, &[lbl_h]);
        let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
        let di16 = s.iadd(t_u32, r_dst16, idx);
        s.st_sb(t_pv4_sb, v_act16, cs[0], di16, hv);
        s.op_f(OP_BRANCH, &[lbl_he]);
        s.op_f(OP_LABEL, &[lbl_he]);
    } else {
        let v = load_elem(&mut s, idx);
        let di = s.iadd(t_u32, r_dst32, idx);
        s.st_sb(t_pf32_sb, v_act32, cs[0], di, v);
    }

    s.op_f(OP_BRANCH, &[lbl_end]);
    s.op_f(OP_LABEL, &[lbl_end]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit `harmonics_steps`: prefix-sum `f0[t] / 80.0` into split `(int, frac)` arrays
/// so downstream synthesis retains full phase precision without `shaderFloat64`.
///
/// Local size: `(1, 1, 1)`, Grid: `(1, 1, 1)`.
/// Push constants (4 × u32): `[0]=T_f0, [1]=f0_off, [2]=steps_int_off, [3]=steps_frac_off`.
pub(super) fn emit_harmonics_steps() -> Vec<u32> {
    let mut s = Spv::new(0x0001_0300);
    s.cap(CAP_SHADER);
    let glsl = s.import_glsl();
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_f0 = s.cf32(t_f32, 0.0);
    let c_inv80 = s.cf32(t_f32, 1.0 / 80.0);

    let (v_act32, t_pf32_sb) = s.storage_buf(t_f32, 4, 3);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 4);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(&mut s.exec_modes, OP_EXECUTION_MODE, &[fn_id, 17, 1, 1, 1]);

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_t = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_f0 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_int = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_frac = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);

    let lbl_hdr = s.alloc();
    let lbl_body = s.alloc();
    let lbl_cont = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_BRANCH, &[lbl_hdr]);

    s.op_f(OP_LABEL, &[lbl_hdr]);
    let phi_t = s.alloc();
    let phi_i = s.alloc();
    let phi_f = s.alloc();
    let t_next = s.alloc();
    let i_next = s.alloc();
    let f_next = s.alloc();
    s.op_f(OP_PHI, &[t_u32, phi_t, c_0, lbl_entry, t_next, lbl_cont]);
    s.op_f(OP_PHI, &[t_f32, phi_i, c_f0, lbl_entry, i_next, lbl_cont]);
    s.op_f(OP_PHI, &[t_f32, phi_f, c_f0, lbl_entry, f_next, lbl_cont]);
    let cond = s.ult(t_bool, phi_t, r_t);
    s.op_f(OP_LOOP_MERGE, &[lbl_end, lbl_cont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[cond, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    let fi = s.iadd(t_u32, r_f0, phi_t);
    let f0 = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, fi);
    let df = s.fmul(t_f32, f0, c_inv80);
    let d_int = s.ext_f(glsl, t_f32, GLSL_FLOOR, &[df]);
    let d_fr = s.fsub(t_f32, df, d_int);
    let sum_i = s.fadd(t_f32, phi_i, d_int);
    let sum_f = s.fadd(t_f32, phi_f, d_fr);
    let carry = s.ext_f(glsl, t_f32, GLSL_FLOOR, &[sum_f]);
    let new_i = s.fadd(t_f32, sum_i, carry);
    let new_f = s.fsub(t_f32, sum_f, carry);
    let oi = s.iadd(t_u32, r_int, phi_t);
    let of = s.iadd(t_u32, r_frac, phi_t);
    s.st_sb(t_pf32_sb, v_act32, c_0, oi, new_i);
    s.st_sb(t_pf32_sb, v_act32, c_0, of, new_f);
    s.op_f(OP_BRANCH, &[lbl_cont]);

    s.op_f(OP_LABEL, &[lbl_cont]);
    s.op_f(OP_IADD, &[t_u32, t_next, phi_t, c_1]);
    s.op_f(OP_COPY_OBJECT, &[t_f32, i_next, new_i]);
    s.op_f(OP_COPY_OBJECT, &[t_f32, f_next, new_f]);
    s.op_f(OP_BRANCH, &[lbl_hdr]);

    s.op_f(OP_LABEL, &[lbl_end]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit `harmonics_synth`: 24 kHz harmonic + deterministic xorshift32 noise source.
///
/// Local size: `(64, 1, 1)`, Grid: `(T_f0.div_ceil(64), 1, 1)`.
/// Push constants (6 × u32):
/// `[0]=T_f0, [1]=f0_off, [2]=steps_int_off, [3]=steps_frac_off, [4]=l_linear_off, [5]=wave_off`.
/// `Params_f32[l_linear_off..+10]` holds `weights[0..9]` followed by `bias`.
pub(super) fn emit_harmonics_synth() -> Vec<u32> {
    let mut s = Spv::new(0x0001_0300);
    s.cap(CAP_SHADER);
    let glsl = s.import_glsl();
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_4 = s.cu32(t_u32, 4);
    let c_5 = s.cu32(t_u32, 5);
    let c_9 = s.cu32(t_u32, 9);
    let c_13 = s.cu32(t_u32, 13);
    let c_17 = s.cu32(t_u32, 17);
    let c_300 = s.cu32(t_u32, 300);
    let c_mul_seed = s.cu32(t_u32, 0x9e37_79b9);

    let c_f0 = s.cf32(t_f32, 0.0);
    let c_f1 = s.cf32(t_f32, 1.0);
    let c_f10 = s.cf32(t_f32, 10.0);
    let c_half = s.cf32(t_f32, 149.5);
    let c_inv300 = s.cf32(t_f32, 1.0 / 300.0);
    let c_tau = s.cf32(t_f32, std::f32::consts::TAU);
    let c_rscale = s.cf32(t_f32, 2.0 / 4_294_967_296.0);
    let c_sqrt3 = s.cf32(t_f32, 1.732_050_8);
    let c_amp_v = s.cf32(t_f32, 0.003);
    let c_amp_u = s.cf32(t_f32, 0.1 / 3.0);
    let c_01 = s.cf32(t_f32, 0.1);

    let (v_params, t_pf32_sb) = s.storage_buf(t_f32, 4, 1);
    let (v_act32, _) = s.storage_buf(t_f32, 4, 3);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 6);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let v_gid = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_gid, SC_INPUT]);
    s.deco(v_gid, DEC_BUILTIN, &[BI_GLOBAL_INVOCATION_ID]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.push(v_gid);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(&mut s.exec_modes, OP_EXECUTION_MODE, &[fn_id, 17, 64, 1, 1]);

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_tf0 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_f0 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_int = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_frac = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_lin = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_wave = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);

    let gid = s.ld(t_vu3, v_gid);
    let t = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[gid, 0]);
    let in_bounds = s.ult(t_bool, t, r_tf0);
    let lbl_body = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_end, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[in_bounds, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    let weights: [u32; 9] = std::array::from_fn(|k| {
        let kc = s.cu32(t_u32, k as u32);
        let wi = s.iadd(t_u32, r_lin, kc);
        s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, wi)
    });
    let bi = s.iadd(t_u32, r_lin, c_9);
    let bias = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, bi);

    let f0i = s.iadd(t_u32, r_f0, t);
    let f0v = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, f0i);
    let voiced = s.bin(OP_F_ORD_GREATER_THAN, t_bool, f0v, c_f10);
    let amp = s.res(OP_SELECT, t_f32, &[voiced, c_amp_v, c_amp_u]);
    let t_f = s.res(OP_CONVERT_UTOF, t_f32, &[t]);
    let t_plus1 = s.iadd(t_u32, t, c_1);
    let init_seed = s.imul(t_u32, t_plus1, c_mul_seed);
    let tf0_m1 = s.isub(t_u32, r_tf0, c_1);
    let w_base0 = s.imul(t_u32, t, c_300);
    let w_base = s.iadd(t_u32, r_wave, w_base0);

    let lbl_hdr = s.alloc();
    let lbl_lb = s.alloc();
    let lbl_cont = s.alloc();
    let lbl_lend = s.alloc();
    s.op_f(OP_BRANCH, &[lbl_hdr]);

    s.op_f(OP_LABEL, &[lbl_hdr]);
    let phi_i = s.alloc();
    let phi_seed = s.alloc();
    let i_next = s.alloc();
    let seed_next = s.alloc();
    s.op_f(OP_PHI, &[t_u32, phi_i, c_0, lbl_body, i_next, lbl_cont]);
    s.op_f(
        OP_PHI,
        &[t_u32, phi_seed, init_seed, lbl_body, seed_next, lbl_cont],
    );
    let cond = s.ult(t_bool, phi_i, c_300);
    s.op_f(OP_LOOP_MERGE, &[lbl_lend, lbl_cont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[cond, lbl_lb, lbl_lend]);

    s.op_f(OP_LABEL, &[lbl_lb]);
    let i_f = s.res(OP_CONVERT_UTOF, t_f32, &[phi_i]);
    let off_f = s.fsub(t_f32, i_f, c_half);
    let off_s = s.fmul(t_f32, off_f, c_inv300);
    let p_raw = s.fadd(t_f32, t_f, off_s);
    let p = s.ext_f(glsl, t_f32, GLSL_FMAX, &[p_raw, c_f0]);
    let pf = s.ext_f(glsl, t_f32, GLSL_FLOOR, &[p]);
    let fr = s.fsub(t_f32, p, pf);
    let a = s.res(OP_CONVERT_FTOU, t_u32, &[pf]);
    let ap1 = s.iadd(t_u32, a, c_1);
    let b_ok = s.ult(t_bool, ap1, tf0_m1);
    let b = s.res(OP_SELECT, t_u32, &[b_ok, ap1, tf0_m1]);

    let ia = s.iadd(t_u32, r_int, a);
    let ib = s.iadd(t_u32, r_int, b);
    let fa = s.iadd(t_u32, r_frac, a);
    let fb = s.iadd(t_u32, r_frac, b);
    let int_a = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, ia);
    let int_b = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, ib);
    let frac_a = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, fa);
    let frac_b = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, fb);
    let d_int = s.fsub(t_f32, int_b, int_a);
    let d_frac = s.fsub(t_f32, frac_b, frac_a);
    let t1 = s.fmul(t_f32, d_int, fr);
    let t2 = s.fmul(t_f32, d_frac, fr);
    let c0 = s.fadd(t_f32, frac_a, t1);
    let cyc = s.fadd(t_f32, c0, t2);
    let cyc_fl = s.ext_f(glsl, t_f32, GLSL_FLOOR, &[cyc]);
    let cyc_fr = s.fsub(t_f32, cyc, cyc_fl);
    let ang = s.fmul(t_f32, cyc_fr, c_tau);
    let sn0 = s.ext_f(glsl, t_f32, GLSL_SIN, &[ang]);
    let cs0 = s.ext_f(glsl, t_f32, GLSL_COS, &[ang]);

    let mut u = sn0;
    let mut z = cs0;
    let mut y = bias;
    let mut sd = phi_seed;
    for (k, &w_k) in weights.iter().enumerate() {
        let s1 = s.shl(t_u32, sd, c_13);
        let sd1 = s.bxor(t_u32, sd, s1);
        let s2 = s.shr(t_u32, sd1, c_17);
        let sd2 = s.bxor(t_u32, sd1, s2);
        let s3 = s.shl(t_u32, sd2, c_5);
        sd = s.bxor(t_u32, sd2, s3);
        let sf = s.res(OP_CONVERT_UTOF, t_f32, &[sd]);
        let r0 = s.fmul(t_f32, sf, c_rscale);
        let r1 = s.fsub(t_f32, r0, c_f1);
        let rnd = s.fmul(t_f32, r1, c_sqrt3);

        let sig_v = s.fmul(t_f32, c_01, u);
        let sig = s.res(OP_SELECT, t_f32, &[voiced, sig_v, c_f0]);
        let ar = s.fmul(t_f32, amp, rnd);
        let comb = s.fadd(t_f32, sig, ar);
        let prod = s.fmul(t_f32, w_k, comb);
        y = s.fadd(t_f32, y, prod);

        if k < 8 {
            let uc = s.fmul(t_f32, u, cs0);
            let zs = s.fmul(t_f32, z, sn0);
            let nu = s.fadd(t_f32, uc, zs);
            let zc = s.fmul(t_f32, z, cs0);
            let us = s.fmul(t_f32, u, sn0);
            let nz = s.fsub(t_f32, zc, us);
            u = nu;
            z = nz;
        }
    }
    let yt = s.tanh_pub(glsl, t_f32, t_bool, y);
    let wi = s.iadd(t_u32, w_base, phi_i);
    s.st_sb(t_pf32_sb, v_act32, c_0, wi, yt);
    s.op_f(OP_BRANCH, &[lbl_cont]);

    s.op_f(OP_LABEL, &[lbl_cont]);
    s.op_f(OP_IADD, &[t_u32, i_next, phi_i, c_1]);
    s.op_f(OP_COPY_OBJECT, &[t_u32, seed_next, sd]);
    s.op_f(OP_BRANCH, &[lbl_hdr]);

    s.op_f(OP_LABEL, &[lbl_lend]);
    s.op_f(OP_BRANCH, &[lbl_end]);

    s.op_f(OP_LABEL, &[lbl_end]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit `stft_forward`: 20-point forward STFT (hop 5, clamp padding 10) -> `[T_1, 22]`.
///
/// Local size: `(256, 1, 1)`, Grid: `(T_1.div_ceil(256), 1, 1)`.
/// Push constants (5 × u32): `[0]=wave_len, [1]=T_1, [2]=wave_off, [3]=dft_fwd_off, [4]=src_off`.
/// `Params_f32[dft_fwd_off..+440]` holds `re[220]` then `im[220]`.
pub(super) fn emit_stft_forward() -> Vec<u32> {
    let mut s = Spv::new(0x0001_0300);
    s.cap(CAP_SHADER);
    let glsl = s.import_glsl();
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_4 = s.cu32(t_u32, 4);
    let c_5 = s.cu32(t_u32, 5);
    let c_10 = s.cu32(t_u32, 10);
    let c_11 = s.cu32(t_u32, 11);
    let c_20 = s.cu32(t_u32, 20);
    let c_22 = s.cu32(t_u32, 22);
    let c_220 = s.cu32(t_u32, 220);
    let c_f0 = s.cf32(t_f32, 0.0);

    let (v_params, t_pf32_sb) = s.storage_buf(t_f32, 4, 1);
    let (v_act32, _) = s.storage_buf(t_f32, 4, 3);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 5);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let v_gid = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_gid, SC_INPUT]);
    s.deco(v_gid, DEC_BUILTIN, &[BI_GLOBAL_INVOCATION_ID]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.push(v_gid);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(
        &mut s.exec_modes,
        OP_EXECUTION_MODE,
        &[fn_id, 17, 256, 1, 1],
    );

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_wlen = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_t1 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_wave = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_dft = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_src = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);

    let gid = s.ld(t_vu3, v_gid);
    let t = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[gid, 0]);
    let in_bounds = s.ult(t_bool, t, r_t1);
    let lbl_body = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_end, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[in_bounds, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    let wlast = s.isub(t_u32, r_wlen, c_1);
    let t5 = s.imul(t_u32, t, c_5);
    let mut sig = [0u32; 20];
    for (k, slot) in sig.iter_mut().enumerate() {
        let kc = s.cu32(t_u32, k as u32);
        let raw = s.iadd(t_u32, t5, kc);
        let ge10 = s.bin(OP_UGREATER_THAN_EQUAL, t_bool, raw, c_10);
        let sub = s.isub(t_u32, raw, c_10);
        let cl_lo = s.res(OP_SELECT, t_u32, &[ge10, sub, c_0]);
        let le_last = s.ult(t_bool, cl_lo, wlast);
        let clamped = s.res(OP_SELECT, t_u32, &[le_last, cl_lo, wlast]);
        let wi = s.iadd(t_u32, r_wave, clamped);
        *slot = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, wi);
    }
    let out_row0 = s.imul(t_u32, t, c_22);
    let out_row = s.iadd(t_u32, r_src, out_row0);
    let im_base = s.iadd(t_u32, r_dft, c_220);
    for i in 0..11u32 {
        let ic = s.cu32(t_u32, i);
        let row_dft = s.imul(t_u32, ic, c_20);
        let re_r = s.iadd(t_u32, r_dft, row_dft);
        let im_r = s.iadd(t_u32, im_base, row_dft);
        let mut r_acc = c_f0;
        let mut j_acc = c_f0;
        for (k, &sv) in sig.iter().enumerate() {
            let kc = s.cu32(t_u32, k as u32);
            let ri = s.iadd(t_u32, re_r, kc);
            let ji = s.iadd(t_u32, im_r, kc);
            let rv = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, ri);
            let jv = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, ji);
            let rp = s.fmul(t_f32, rv, sv);
            let jp = s.fmul(t_f32, jv, sv);
            r_acc = s.fadd(t_f32, r_acc, rp);
            j_acc = s.fadd(t_f32, j_acc, jp);
        }
        let rr = s.fmul(t_f32, r_acc, r_acc);
        let jj = s.fmul(t_f32, j_acc, j_acc);
        let sq = s.fadd(t_f32, rr, jj);
        let mag = s.ext_f(glsl, t_f32, GLSL_SQRT, &[sq]);
        let ph = s.ext_f(glsl, t_f32, GLSL_ATAN2, &[j_acc, r_acc]);
        let oi_m = s.iadd(t_u32, out_row, ic);
        let oi_p = s.iadd(t_u32, oi_m, c_11);
        s.st_sb(t_pf32_sb, v_act32, c_0, oi_m, mag);
        s.st_sb(t_pf32_sb, v_act32, c_0, oi_p, ph);
    }

    s.op_f(OP_BRANCH, &[lbl_end]);
    s.op_f(OP_LABEL, &[lbl_end]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit `istft_frames`: 20-point inverse STFT per frame -> `Act_f32[frames_off + t*20..+20]`.
///
/// Local size: `(256, 1, 1)`, Grid: `(T_1.div_ceil(256), 1, 1)`.
/// Push constants (4 × u32): `[0]=T_1, [1]=spec_off, [2]=dft_bwd_off, [3]=frames_off`.
pub(super) fn emit_istft_frames() -> Vec<u32> {
    let mut s = Spv::new(0x0001_0300);
    s.cap(CAP_SHADER);
    let glsl = s.import_glsl();
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_11 = s.cu32(t_u32, 11);
    let c_20 = s.cu32(t_u32, 20);
    let c_22 = s.cu32(t_u32, 22);
    let c_220 = s.cu32(t_u32, 220);
    let c_f0 = s.cf32(t_f32, 0.0);

    let (v_params, t_pf32_sb) = s.storage_buf(t_f32, 4, 1);
    let (v_act32, _) = s.storage_buf(t_f32, 4, 3);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 4);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let v_gid = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_gid, SC_INPUT]);
    s.deco(v_gid, DEC_BUILTIN, &[BI_GLOBAL_INVOCATION_ID]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.push(v_gid);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(
        &mut s.exec_modes,
        OP_EXECUTION_MODE,
        &[fn_id, 17, 256, 1, 1],
    );

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_t1 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_spec = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_dft = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_frames = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);

    let gid = s.ld(t_vu3, v_gid);
    let t = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[gid, 0]);
    let in_bounds = s.ult(t_bool, t, r_t1);
    let lbl_body = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_end, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[in_bounds, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    let srow0 = s.imul(t_u32, t, c_22);
    let srow = s.iadd(t_u32, r_spec, srow0);
    let im_base = s.iadd(t_u32, r_dft, c_220);
    let mut acc = [c_f0; 20];
    for i in 0..11u32 {
        let ic = s.cu32(t_u32, i);
        let mi = s.iadd(t_u32, srow, ic);
        let pi = s.iadd(t_u32, mi, c_11);
        let m_raw = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, mi);
        let p_raw = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, pi);
        let mag = s.ext_f(glsl, t_f32, GLSL_EXP, &[m_raw]);
        let ph = s.ext_f(glsl, t_f32, GLSL_SIN, &[p_raw]);
        let a = s.ext_f(glsl, t_f32, GLSL_SIN, &[ph]);
        let b = s.ext_f(glsl, t_f32, GLSL_COS, &[ph]);
        let row_dft = s.imul(t_u32, ic, c_20);
        let re_r = s.iadd(t_u32, r_dft, row_dft);
        let im_r = s.iadd(t_u32, im_base, row_dft);
        for (k, slot) in acc.iter_mut().enumerate() {
            let kc = s.cu32(t_u32, k as u32);
            let ri = s.iadd(t_u32, re_r, kc);
            let ji = s.iadd(t_u32, im_r, kc);
            let rv = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, ri);
            let jv = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, ji);
            let br = s.fmul(t_f32, b, rv);
            let aj = s.fmul(t_f32, a, jv);
            let d = s.fsub(t_f32, br, aj);
            let md = s.fmul(t_f32, mag, d);
            *slot = s.fadd(t_f32, *slot, md);
        }
    }
    let frow0 = s.imul(t_u32, t, c_20);
    let frow = s.iadd(t_u32, r_frames, frow0);
    for (k, &v) in acc.iter().enumerate() {
        let kc = s.cu32(t_u32, k as u32);
        let oi = s.iadd(t_u32, frow, kc);
        s.st_sb(t_pf32_sb, v_act32, c_0, oi, v);
    }

    s.op_f(OP_BRANCH, &[lbl_end]);
    s.op_f(OP_LABEL, &[lbl_end]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit `istft_ola`: overlap-add 20-point hop-5 frames straight to binding 6 `Out_f32`.
///
/// Local size: `(256, 1, 1)`, Grid: `(audio_len.div_ceil(256), 1, 1)`.
/// Push constants (4 × u32): `[0]=T_1, [1]=audio_len, [2]=frames_off, [3]=out_off`.
pub(super) fn emit_istft_ola() -> Vec<u32> {
    let mut s = Spv::new(0x0001_0300);
    s.cap(CAP_SHADER);
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_5 = s.cu32(t_u32, 5);
    let c_10 = s.cu32(t_u32, 10);
    let c_20 = s.cu32(t_u32, 20);
    let c_f0 = s.cf32(t_f32, 0.0);

    let (v_act32, t_pf32_sb) = s.storage_buf(t_f32, 4, 3);
    let (v_out, _) = s.storage_buf(t_f32, 4, 6);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 4);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let v_gid = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_gid, SC_INPUT]);
    s.deco(v_gid, DEC_BUILTIN, &[BI_GLOBAL_INVOCATION_ID]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.push(v_gid);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(
        &mut s.exec_modes,
        OP_EXECUTION_MODE,
        &[fn_id, 17, 256, 1, 1],
    );

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_t1 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_alen = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_frames = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_out = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);

    let gid = s.ld(t_vu3, v_gid);
    let n = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[gid, 0]);
    let in_bounds = s.ult(t_bool, n, r_alen);
    let lbl_body = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_end, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[in_bounds, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    let y_idx = s.iadd(t_u32, n, c_10);
    let t_base = s.udiv(t_u32, y_idx, c_5);
    let mut sum = c_f0;
    for dt in 0..4u32 {
        let dtc = s.cu32(t_u32, dt);
        let ge = s.bin(OP_UGREATER_THAN_EQUAL, t_bool, t_base, dtc);
        let t = s.isub(t_u32, t_base, dtc);
        let t_ok = s.ult(t_bool, t, r_t1);
        let t5 = s.imul(t_u32, t, c_5);
        let k = s.isub(t_u32, y_idx, t5);
        let k_ok = s.ult(t_bool, k, c_20);
        let ok0 = s.bin(OP_LOGICAL_AND, t_bool, ge, t_ok);
        let ok = s.bin(OP_LOGICAL_AND, t_bool, ok0, k_ok);
        let f0 = s.imul(t_u32, t, c_20);
        let f1 = s.iadd(t_u32, f0, k);
        let fi = s.iadd(t_u32, r_frames, f1);
        let (v, _) = cond_load_f32(&mut s, t_f32, t_bool, t_pf32_sb, v_act32, c_0, ok, fi, c_f0);
        sum = s.fadd(t_f32, sum, v);
    }
    let oi = s.iadd(t_u32, r_out, n);
    s.st_sb(t_pf32_sb, v_out, c_0, oi, sum);

    s.op_f(OP_BRANCH, &[lbl_end]);
    s.op_f(OP_LABEL, &[lbl_end]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit `albert_attn`: 12-head, `head_dim=64` online-softmax attention over QKV `[T_tok, 2304]`.
///
/// Local size: `(64, 1, 1)`, Grid: `(12, T_tok, 1)`.
/// Push constants (4 × u32): `[0]=T_tok, [1]=qkv_off_f32, [2]=out_f32_off, [3]=out_f16_v4_off`.
pub(super) fn emit_albert_attn(out_f16: bool) -> Vec<u32> {
    let mut s = Spv::new(if out_f16 { 0x0001_0600 } else { 0x0001_0300 });
    s.cap(CAP_SHADER);
    if out_f16 {
        s.cap(CAP_FLOAT16);
        s.cap(CAP_STORAGE_BUFFER_16BIT);
        s.cap(CAP_STORAGE_UNIFORM_16);
        s.ext("SPV_KHR_16bit_storage");
    }
    let glsl = s.import_glsl();
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);
    let (t_f16, t_vf16_4) = if out_f16 {
        let h = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[h, 16]);
        let v = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[v, h, 4]);
        (h, v)
    } else {
        (0, 0)
    };

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_16 = s.cu32(t_u32, 16);
    let c_64 = s.cu32(t_u32, 64);
    let c_768 = s.cu32(t_u32, 768);
    let c_1536 = s.cu32(t_u32, 1536);
    let c_2304 = s.cu32(t_u32, 2304);
    let c_f0 = s.cf32(t_f32, 0.0);
    let c_neg_inf = s.cf32(t_f32, -1e30);
    let c_scale = s.cf32(t_f32, 0.125);

    let (v_act32, t_pf32_sb) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, t_pv4_sb) = if out_f16 {
        s.storage_buf(t_vf16_4, 8, 4)
    } else {
        (0, 0)
    };
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 4);
    let (v_sh, t_pf32_wg) = s.wg_array(t_f32, c_64);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let t_pu32_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pu32_in, SC_INPUT, t_u32]);
    let v_wg = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_wg, SC_INPUT]);
    s.deco(v_wg, DEC_BUILTIN, &[BI_WORKGROUP_ID]);
    let v_li = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pu32_in, v_li, SC_INPUT]);
    s.deco(v_li, DEC_BUILTIN, &[BI_LOCAL_INVOCATION_INDEX]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.extend_from_slice(&[v_wg, v_li]);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(&mut s.exec_modes, OP_EXECUTION_MODE, &[fn_id, 17, 64, 1, 1]);

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_t = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_qkv = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_out32 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_out16 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);

    let wg = s.ld(t_vu3, v_wg);
    let h = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 0]);
    let t = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 1]);
    let d = s.ld(t_u32, v_li);
    let h64 = s.imul(t_u32, h, c_64);
    let hd = s.iadd(t_u32, h64, d);
    let t_qkv = s.imul(t_u32, t, c_2304);
    let q_i0 = s.iadd(t_u32, r_qkv, t_qkv);
    let q_i = s.iadd(t_u32, q_i0, hd);
    let q_val = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, q_i);

    let lbl_hdr = s.alloc();
    let lbl_body = s.alloc();
    let lbl_cont = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_BRANCH, &[lbl_hdr]);

    s.op_f(OP_LABEL, &[lbl_hdr]);
    let phi_i = s.alloc();
    let phi_m = s.alloc();
    let phi_l = s.alloc();
    let phi_acc = s.alloc();
    let i_next = s.alloc();
    let m_next = s.alloc();
    let l_next = s.alloc();
    let acc_next = s.alloc();
    s.op_f(OP_PHI, &[t_u32, phi_i, c_0, lbl_entry, i_next, lbl_cont]);
    s.op_f(
        OP_PHI,
        &[t_f32, phi_m, c_neg_inf, lbl_entry, m_next, lbl_cont],
    );
    s.op_f(OP_PHI, &[t_f32, phi_l, c_f0, lbl_entry, l_next, lbl_cont]);
    s.op_f(
        OP_PHI,
        &[t_f32, phi_acc, c_f0, lbl_entry, acc_next, lbl_cont],
    );
    let cond = s.ult(t_bool, phi_i, r_t);
    s.op_f(OP_LOOP_MERGE, &[lbl_end, lbl_cont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[cond, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    let i_qkv = s.imul(t_u32, phi_i, c_2304);
    let base_i = s.iadd(t_u32, r_qkv, i_qkv);
    let ki0 = s.iadd(t_u32, base_i, c_768);
    let ki = s.iadd(t_u32, ki0, hd);
    let kv = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, ki);
    let prod = s.fmul(t_f32, q_val, kv);
    s.st_wg(t_pf32_wg, v_sh, d, prod);
    s.barrier_wg(t_u32);
    for step in [32u32, 16, 8, 4, 2, 1] {
        let cs = s.cu32(t_u32, step);
        let active = s.ult(t_bool, d, cs);
        let la = s.alloc();
        let ld_lbl = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[ld_lbl, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[active, la, ld_lbl]);
        s.op_f(OP_LABEL, &[la]);
        let a = s.ld_wg(t_f32, t_pf32_wg, v_sh, d);
        let oi = s.iadd(t_u32, d, cs);
        let b = s.ld_wg(t_f32, t_pf32_wg, v_sh, oi);
        let sum = s.fadd(t_f32, a, b);
        s.st_wg(t_pf32_wg, v_sh, d, sum);
        s.op_f(OP_BRANCH, &[ld_lbl]);
        s.op_f(OP_LABEL, &[ld_lbl]);
        s.barrier_wg(t_u32);
    }
    let dot = s.ld_wg(t_f32, t_pf32_wg, v_sh, c_0);
    s.barrier_wg(t_u32);
    let score = s.fmul(t_f32, dot, c_scale);
    let m_new = s.ext_f(glsl, t_f32, GLSL_FMAX, &[phi_m, score]);
    let dm = s.fsub(t_f32, phi_m, m_new);
    let ds = s.fsub(t_f32, score, m_new);
    let alpha = s.ext_f(glsl, t_f32, GLSL_EXP, &[dm]);
    let p = s.ext_f(glsl, t_f32, GLSL_EXP, &[ds]);
    let la = s.fmul(t_f32, phi_l, alpha);
    let l_new = s.fadd(t_f32, la, p);
    let vi0 = s.iadd(t_u32, base_i, c_1536);
    let vi = s.iadd(t_u32, vi0, hd);
    let vv = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, vi);
    let aa = s.fmul(t_f32, phi_acc, alpha);
    let pv = s.fmul(t_f32, p, vv);
    let a_new = s.fadd(t_f32, aa, pv);
    s.op_f(OP_BRANCH, &[lbl_cont]);

    s.op_f(OP_LABEL, &[lbl_cont]);
    s.op_f(OP_IADD, &[t_u32, i_next, phi_i, c_1]);
    s.op_f(OP_COPY_OBJECT, &[t_f32, m_next, m_new]);
    s.op_f(OP_COPY_OBJECT, &[t_f32, l_next, l_new]);
    s.op_f(OP_COPY_OBJECT, &[t_f32, acc_next, a_new]);
    s.op_f(OP_BRANCH, &[lbl_hdr]);

    s.op_f(OP_LABEL, &[lbl_end]);
    let out_v = s.fdiv(t_f32, phi_acc, phi_l);
    let t768 = s.imul(t_u32, t, c_768);
    let ohd = s.iadd(t_u32, t768, hd);
    let oi32 = s.iadd(t_u32, r_out32, ohd);
    s.st_sb(t_pf32_sb, v_act32, c_0, oi32, out_v);
    if out_f16 {
        s.st_wg(t_pf32_wg, v_sh, d, out_v);
        s.barrier_wg(t_u32);
        let is_w = s.ult(t_bool, d, c_16);
        let lbl_w = s.alloc();
        let lbl_we = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_we, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[is_w, lbl_w, lbl_we]);
        s.op_f(OP_LABEL, &[lbl_w]);
        let d4 = s.shl(t_u32, d, c_2);
        let mut hs = [0u32; 4];
        for k in 0..4u32 {
            let kc = s.cu32(t_u32, k);
            let si = if k == 0 { d4 } else { s.iadd(t_u32, d4, kc) };
            let fv = s.ld_wg(t_f32, t_pf32_wg, v_sh, si);
            hs[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, fv);
        }
        let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
        let base_v4_0 = s.iadd(t_u32, t768, h64);
        let base_v4 = s.shr(t_u32, base_v4_0, c_2);
        let di0 = s.iadd(t_u32, r_out16, base_v4);
        let di = s.iadd(t_u32, di0, d);
        s.st_sb(t_pv4_sb, v_act16, c_0, di, hv);
        s.op_f(OP_BRANCH, &[lbl_we]);
        s.op_f(OP_LABEL, &[lbl_we]);
    }
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit `layernorm_f16`: in-place row LayerNorm on `Act_f32[x_off]` + optional `Act_f16` output.
///
/// Local size: `(256, 1, 1)`, Grid: `(T_tok, 1, 1)`.
/// Push constants (7 × u32):
/// `[0]=T_tok, [1]=D, [2]=x_off_f32, [3]=gamma_off, [4]=beta_off, [5]=out_f16_v4_off, [6]=eps_bits`.
pub(super) fn emit_layernorm_f16(out_f16: bool) -> Vec<u32> {
    let mut s = Spv::new(if out_f16 { 0x0001_0600 } else { 0x0001_0300 });
    s.cap(CAP_SHADER);
    if out_f16 {
        s.cap(CAP_FLOAT16);
        s.cap(CAP_STORAGE_BUFFER_16BIT);
        s.cap(CAP_STORAGE_UNIFORM_16);
        s.ext("SPV_KHR_16bit_storage");
    }
    let glsl = s.import_glsl();
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);
    let (t_f16, t_vf16_4) = if out_f16 {
        let h = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[h, 16]);
        let v = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[v, h, 4]);
        (h, v)
    } else {
        (0, 0)
    };

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_4 = s.cu32(t_u32, 4);
    let c_5 = s.cu32(t_u32, 5);
    let c_6 = s.cu32(t_u32, 6);
    let c_256 = s.cu32(t_u32, 256);
    let c_f0 = s.cf32(t_f32, 0.0);
    let c_f1 = s.cf32(t_f32, 1.0);

    let (v_params, t_pf32_sb) = s.storage_buf(t_f32, 4, 1);
    let (v_act32, _) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, t_pv4_sb) = if out_f16 {
        s.storage_buf(t_vf16_4, 8, 4)
    } else {
        (0, 0)
    };
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 7);
    let (v_sh, t_pf32_wg) = s.wg_array(t_f32, c_256);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let t_pu32_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pu32_in, SC_INPUT, t_u32]);
    let v_wg = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_wg, SC_INPUT]);
    s.deco(v_wg, DEC_BUILTIN, &[BI_WORKGROUP_ID]);
    let v_li = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pu32_in, v_li, SC_INPUT]);
    s.deco(v_li, DEC_BUILTIN, &[BI_LOCAL_INVOCATION_INDEX]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.extend_from_slice(&[v_wg, v_li]);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(
        &mut s.exec_modes,
        OP_EXECUTION_MODE,
        &[fn_id, 17, 256, 1, 1],
    );

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let _r_t = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_d = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_x = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_g = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_b = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_o16 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let r_eps_bits = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_6);
    let r_eps = s.res(OP_BITCAST, t_f32, &[r_eps_bits]);

    let wg = s.ld(t_vu3, v_wg);
    let row = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 0]);
    let tid = s.ld(t_u32, v_li);
    let row_d = s.imul(t_u32, row, r_d);
    let row_base = s.iadd(t_u32, r_x, row_d);
    let r_df = s.res(OP_CONVERT_UTOF, t_f32, &[r_d]);
    let inv_d = s.fdiv(t_f32, c_f1, r_df);

    let reduce_sh = |s: &mut Spv, val: u32| -> (u32, u32) {
        s.st_wg(t_pf32_wg, v_sh, tid, val);
        s.barrier_wg(t_u32);
        let mut cur_lbl = 0u32;
        for step in [128u32, 64, 32, 16, 8, 4, 2, 1] {
            let cs = s.cu32(t_u32, step);
            let active = s.ult(t_bool, tid, cs);
            let la = s.alloc();
            let ld_lbl = s.alloc();
            s.op_f(OP_SELECTION_MERGE, &[ld_lbl, 0]);
            s.op_f(OP_BRANCH_CONDITIONAL, &[active, la, ld_lbl]);
            s.op_f(OP_LABEL, &[la]);
            let a = s.ld_wg(t_f32, t_pf32_wg, v_sh, tid);
            let oi = s.iadd(t_u32, tid, cs);
            let b = s.ld_wg(t_f32, t_pf32_wg, v_sh, oi);
            let sum = s.fadd(t_f32, a, b);
            s.st_wg(t_pf32_wg, v_sh, tid, sum);
            s.op_f(OP_BRANCH, &[ld_lbl]);
            s.op_f(OP_LABEL, &[ld_lbl]);
            s.barrier_wg(t_u32);
            cur_lbl = ld_lbl;
        }
        (s.ld_wg(t_f32, t_pf32_wg, v_sh, c_0), cur_lbl)
    };

    // Pass 1: mean
    let lm_h = s.alloc();
    let lm_b = s.alloc();
    let lm_c = s.alloc();
    let lm_e = s.alloc();
    s.op_f(OP_BRANCH, &[lm_h]);
    s.op_f(OP_LABEL, &[lm_h]);
    let pd1 = s.alloc();
    let ps1 = s.alloc();
    let pd1_n = s.alloc();
    let ps1_n = s.alloc();
    s.op_f(OP_PHI, &[t_u32, pd1, tid, lbl_entry, pd1_n, lm_c]);
    s.op_f(OP_PHI, &[t_f32, ps1, c_f0, lbl_entry, ps1_n, lm_c]);
    let c1 = s.ult(t_bool, pd1, r_d);
    s.op_f(OP_LOOP_MERGE, &[lm_e, lm_c, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[c1, lm_b, lm_e]);
    s.op_f(OP_LABEL, &[lm_b]);
    let xi1 = s.iadd(t_u32, row_base, pd1);
    let x1 = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, xi1);
    s.op_f(OP_FADD, &[t_f32, ps1_n, ps1, x1]);
    s.op_f(OP_BRANCH, &[lm_c]);
    s.op_f(OP_LABEL, &[lm_c]);
    s.op_f(OP_IADD, &[t_u32, pd1_n, pd1, c_256]);
    s.op_f(OP_BRANCH, &[lm_h]);
    s.op_f(OP_LABEL, &[lm_e]);
    let (sum_m, lbl_am) = reduce_sh(&mut s, ps1);
    let mean = s.fmul(t_f32, sum_m, inv_d);

    // Pass 2: variance
    let lv_h = s.alloc();
    let lv_b = s.alloc();
    let lv_c = s.alloc();
    let lv_e = s.alloc();
    s.op_f(OP_BRANCH, &[lv_h]);
    s.op_f(OP_LABEL, &[lv_h]);
    let pd2 = s.alloc();
    let ps2 = s.alloc();
    let pd2_n = s.alloc();
    let ps2_n = s.alloc();
    s.op_f(OP_PHI, &[t_u32, pd2, tid, lbl_am, pd2_n, lv_c]);
    s.op_f(OP_PHI, &[t_f32, ps2, c_f0, lbl_am, ps2_n, lv_c]);
    let c2 = s.ult(t_bool, pd2, r_d);
    s.op_f(OP_LOOP_MERGE, &[lv_e, lv_c, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[c2, lv_b, lv_e]);
    s.op_f(OP_LABEL, &[lv_b]);
    let xi2 = s.iadd(t_u32, row_base, pd2);
    let x2 = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, xi2);
    let df = s.fsub(t_f32, x2, mean);
    let sq = s.fmul(t_f32, df, df);
    s.op_f(OP_FADD, &[t_f32, ps2_n, ps2, sq]);
    s.op_f(OP_BRANCH, &[lv_c]);
    s.op_f(OP_LABEL, &[lv_c]);
    s.op_f(OP_IADD, &[t_u32, pd2_n, pd2, c_256]);
    s.op_f(OP_BRANCH, &[lv_h]);
    s.op_f(OP_LABEL, &[lv_e]);
    let (sum_v, lbl_av) = reduce_sh(&mut s, ps2);
    let var = s.fmul(t_f32, sum_v, inv_d);
    let ve = s.fadd(t_f32, var, r_eps);
    let inv_std = s.ext_f(glsl, t_f32, GLSL_INVERSE_SQRT, &[ve]);

    // Pass 3: normalize + write f32 (+ optional f16 vec4)
    if out_f16 {
        let r_d4 = s.shr(t_u32, r_d, c_2);
        let row_v4 = s.shr(t_u32, row_d, c_2);
        let o16_row = s.iadd(t_u32, r_o16, row_v4);
        let lo_h = s.alloc();
        let lo_b = s.alloc();
        let lo_c = s.alloc();
        let lo_e = s.alloc();
        s.op_f(OP_BRANCH, &[lo_h]);
        s.op_f(OP_LABEL, &[lo_h]);
        let pd3 = s.alloc();
        let pd3_n = s.alloc();
        s.op_f(OP_PHI, &[t_u32, pd3, tid, lbl_av, pd3_n, lo_c]);
        let c3 = s.ult(t_bool, pd3, r_d4);
        s.op_f(OP_LOOP_MERGE, &[lo_e, lo_c, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[c3, lo_b, lo_e]);
        s.op_f(OP_LABEL, &[lo_b]);
        let base_c = s.shl(t_u32, pd3, c_2);
        let mut hs = [0u32; 4];
        for k in 0..4u32 {
            let kc = s.cu32(t_u32, k);
            let col = if k == 0 {
                base_c
            } else {
                s.iadd(t_u32, base_c, kc)
            };
            let xi = s.iadd(t_u32, row_base, col);
            let gi = s.iadd(t_u32, r_g, col);
            let bi = s.iadd(t_u32, r_b, col);
            let xv = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, xi);
            let gv = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, gi);
            let bv = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, bi);
            let nm0 = s.fsub(t_f32, xv, mean);
            let nm1 = s.fmul(t_f32, nm0, inv_std);
            let nm2 = s.fmul(t_f32, nm1, gv);
            let out_v = s.fadd(t_f32, nm2, bv);
            s.st_sb(t_pf32_sb, v_act32, c_0, xi, out_v);
            hs[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, out_v);
        }
        let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
        let di = s.iadd(t_u32, o16_row, pd3);
        s.st_sb(t_pv4_sb, v_act16, c_0, di, hv);
        s.op_f(OP_BRANCH, &[lo_c]);
        s.op_f(OP_LABEL, &[lo_c]);
        s.op_f(OP_IADD, &[t_u32, pd3_n, pd3, c_256]);
        s.op_f(OP_BRANCH, &[lo_h]);
        s.op_f(OP_LABEL, &[lo_e]);
    } else {
        let lo_h = s.alloc();
        let lo_b = s.alloc();
        let lo_c = s.alloc();
        let lo_e = s.alloc();
        s.op_f(OP_BRANCH, &[lo_h]);
        s.op_f(OP_LABEL, &[lo_h]);
        let pd3 = s.alloc();
        let pd3_n = s.alloc();
        s.op_f(OP_PHI, &[t_u32, pd3, tid, lbl_av, pd3_n, lo_c]);
        let c3 = s.ult(t_bool, pd3, r_d);
        s.op_f(OP_LOOP_MERGE, &[lo_e, lo_c, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[c3, lo_b, lo_e]);
        s.op_f(OP_LABEL, &[lo_b]);
        let xi = s.iadd(t_u32, row_base, pd3);
        let gi = s.iadd(t_u32, r_g, pd3);
        let bi = s.iadd(t_u32, r_b, pd3);
        let xv = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, xi);
        let gv = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, gi);
        let bv = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, bi);
        let nm0 = s.fsub(t_f32, xv, mean);
        let nm1 = s.fmul(t_f32, nm0, inv_std);
        let nm2 = s.fmul(t_f32, nm1, gv);
        let out_v = s.fadd(t_f32, nm2, bv);
        s.st_sb(t_pf32_sb, v_act32, c_0, xi, out_v);
        s.op_f(OP_BRANCH, &[lo_c]);
        s.op_f(OP_LABEL, &[lo_c]);
        s.op_f(OP_IADD, &[t_u32, pd3_n, pd3, c_256]);
        s.op_f(OP_BRANCH, &[lo_h]);
        s.op_f(OP_LABEL, &[lo_e]);
    }
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Emit `gelu_tanh`: matches Kokoro ALBERT's `0.5 * x * (1 + tanh(0.7978846 * (x + 0.044715 * x^3)))`.
///
/// Local size: `(256, 1, 1)`.
/// Push constants (3 × u32): `[0]=len, [1]=src_off_f32, [2]=dst_off`.
pub(super) fn emit_gelu_tanh(out_f16: bool) -> Vec<u32> {
    let mut s = Spv::new(if out_f16 { 0x0001_0600 } else { 0x0001_0300 });
    s.cap(CAP_SHADER);
    if out_f16 {
        s.cap(CAP_FLOAT16);
        s.cap(CAP_STORAGE_BUFFER_16BIT);
        s.cap(CAP_STORAGE_UNIFORM_16);
        s.ext("SPV_KHR_16bit_storage");
    }
    let glsl = s.import_glsl();
    s.mem_model(0);

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_f32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[t_f32, 32]);
    let t_vu3 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[t_vu3, t_u32, 3]);
    let (t_f16, t_vf16_4) = if out_f16 {
        let h = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[h, 16]);
        let v = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[v, h, 4]);
        (h, v)
    } else {
        (0, 0)
    };

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_half = s.cf32(t_f32, 0.5);
    let c_f1 = s.cf32(t_f32, 1.0);
    let c_a = s.cf32(t_f32, 0.797_884_6);
    let c_b = s.cf32(t_f32, 0.044_715);

    let (v_act32, t_pf32_sb) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, t_pv4_sb) = if out_f16 {
        s.storage_buf(t_vf16_4, 8, 4)
    } else {
        (0, 0)
    };
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 3);

    let t_pvu3_in = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_POINTER, &[t_pvu3_in, SC_INPUT, t_vu3]);
    let v_gid = s.alloc();
    Spv::emit(&mut s.types, OP_VARIABLE, &[t_pvu3_in, v_gid, SC_INPUT]);
    s.deco(v_gid, DEC_BUILTIN, &[BI_GLOBAL_INVOCATION_ID]);

    let fn_id = s.alloc();
    let mut ep = vec![5, fn_id];
    ep.extend(Spv::enc_str("main"));
    ep.push(v_gid);
    Spv::emit(&mut s.entry_points, OP_ENTRY_POINT, &ep);
    Spv::emit(
        &mut s.exec_modes,
        OP_EXECUTION_MODE,
        &[fn_id, 17, 256, 1, 1],
    );

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_len = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_src = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_dst = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);

    let gid = s.ld(t_vu3, v_gid);
    let idx = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[gid, 0]);
    let total_items = if out_f16 {
        s.shr(t_u32, r_len, c_2)
    } else {
        r_len
    };
    let in_bounds = s.ult(t_bool, idx, total_items);
    let lbl_body = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_end, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[in_bounds, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    let eval_one = |s: &mut Spv, xi: u32| -> u32 {
        let v = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, xi);
        let v2 = s.fmul(t_f32, v, v);
        let v3 = s.fmul(t_f32, v2, v);
        let bv3 = s.fmul(t_f32, c_b, v3);
        let inner = s.fadd(t_f32, v, bv3);
        let arg = s.fmul(t_f32, c_a, inner);
        let th = s.tanh_pub(glsl, t_f32, t_bool, arg);
        let op = s.fadd(t_f32, c_f1, th);
        let hx = s.fmul(t_f32, c_half, v);
        s.fmul(t_f32, hx, op)
    };
    if out_f16 {
        let base_e = s.shl(t_u32, idx, c_2);
        let mut hs = [0u32; 4];
        for k in 0..4u32 {
            let kc = s.cu32(t_u32, k);
            let ei = if k == 0 {
                base_e
            } else {
                s.iadd(t_u32, base_e, kc)
            };
            let xi = s.iadd(t_u32, r_src, ei);
            let y = eval_one(&mut s, xi);
            hs[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, y);
        }
        let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
        let di = s.iadd(t_u32, r_dst, idx);
        s.st_sb(t_pv4_sb, v_act16, c_0, di, hv);
    } else {
        let xi = s.iadd(t_u32, r_src, idx);
        let y = eval_one(&mut s, xi);
        let di = s.iadd(t_u32, r_dst, idx);
        s.st_sb(t_pf32_sb, v_act32, c_0, di, y);
    }

    s.op_f(OP_BRANCH, &[lbl_end]);
    s.op_f(OP_LABEL, &[lbl_end]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_valid_header(code: &[u32], expected_version: u32) {
        assert!(code.len() >= 16);
        assert_eq!(code[0], 0x0723_0203);
        assert_eq!(code[1], expected_version);
        assert!(code[3] > 1);
    }

    #[test]
    fn spirv_emitters_have_valid_headers() {
        assert_valid_header(&emit_leaky_pairs(false), 0x0001_0300);
        assert_valid_header(&emit_leaky_pairs(true), 0x0001_0600);
        assert_valid_header(&emit_adain_stats(), 0x0001_0300);
        assert_valid_header(&emit_adain_snake(false), 0x0001_0300);
        assert_valid_header(&emit_adain_snake(true), 0x0001_0600);
        assert_valid_header(&emit_conv1d_coop_f16(false), 0x0001_0600);
        assert_valid_header(&emit_conv1d_coop_f16(true), 0x0001_0600);
        assert_valid_header(&emit_conv1d_f32_tiled(false, false), 0x0001_0300);
        assert_valid_header(&emit_conv1d_f32_tiled(true, false), 0x0001_0300);
        assert_valid_header(&emit_conv1d_f32_tiled(false, true), 0x0001_0300);
        assert_valid_header(&emit_elementwise(), 0x0001_0300);
        assert_valid_header(&emit_adain_leaky(false), 0x0001_0300);
        assert_valid_header(&emit_adain_leaky(true), 0x0001_0600);
        assert_valid_header(&emit_pool_up2x(false), 0x0001_0300);
        assert_valid_header(&emit_pool_up2x(true), 0x0001_0600);
        assert_valid_header(&emit_cat4_pad(false), 0x0001_0300);
        assert_valid_header(&emit_cat4_pad(true), 0x0001_0600);
        assert_valid_header(&emit_harmonics_steps(), 0x0001_0300);
        assert_valid_header(&emit_harmonics_synth(), 0x0001_0300);
        assert_valid_header(&emit_stft_forward(), 0x0001_0300);
        assert_valid_header(&emit_istft_frames(), 0x0001_0300);
        assert_valid_header(&emit_istft_ola(), 0x0001_0300);
        assert_valid_header(&emit_albert_attn(false), 0x0001_0300);
        assert_valid_header(&emit_albert_attn(true), 0x0001_0600);
        assert_valid_header(&emit_layernorm_f16(false), 0x0001_0300);
        assert_valid_header(&emit_layernorm_f16(true), 0x0001_0600);
        assert_valid_header(&emit_gelu_tanh(false), 0x0001_0300);
        assert_valid_header(&emit_gelu_tanh(true), 0x0001_0600);
    }
}
