//! Pure-Rust SPIR-V 1.6 / 1.3 compute shader emitter for `specialized_gpu`.
//!
//! Zero external crates, zero unsafe code. All shaders share one 7-binding
//! descriptor set (`set = 0`) and up to 64 bytes of push constants:
//! - binding 0: `W_f16`      (`vec4<f16>[]` encoder weights for CoopMat)
//! - binding 1: `Params_f32` (`f32[]` biases, scales, norms, head & fallback weights)
//! - binding 2: `Word_u32`   (`u32[]` packed u8 or f32 word embedding table)
//! - binding 3: `Act_f32`    (`f32[]` FP32 activation scratch slab)
//! - binding 4: `Act_f16`    (`vec4<f16>[]` FP16 activation scratch slab)
//! - binding 5: `Meta_u32`   (`u32[]` host-mapped per-wave metadata)
//! - binding 6: `Out_f32`    (`f32[]` output buffer copied to host readback)

#![allow(dead_code, clippy::too_many_arguments)]

// SPIR-V opcodes
pub(crate) const OP_EXTENSION: u32 = 10;
pub(crate) const OP_EXT_INST_IMPORT: u32 = 11;
pub(crate) const OP_EXT_INST: u32 = 12;
pub(crate) const OP_MEMORY_MODEL: u32 = 14;
pub(crate) const OP_ENTRY_POINT: u32 = 15;
pub(crate) const OP_EXECUTION_MODE: u32 = 16;
pub(crate) const OP_CAPABILITY: u32 = 17;
pub(crate) const OP_TYPE_VOID: u32 = 19;
pub(crate) const OP_TYPE_BOOL: u32 = 20;
pub(crate) const OP_TYPE_INT: u32 = 21;
pub(crate) const OP_TYPE_FLOAT: u32 = 22;
pub(crate) const OP_TYPE_VECTOR: u32 = 23;
pub(crate) const OP_TYPE_ARRAY: u32 = 28;
pub(crate) const OP_TYPE_RUNTIME_ARRAY: u32 = 29;
pub(crate) const OP_TYPE_STRUCT: u32 = 30;
pub(crate) const OP_TYPE_POINTER: u32 = 32;
pub(crate) const OP_TYPE_FUNCTION: u32 = 33;
pub(crate) const OP_CONSTANT: u32 = 43;
pub(crate) const OP_CONSTANT_NULL: u32 = 46;
pub(crate) const OP_FUNCTION: u32 = 54;
pub(crate) const OP_FUNCTION_END: u32 = 56;
pub(crate) const OP_VARIABLE: u32 = 59;
pub(crate) const OP_LOAD: u32 = 61;
pub(crate) const OP_COPY_OBJECT: u32 = 83;
pub(crate) const OP_STORE: u32 = 62;
pub(crate) const OP_ACCESS_CHAIN: u32 = 65;
pub(crate) const OP_DECORATE: u32 = 71;
pub(crate) const OP_MEMBER_DECORATE: u32 = 72;
pub(crate) const OP_COMPOSITE_CONSTRUCT: u32 = 80;
pub(crate) const OP_COMPOSITE_EXTRACT: u32 = 81;
pub(crate) const OP_CONVERT_FTOU: u32 = 109;
pub(crate) const OP_CONVERT_STOF: u32 = 111;
pub(crate) const OP_CONVERT_UTOF: u32 = 112;
pub(crate) const OP_FCONVERT: u32 = 115;
pub(crate) const OP_BITCAST: u32 = 124;
pub(crate) const OP_IADD: u32 = 128;
pub(crate) const OP_FADD: u32 = 129;
pub(crate) const OP_ISUB: u32 = 130;
pub(crate) const OP_FSUB: u32 = 131;
pub(crate) const OP_IMUL: u32 = 132;
pub(crate) const OP_FMUL: u32 = 133;
pub(crate) const OP_UDIV: u32 = 134;
pub(crate) const OP_FDIV: u32 = 136;
pub(crate) const OP_UMOD: u32 = 137;
pub(crate) const OP_LOGICAL_AND: u32 = 167;
pub(crate) const OP_SELECT: u32 = 169;
pub(crate) const OP_IEQUAL: u32 = 170;
pub(crate) const OP_INOT_EQUAL: u32 = 171;
pub(crate) const OP_UGREATER_THAN_EQUAL: u32 = 174;
pub(crate) const OP_ULESS_THAN: u32 = 176;
pub(crate) const OP_F_ORD_LESS_THAN: u32 = 184;
pub(crate) const OP_F_ORD_GREATER_THAN: u32 = 186;
pub(crate) const OP_F_ORD_GREATER_THAN_EQUAL: u32 = 190;
pub(crate) const OP_SHIFT_RIGHT_LOGICAL: u32 = 194;
pub(crate) const OP_SHIFT_LEFT_LOGICAL: u32 = 196;
pub(crate) const OP_BITWISE_AND: u32 = 199;
pub(crate) const OP_BITWISE_XOR: u32 = 200;
pub(crate) const OP_BITFIELD_S_EXTRACT: u32 = 202;
pub(crate) const OP_CONTROL_BARRIER: u32 = 224;
pub(crate) const OP_PHI: u32 = 245;
pub(crate) const OP_LOOP_MERGE: u32 = 246;
pub(crate) const OP_SELECTION_MERGE: u32 = 247;
pub(crate) const OP_LABEL: u32 = 248;
pub(crate) const OP_BRANCH: u32 = 249;
pub(crate) const OP_BRANCH_CONDITIONAL: u32 = 250;
pub(crate) const OP_RETURN: u32 = 253;
pub(crate) const OP_GROUP_NON_UNIFORM_FADD: u32 = 350;
pub(crate) const OP_GROUP_NON_UNIFORM_FMAX: u32 = 358;
pub(crate) const OP_TYPE_COOP_MAT_KHR: u32 = 4456;
pub(crate) const OP_COOP_MAT_LOAD_KHR: u32 = 4457;
pub(crate) const OP_COOP_MAT_STORE_KHR: u32 = 4458;
pub(crate) const OP_COOP_MAT_MUL_ADD_KHR: u32 = 4459;

// Capabilities
pub(crate) const CAP_SHADER: u32 = 1;
pub(crate) const CAP_FLOAT16: u32 = 9;
pub(crate) const CAP_GROUP_NON_UNIFORM: u32 = 61;
pub(crate) const CAP_GROUP_NON_UNIFORM_ARITHMETIC: u32 = 64;
pub(crate) const CAP_STORAGE_BUFFER_16BIT: u32 = 4447;
pub(crate) const CAP_STORAGE_UNIFORM_16: u32 = 4448;
pub(crate) const CAP_VULKAN_MEMORY_MODEL: u32 = 5309;
pub(crate) const CAP_VULKAN_MEMORY_MODEL_DEV_SCOPE: u32 = 5318;
pub(crate) const CAP_COOP_MAT_KHR: u32 = 6022;

// Storage classes
pub(crate) const SC_INPUT: u32 = 1;
pub(crate) const SC_WORKGROUP: u32 = 4;
pub(crate) const SC_PUSH_CONSTANT: u32 = 9;
pub(crate) const SC_STORAGE_BUFFER: u32 = 12;

// Decorations
pub(crate) const DEC_BLOCK: u32 = 2;
pub(crate) const DEC_ARRAY_STRIDE: u32 = 6;
pub(crate) const DEC_BUILTIN: u32 = 11;
pub(crate) const DEC_BINDING: u32 = 33;
pub(crate) const DEC_DESCRIPTOR_SET: u32 = 34;
pub(crate) const DEC_OFFSET: u32 = 35;

// Builtins
pub(crate) const BI_WORKGROUP_ID: u32 = 26;
pub(crate) const BI_LOCAL_INVOCATION_ID: u32 = 27;
pub(crate) const BI_LOCAL_INVOCATION_INDEX: u32 = 29;
pub(crate) const BI_GLOBAL_INVOCATION_ID: u32 = 28;

// GLSL.std.450 ext insts
pub(crate) const GLSL_FABS: u32 = 4;
pub(crate) const GLSL_FLOOR: u32 = 8;
pub(crate) const GLSL_SIN: u32 = 13;
pub(crate) const GLSL_COS: u32 = 14;
pub(crate) const GLSL_ATAN2: u32 = 25;
pub(crate) const GLSL_EXP: u32 = 27;
pub(crate) const GLSL_EXP2: u32 = 29;
pub(crate) const GLSL_INVERSE_SQRT: u32 = 32;
pub(crate) const GLSL_SQRT: u32 = 31;
pub(crate) const GLSL_FMAX: u32 = 40;
pub(crate) const GLSL_FMIN: u32 = 37;
pub(crate) const GLSL_FCLAMP: u32 = 43;

pub(crate) const BARRIER_WORKGROUP_SEM: u32 = 0x108; // AcquireRelease | WorkgroupMemory

pub(crate) struct Spv {
    pub(crate) id: u32,
    pub(crate) version: u32,
    pub(crate) caps: Vec<u32>,
    pub(crate) exts: Vec<u32>,
    pub(crate) ext_imports: Vec<u32>,
    pub(crate) mem_model: Vec<u32>,
    pub(crate) entry_points: Vec<u32>,
    pub(crate) exec_modes: Vec<u32>,
    pub(crate) decos: Vec<u32>,
    pub(crate) types: Vec<u32>,
    pub(crate) funcs: Vec<u32>,
}

impl Spv {
    pub(crate) fn new(version: u32) -> Self {
        Self {
            id: 1,
            version,
            caps: Vec::new(),
            exts: Vec::new(),
            ext_imports: Vec::new(),
            mem_model: Vec::new(),
            entry_points: Vec::new(),
            exec_modes: Vec::new(),
            decos: Vec::new(),
            types: Vec::new(),
            funcs: Vec::new(),
        }
    }

    pub(crate) fn alloc(&mut self) -> u32 {
        let i = self.id;
        self.id += 1;
        i
    }

    pub(crate) fn enc_str(s: &str) -> Vec<u32> {
        let mut b = s.as_bytes().to_vec();
        b.push(0);
        while !b.len().is_multiple_of(4) {
            b.push(0);
        }
        b.as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect()
    }

    pub(crate) fn emit(dst: &mut Vec<u32>, opcode: u32, args: &[u32]) {
        dst.push((((args.len() + 1) as u32) << 16) | opcode);
        dst.extend_from_slice(args);
    }

    pub(crate) fn cap(&mut self, c: u32) {
        Self::emit(&mut self.caps, OP_CAPABILITY, &[c]);
    }

    pub(crate) fn ext(&mut self, name: &str) {
        let s = Self::enc_str(name);
        Self::emit(&mut self.exts, OP_EXTENSION, &s);
    }

    pub(crate) fn import_glsl(&mut self) -> u32 {
        let id = self.alloc();
        let mut args = vec![id];
        args.extend(Self::enc_str("GLSL.std.450"));
        Self::emit(&mut self.ext_imports, OP_EXT_INST_IMPORT, &args);
        id
    }

    pub(crate) fn mem_model(&mut self, model: u32) {
        Self::emit(&mut self.mem_model, OP_MEMORY_MODEL, &[0, model]);
    }

    pub(crate) fn deco(&mut self, target: u32, deco: u32, vals: &[u32]) {
        let mut args = vec![target, deco];
        args.extend_from_slice(vals);
        Self::emit(&mut self.decos, OP_DECORATE, &args);
    }

    pub(crate) fn mdeco(&mut self, target: u32, member: u32, deco: u32, vals: &[u32]) {
        let mut args = vec![target, member, deco];
        args.extend_from_slice(vals);
        Self::emit(&mut self.decos, OP_MEMBER_DECORATE, &args);
    }

    pub(crate) fn cu32(&mut self, t_u32: u32, v: u32) -> u32 {
        let id = self.alloc();
        Self::emit(&mut self.types, OP_CONSTANT, &[t_u32, id, v]);
        id
    }

    pub(crate) fn cf32(&mut self, t_f32: u32, v: f32) -> u32 {
        let id = self.alloc();
        Self::emit(&mut self.types, OP_CONSTANT, &[t_f32, id, v.to_bits()]);
        id
    }

    pub(crate) fn op_f(&mut self, opcode: u32, args: &[u32]) {
        Self::emit(&mut self.funcs, opcode, args);
    }

    pub(crate) fn res(&mut self, opcode: u32, ty: u32, operands: &[u32]) -> u32 {
        let id = self.alloc();
        let mut args = Vec::with_capacity(2 + operands.len());
        args.push(ty);
        args.push(id);
        args.extend_from_slice(operands);
        Self::emit(&mut self.funcs, opcode, &args);
        id
    }

    pub(crate) fn ext_f(&mut self, glsl: u32, ty: u32, inst: u32, operands: &[u32]) -> u32 {
        let id = self.alloc();
        let mut args = Vec::with_capacity(4 + operands.len());
        args.push(ty);
        args.push(id);
        args.push(glsl);
        args.push(inst);
        args.extend_from_slice(operands);
        Self::emit(&mut self.funcs, OP_EXT_INST, &args);
        id
    }

    pub(crate) fn ac(&mut self, ptr_ty: u32, chain: &[u32]) -> u32 {
        self.res(OP_ACCESS_CHAIN, ptr_ty, chain)
    }

    pub(crate) fn ld(&mut self, ty: u32, ptr: u32) -> u32 {
        self.res(OP_LOAD, ty, &[ptr])
    }

    pub(crate) fn st(&mut self, ptr: u32, val: u32) {
        self.op_f(OP_STORE, &[ptr, val]);
    }

    pub(crate) fn ld_sb(&mut self, ty: u32, ptr_ty: u32, buf: u32, c_0: u32, idx: u32) -> u32 {
        let p = self.ac(ptr_ty, &[buf, c_0, idx]);
        self.ld(ty, p)
    }

    pub(crate) fn st_sb(&mut self, ptr_ty: u32, buf: u32, c_0: u32, idx: u32, val: u32) {
        let p = self.ac(ptr_ty, &[buf, c_0, idx]);
        self.st(p, val);
    }

    pub(crate) fn ld_wg(&mut self, ty: u32, ptr_ty: u32, arr: u32, idx: u32) -> u32 {
        let p = self.ac(ptr_ty, &[arr, idx]);
        self.ld(ty, p)
    }

    pub(crate) fn st_wg(&mut self, ptr_ty: u32, arr: u32, idx: u32, val: u32) {
        let p = self.ac(ptr_ty, &[arr, idx]);
        self.st(p, val);
    }

    pub(crate) fn bin(&mut self, op: u32, ty: u32, a: u32, b: u32) -> u32 {
        self.res(op, ty, &[a, b])
    }

    pub(crate) fn iadd(&mut self, ty: u32, a: u32, b: u32) -> u32 {
        self.bin(OP_IADD, ty, a, b)
    }

    pub(crate) fn isub(&mut self, ty: u32, a: u32, b: u32) -> u32 {
        self.bin(OP_ISUB, ty, a, b)
    }

    pub(crate) fn imul(&mut self, ty: u32, a: u32, b: u32) -> u32 {
        self.bin(OP_IMUL, ty, a, b)
    }

    pub(crate) fn udiv(&mut self, ty: u32, a: u32, b: u32) -> u32 {
        self.bin(OP_UDIV, ty, a, b)
    }

    pub(crate) fn umod(&mut self, ty: u32, a: u32, b: u32) -> u32 {
        self.bin(OP_UMOD, ty, a, b)
    }

    pub(crate) fn fadd(&mut self, ty: u32, a: u32, b: u32) -> u32 {
        self.bin(OP_FADD, ty, a, b)
    }

    pub(crate) fn fsub(&mut self, ty: u32, a: u32, b: u32) -> u32 {
        self.bin(OP_FSUB, ty, a, b)
    }

    pub(crate) fn fmul(&mut self, ty: u32, a: u32, b: u32) -> u32 {
        self.bin(OP_FMUL, ty, a, b)
    }

    pub(crate) fn fdiv(&mut self, ty: u32, a: u32, b: u32) -> u32 {
        self.bin(OP_FDIV, ty, a, b)
    }

    pub(crate) fn shr(&mut self, ty: u32, a: u32, b: u32) -> u32 {
        self.bin(OP_SHIFT_RIGHT_LOGICAL, ty, a, b)
    }

    pub(crate) fn shl(&mut self, ty: u32, a: u32, b: u32) -> u32 {
        self.bin(OP_SHIFT_LEFT_LOGICAL, ty, a, b)
    }

    pub(crate) fn band(&mut self, ty: u32, a: u32, b: u32) -> u32 {
        self.bin(OP_BITWISE_AND, ty, a, b)
    }

    pub(crate) fn bxor(&mut self, ty: u32, a: u32, b: u32) -> u32 {
        self.bin(OP_BITWISE_XOR, ty, a, b)
    }

    pub(crate) fn tanh_pub(&mut self, glsl: u32, t_f32: u32, t_bool: u32, x: u32) -> u32 {
        self.tanh(glsl, t_f32, t_bool, x)
    }

    /// Clamp finite/infinite FP32 values to `[-65504.0, 65504.0]` before
    /// narrowing to IEEE-754 FP16 so outliers never become `±Inf` / `NaN`.
    pub(crate) fn f32_to_f16_clamped(&mut self, glsl: u32, t_f32: u32, t_f16: u32, v: u32) -> u32 {
        let lo = self.cf32(t_f32, -65504.0);
        let hi = self.cf32(t_f32, 65504.0);
        let clamped = self.ext_f(glsl, t_f32, GLSL_FCLAMP, &[v, lo, hi]);
        self.res(OP_FCONVERT, t_f16, &[clamped])
    }

    pub(crate) fn ult(&mut self, t_bool: u32, a: u32, b: u32) -> u32 {
        self.bin(OP_ULESS_THAN, t_bool, a, b)
    }

    pub(crate) fn storage_buf(&mut self, elem_ty: u32, stride: u32, binding: u32) -> (u32, u32) {
        let t_arr = self.alloc();
        Self::emit(&mut self.types, OP_TYPE_RUNTIME_ARRAY, &[t_arr, elem_ty]);
        self.deco(t_arr, DEC_ARRAY_STRIDE, &[stride]);
        let t_buf = self.alloc();
        Self::emit(&mut self.types, OP_TYPE_STRUCT, &[t_buf, t_arr]);
        self.deco(t_buf, DEC_BLOCK, &[]);
        self.mdeco(t_buf, 0, DEC_OFFSET, &[0]);
        let t_pbuf = self.alloc();
        Self::emit(
            &mut self.types,
            OP_TYPE_POINTER,
            &[t_pbuf, SC_STORAGE_BUFFER, t_buf],
        );
        let t_pelem = self.alloc();
        Self::emit(
            &mut self.types,
            OP_TYPE_POINTER,
            &[t_pelem, SC_STORAGE_BUFFER, elem_ty],
        );
        let var = self.alloc();
        Self::emit(
            &mut self.types,
            OP_VARIABLE,
            &[t_pbuf, var, SC_STORAGE_BUFFER],
        );
        self.deco(var, DEC_DESCRIPTOR_SET, &[0]);
        self.deco(var, DEC_BINDING, &[binding]);
        (var, t_pelem)
    }

    pub(crate) fn wg_array(&mut self, elem_ty: u32, len_c: u32) -> (u32, u32) {
        let t_arr = self.alloc();
        Self::emit(&mut self.types, OP_TYPE_ARRAY, &[t_arr, elem_ty, len_c]);
        let t_parr = self.alloc();
        Self::emit(
            &mut self.types,
            OP_TYPE_POINTER,
            &[t_parr, SC_WORKGROUP, t_arr],
        );
        let t_pelem = self.alloc();
        Self::emit(
            &mut self.types,
            OP_TYPE_POINTER,
            &[t_pelem, SC_WORKGROUP, elem_ty],
        );
        let var = self.alloc();
        Self::emit(&mut self.types, OP_VARIABLE, &[t_parr, var, SC_WORKGROUP]);
        (var, t_pelem)
    }

    pub(crate) fn push_const_u32(&mut self, t_u32: u32, count: usize) -> (u32, u32) {
        let members = vec![t_u32; count];
        let t_pc = self.alloc();
        let mut args = vec![t_pc];
        args.extend(members);
        Self::emit(&mut self.types, OP_TYPE_STRUCT, &args);
        self.deco(t_pc, DEC_BLOCK, &[]);
        for i in 0..count {
            self.mdeco(t_pc, i as u32, DEC_OFFSET, &[(i * 4) as u32]);
        }
        let t_ppc = self.alloc();
        Self::emit(
            &mut self.types,
            OP_TYPE_POINTER,
            &[t_ppc, SC_PUSH_CONSTANT, t_pc],
        );
        let t_pu32 = self.alloc();
        Self::emit(
            &mut self.types,
            OP_TYPE_POINTER,
            &[t_pu32, SC_PUSH_CONSTANT, t_u32],
        );
        let var = self.alloc();
        Self::emit(
            &mut self.types,
            OP_VARIABLE,
            &[t_ppc, var, SC_PUSH_CONSTANT],
        );
        (var, t_pu32)
    }

    pub(crate) fn ld_pc(&mut self, t_u32: u32, t_pu32: u32, var_pc: u32, idx_c: u32) -> u32 {
        let p = self.ac(t_pu32, &[var_pc, idx_c]);
        self.ld(t_u32, p)
    }

    pub(crate) fn build(self) -> Vec<u32> {
        let mut words = Vec::with_capacity(
            5 + self.caps.len()
                + self.exts.len()
                + self.ext_imports.len()
                + self.mem_model.len()
                + self.entry_points.len()
                + self.exec_modes.len()
                + self.decos.len()
                + self.types.len()
                + self.funcs.len(),
        );
        words.extend_from_slice(&[0x0723_0203, self.version, 0, self.id, 0]);
        for sec in [
            &self.caps,
            &self.exts,
            &self.ext_imports,
            &self.mem_model,
            &self.entry_points,
            &self.exec_modes,
            &self.decos,
            &self.types,
            &self.funcs,
        ] {
            words.extend_from_slice(sec);
        }
        words
    }

    /// Emit Abramowitz-Stegun `erf`-based GELU (max abs error < 1.5e-7).
    fn gelu(&mut self, glsl: u32, t_f32: u32, t_bool: u32, x: u32) -> u32 {
        let c_0 = self.cf32(t_f32, 0.0);
        let c_1 = self.cf32(t_f32, 1.0);
        let c_neg1 = self.cf32(t_f32, -1.0);
        let c_half = self.cf32(t_f32, 0.5);
        let c_inv_sqrt2 = self.cf32(t_f32, std::f32::consts::FRAC_1_SQRT_2);
        let c_neg_log2e = self.cf32(t_f32, -std::f32::consts::LOG2_E);
        let c_p = self.cf32(t_f32, 0.327_591_1);
        let c_a1 = self.cf32(t_f32, 0.254_829_6);
        let c_a2 = self.cf32(t_f32, -0.284_496_72);
        let c_a3 = self.cf32(t_f32, 1.421_413_8);
        let c_a4 = self.cf32(t_f32, -1.453_152_1);
        let c_a5 = self.cf32(t_f32, 1.061_405_4);

        let z = self.fmul(t_f32, x, c_inv_sqrt2);
        let az = self.ext_f(glsl, t_f32, GLSL_FABS, &[z]);
        let pt = self.fmul(t_f32, c_p, az);
        let den = self.fadd(t_f32, c_1, pt);
        let t = self.fdiv(t_f32, c_1, den);
        let mut poly = self.fmul(t_f32, c_a5, t);
        poly = self.fadd(t_f32, poly, c_a4);
        poly = self.fmul(t_f32, poly, t);
        poly = self.fadd(t_f32, poly, c_a3);
        poly = self.fmul(t_f32, poly, t);
        poly = self.fadd(t_f32, poly, c_a2);
        poly = self.fmul(t_f32, poly, t);
        poly = self.fadd(t_f32, poly, c_a1);
        poly = self.fmul(t_f32, poly, t);

        let z2 = self.fmul(t_f32, z, z);
        let ez = self.fmul(t_f32, z2, c_neg_log2e);
        let e = self.ext_f(glsl, t_f32, GLSL_EXP2, &[ez]);
        let pe = self.fmul(t_f32, poly, e);
        let y = self.fsub(t_f32, c_1, pe);
        let neg_y = self.fmul(t_f32, y, c_neg1);
        let pos = self.bin(OP_F_ORD_GREATER_THAN, t_bool, z, c_0);
        let erf_z = self.res(OP_SELECT, t_f32, &[pos, y, neg_y]);
        let one_plus = self.fadd(t_f32, c_1, erf_z);
        let half_x = self.fmul(t_f32, x, c_half);
        self.fmul(t_f32, half_x, one_plus)
    }

    /// Emit `tanh(x)` clamped safely via `exp2`.
    fn tanh(&mut self, glsl: u32, t_f32: u32, t_bool: u32, x: u32) -> u32 {
        let c_0 = self.cf32(t_f32, 0.0);
        let c_1 = self.cf32(t_f32, 1.0);
        let c_neg1 = self.cf32(t_f32, -1.0);
        let c_neg2l = self.cf32(t_f32, -2.0 * std::f32::consts::LOG2_E);
        let c_lo = self.cf32(t_f32, -40.0);
        let ax = self.ext_f(glsl, t_f32, GLSL_FABS, &[x]);
        let arg = self.fmul(t_f32, ax, c_neg2l);
        let clamped = self.ext_f(glsl, t_f32, GLSL_FMAX, &[arg, c_lo]);
        let e = self.ext_f(glsl, t_f32, GLSL_EXP2, &[clamped]);
        let num = self.fsub(t_f32, c_1, e);
        let den = self.fadd(t_f32, c_1, e);
        let r = self.fdiv(t_f32, num, den);
        let nr = self.fmul(t_f32, r, c_neg1);
        let pos = self.bin(OP_F_ORD_GREATER_THAN, t_bool, x, c_0);
        self.res(OP_SELECT, t_f32, &[pos, r, nr])
    }

    pub(crate) fn barrier_wg(&mut self, t_u32: u32) {
        let c_wg = self.cu32(t_u32, 2);
        let c_sem = self.cu32(t_u32, BARRIER_WORKGROUP_SEM);
        self.op_f(OP_CONTROL_BARRIER, &[c_wg, c_wg, c_sem]);
    }
}

/// Emit `VK_KHR_cooperative_matrix` 64×64×32 FP16×FP16+FP32→FP32 GEMM with
/// single-barrier `Cs[64*64]` epilogue (26 KB LDS).
/// When `w8_packed == true`, binding 0 holds `u32[]` (4 signed `i8` bytes per
/// word) and weights are sign-extended to `vec4<f16>` in registers before LDS store.
/// Push constants (10 or 11 × u32):
/// `[0]=M_pad, [1]=real_M, [2]=N, [3]=K, [4]=off_a16_v4, [5]=off_b,
///  [6]=off_scale, [7]=off_bias, [8]=off_out_f32, [9]=off_out_f16_v4,
///  [10]=off_res_f32 (only when `fuse_residual`)`.
pub(super) fn emit_gemm_coop_f16(
    fuse_gelu: bool,
    fuse_residual: bool,
    out_f16: bool,
    w8_packed: bool,
) -> Vec<u32> {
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
    let glsl = s.import_glsl();
    s.mem_model(3); // Vulkan

    let t_void = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_VOID, &[t_void]);
    let t_fn = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_FUNCTION, &[t_fn, t_void]);
    let t_bool = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_BOOL, &[t_bool]);
    let t_u32 = s.alloc();
    Spv::emit(&mut s.types, OP_TYPE_INT, &[t_u32, 32, 0]);
    let t_i32 = if w8_packed {
        let id = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_INT, &[id, 32, 1]);
        id
    } else {
        0
    };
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
    let c_15 = s.cu32(t_u32, 15);
    let c_16 = s.cu32(t_u32, 16);
    let c_24 = if w8_packed { s.cu32(t_u32, 24) } else { 0 };
    let c_64 = s.cu32(t_u32, 64);
    let c_f0 = s.cf32(t_f32, 0.0);
    let c_lds_a_len = s.cu32(t_u32, 64 * 10);
    let c_lds_b_len = s.cu32(t_u32, 64 * 10);
    let c_lds_c_len = s.cu32(t_u32, 64 * 64);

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

    let (v_w, t_pw_sb) = if w8_packed {
        s.storage_buf(t_u32, 4, 0)
    } else {
        s.storage_buf(t_vf16_4, 8, 0)
    };
    let (v_params, t_pf32_sb) = s.storage_buf(t_f32, 4, 1);
    let (v_act32, _) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, t_pv4_sb) = s.storage_buf(t_vf16_4, 8, 4);
    let (v_meta, t_pu32_sb) = s.storage_buf(t_u32, 4, 5);
    let pc_count = if fuse_residual { 11 } else { 10 };
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, pc_count);

    // Single-barrier LDS:
    //   As[64*10] (5 KB) + Bs[64*10] (5 KB) + Cs[64*64] (16 KB) = 26 KB
    let (v_as, t_pv4_wg) = s.wg_array(t_vf16_4, c_lds_a_len);
    let (v_bs, _) = s.wg_array(t_vf16_4, c_lds_b_len);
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

    let r_m_meta_idx = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_real_m = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, r_m_meta_idx);
    let r_n = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_k = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_off_a = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_off_b = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let r_off_scale = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_6);
    let r_off_bias = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_7);
    let r_off_out32 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_8);
    let r_off_out16 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_9);
    let r_off_res = if fuse_residual {
        s.ld_pc(t_u32, t_pu32_pc, v_pc, c_10)
    } else {
        0
    };

    let r_k4 = s.shr(t_u32, r_k, c_2);
    let r_n4 = s.shr(t_u32, r_n, c_2);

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

    // K is a positive multiple of 32. Prime one tile, then carry the next
    // panel in registers while the subgroups multiply the current one.
    // All offsets below count groups of four elements (4xf16 or 4xi8).
    let b_reg_ty = if w8_packed { t_u32 } else { t_vf16_4 };
    let load = |s: &mut Spv, k4| {
        let mut panel = [(0, 0, 0); 4];
        for (r, item) in panel.iter_mut().enumerate() {
            let rc = s.cu32(t_u32, (r as u32) * 16);
            let rr = s.iadd(t_u32, row0, rc);
            let l0 = s.imul(t_u32, rr, c_10);
            let lds_off = s.iadd(t_u32, l0, col4);
            let gm = s.iadd(t_u32, tile_m, rr);
            let ga0 = s.imul(t_u32, gm, r_k4);
            let ga1 = s.iadd(t_u32, ga0, k4);
            let ga2 = s.iadd(t_u32, ga1, col4);
            let ga_idx = s.iadd(t_u32, ga2, r_off_a);
            let val_a = s.ld_sb(t_vf16_4, t_pv4_sb, v_act16, c_0, ga_idx);

            let gn = s.iadd(t_u32, tile_n, rr);
            let gb0 = s.imul(t_u32, gn, r_k4);
            let gb1 = s.iadd(t_u32, gb0, k4);
            let gb2 = s.iadd(t_u32, gb1, col4);
            let gb_idx = s.iadd(t_u32, gb2, r_off_b);
            let val_b = s.ld_sb(b_reg_ty, t_pw_sb, v_w, c_0, gb_idx);
            *item = (lds_off, val_a, val_b);
        }
        panel
    };
    let first = load(&mut s, c_0);
    let regs = std::array::from_fn::<_, 4, _>(|_| [s.alloc(), s.alloc()]);
    let next_regs = std::array::from_fn::<_, 4, _>(|_| [s.alloc(), s.alloc()]);

    let lbl_hdr = s.alloc();
    let lbl_body = s.alloc();
    let lbl_cont = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_BRANCH, &[lbl_hdr]);

    s.op_f(OP_LABEL, &[lbl_hdr]);
    let phi_k4 = s.alloc();
    let phi_c = [[s.alloc(), s.alloc()], [s.alloc(), s.alloc()]];
    let k4_next = s.alloc();
    let c_next = [[s.alloc(), s.alloc()], [s.alloc(), s.alloc()]];
    s.op_f(OP_PHI, &[t_u32, phi_k4, c_0, lbl_entry, k4_next, lbl_cont]);
    for mi in 0..2 {
        for ni in 0..2 {
            s.op_f(
                OP_PHI,
                &[
                    t_mat_c,
                    phi_c[mi][ni],
                    c_mat_c0,
                    lbl_entry,
                    c_next[mi][ni],
                    lbl_cont,
                ],
            );
        }
    }
    for r in 0..4 {
        s.op_f(
            OP_PHI,
            &[
                t_vf16_4,
                regs[r][0],
                first[r].1,
                lbl_entry,
                next_regs[r][0],
                lbl_cont,
            ],
        );
        s.op_f(
            OP_PHI,
            &[
                b_reg_ty,
                regs[r][1],
                first[r].2,
                lbl_entry,
                next_regs[r][1],
                lbl_cont,
            ],
        );
    }
    let cond = s.ult(t_bool, phi_k4, r_k4);
    s.op_f(OP_LOOP_MERGE, &[lbl_end, lbl_cont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[cond, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    for (r, [av, bv]) in regs.into_iter().enumerate() {
        let off = first[r].0;
        s.st_wg(t_pv4_wg, v_as, off, av);
        let bv_f16 = if w8_packed {
            let word_i = s.res(OP_BITCAST, t_i32, &[bv]);
            let b0 = s.res(OP_BITFIELD_S_EXTRACT, t_i32, &[word_i, c_0, c_8]);
            let b1 = s.res(OP_BITFIELD_S_EXTRACT, t_i32, &[word_i, c_8, c_8]);
            let b2 = s.res(OP_BITFIELD_S_EXTRACT, t_i32, &[word_i, c_16, c_8]);
            let b3 = s.res(OP_BITFIELD_S_EXTRACT, t_i32, &[word_i, c_24, c_8]);
            let h0 = s.res(OP_CONVERT_STOF, t_f16, &[b0]);
            let h1 = s.res(OP_CONVERT_STOF, t_f16, &[b1]);
            let h2 = s.res(OP_CONVERT_STOF, t_f16, &[b2]);
            let h3 = s.res(OP_CONVERT_STOF, t_f16, &[b3]);
            s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &[h0, h1, h2, h3])
        } else {
            bv
        };
        s.st_wg(t_pv4_wg, v_bs, off, bv_f16);
    }
    s.barrier_wg(t_u32);
    // The unused prefetch on the last iteration must also be in bounds.
    // Redirect it to tile zero so every lane can follow the same path.
    let next = s.iadd(t_u32, phi_k4, c_8);
    let valid = s.ult(t_bool, next, r_k4);
    let safe = s.res(OP_SELECT, t_u32, &[valid, next, c_0]);
    for (r, (_, a, b)) in load(&mut s, safe).into_iter().enumerate() {
        s.op_f(OP_COPY_OBJECT, &[t_vf16_4, next_regs[r][0], a]);
        s.op_f(OP_COPY_OBJECT, &[b_reg_ty, next_regs[r][1], b]);
    }
    let mut cur_c = phi_c;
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
        // The final pair is in registers; no later instruction reads these
        // shared panels. Allow the next stores as soon as that holds on all subgroups.
        if ki == 1 {
            s.barrier_wg(t_u32);
        }
        let nxt = if ki == 1 {
            c_next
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
    s.op_f(OP_BRANCH, &[lbl_cont]);

    s.op_f(OP_LABEL, &[lbl_cont]);
    s.op_f(OP_IADD, &[t_u32, k4_next, phi_k4, c_8]);
    s.op_f(OP_BRANCH, &[lbl_hdr]);

    s.op_f(OP_LABEL, &[lbl_end]);
    let final_c = phi_c;

    // Single-barrier epilogue: store all 4x 16x16 f32 tiles into Cs[64*64] (stride 64).
    for (mi, row_c) in final_c.iter().enumerate() {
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

    let n4_base = s.shr(t_u32, tile_n, c_2);
    let c_vf16_0 = if out_f16 {
        let id = s.alloc();
        Spv::emit(&mut s.types, OP_CONSTANT_NULL, &[t_vf16_4, id]);
        id
    } else {
        0
    };
    // Put both the hoisted scale/bias loads and the entire `it in 0..8` store
    // loop inside `if (in_n)` so every hoisted SSA value strictly dominates its
    // uses (SPIR-V CFG dominance).
    let base_lc4 = s.band(t_u32, tid, c_15);
    let base_lc0 = s.shl(t_u32, base_lc4, c_2);
    let base_col0 = s.iadd(t_u32, tile_n, base_lc0);
    let in_n = s.ult(t_bool, base_col0, r_n);
    let lbl_in_n = s.alloc();
    let lbl_in_n_end = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_in_n_end, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[in_n, lbl_in_n, lbl_in_n_end]);
    s.op_f(OP_LABEL, &[lbl_in_n]);

    let mut scales_hoisted = [c_f0; 4];
    let mut biases_hoisted = [c_f0; 4];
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
    let dst_c4 = if out_f16 {
        s.iadd(t_u32, n4_base, base_lc4)
    } else {
        0
    };
    for it in 0..8u32 {
        let idx4 = if it == 0 {
            tid
        } else {
            let off_it = s.cu32(t_u32, it * 128);
            s.iadd(t_u32, tid, off_it)
        };
        let lr = s.shr(t_u32, idx4, c_4);
        let row = s.iadd(t_u32, tile_m, lr);
        let in_m = s.ult(t_bool, row, r_real_m);

        if out_f16 {
            let dst_r = s.imul(t_u32, row, r_n4);
            let rc4 = s.iadd(t_u32, dst_r, dst_c4);
            let dst_off = s.iadd(t_u32, r_off_out16, rc4);
            let lbl_store = s.alloc();
            let lbl_zero = s.alloc();
            let lbl_after = s.alloc();
            s.op_f(OP_SELECTION_MERGE, &[lbl_after, 0]);
            s.op_f(OP_BRANCH_CONDITIONAL, &[in_m, lbl_store, lbl_zero]);

            s.op_f(OP_LABEL, &[lbl_store]);
            let cs_r = s.shl(t_u32, lr, c_6);
            let cs_base = s.iadd(t_u32, cs_r, base_lc0);
            let mut hs = [0u32; 4];
            for k in 0..4u32 {
                let ck = if k == 0 {
                    cs_base
                } else {
                    let kc = s.cu32(t_u32, k);
                    s.iadd(t_u32, cs_base, kc)
                };
                let acc = s.ld_wg(t_f32, t_pf32_wg, v_cs, ck);
                let scaled = s.fmul(t_f32, acc, scales_hoisted[k as usize]);
                let mut v = s.fadd(t_f32, scaled, biases_hoisted[k as usize]);
                if fuse_gelu {
                    v = s.gelu(glsl, t_f32, t_bool, v);
                }
                hs[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, v);
            }
            let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
            s.st_sb(t_pv4_sb, v_act16, c_0, dst_off, hv);
            s.op_f(OP_BRANCH, &[lbl_after]);

            // Keep padded `act16` rows zeroed without running GELU on garbage accumulators.
            s.op_f(OP_LABEL, &[lbl_zero]);
            s.st_sb(t_pv4_sb, v_act16, c_0, dst_off, c_vf16_0);
            s.op_f(OP_BRANCH, &[lbl_after]);

            s.op_f(OP_LABEL, &[lbl_after]);
        } else {
            let lbl_store = s.alloc();
            let lbl_after = s.alloc();
            s.op_f(OP_SELECTION_MERGE, &[lbl_after, 0]);
            s.op_f(OP_BRANCH_CONDITIONAL, &[in_m, lbl_store, lbl_after]);

            s.op_f(OP_LABEL, &[lbl_store]);
            let cs_r = s.shl(t_u32, lr, c_6);
            let cs_base = s.iadd(t_u32, cs_r, base_lc0);
            let dst_r = s.imul(t_u32, row, r_n);
            let rcol = s.iadd(t_u32, dst_r, base_col0);
            let dst_base = s.iadd(t_u32, r_off_out32, rcol);
            let res_base = if fuse_residual {
                s.iadd(t_u32, r_off_res, rcol)
            } else {
                0
            };
            for k in 0..4u32 {
                let ck = if k == 0 {
                    cs_base
                } else {
                    let kc = s.cu32(t_u32, k);
                    s.iadd(t_u32, cs_base, kc)
                };
                let acc = s.ld_wg(t_f32, t_pf32_wg, v_cs, ck);
                let scaled = s.fmul(t_f32, acc, scales_hoisted[k as usize]);
                let mut v = s.fadd(t_f32, scaled, biases_hoisted[k as usize]);
                if fuse_gelu {
                    v = s.gelu(glsl, t_f32, t_bool, v);
                }
                if fuse_residual {
                    let ri = if k == 0 {
                        res_base
                    } else {
                        let kc = s.cu32(t_u32, k);
                        s.iadd(t_u32, res_base, kc)
                    };
                    let rv = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, ri);
                    v = s.fadd(t_f32, v, rv);
                }
                let off = if k == 0 {
                    dst_base
                } else {
                    let kc = s.cu32(t_u32, k);
                    s.iadd(t_u32, dst_base, kc)
                };
                s.st_sb(t_pf32_sb, v_act32, c_0, off, v);
            }
            s.op_f(OP_BRANCH, &[lbl_after]);
            s.op_f(OP_LABEL, &[lbl_after]);
        }
    }
    s.op_f(OP_BRANCH, &[lbl_in_n_end]);
    s.op_f(OP_LABEL, &[lbl_in_n_end]);

    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Universal Vulkan 1.1 FP32 tiled GEMM (`BM=64, BN=64, BK=16`, workgroup `(16,16,1)`).
/// Push constants (8 or 9 × u32):
/// `[0]=M, [1]=N, [2]=K, [3]=off_a_f32, [4]=off_b_f32, [5]=off_scale, [6]=off_bias,
///  [7]=off_out_f32, [8]=off_res_f32 (only when `fuse_residual`)`.
pub(super) fn emit_gemm_f32_tiled(
    fuse_gelu: bool,
    fuse_residual: bool,
    fuse_tanh: bool,
    out_to_d2h: bool,
) -> Vec<u32> {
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
    let c_6 = s.cu32(t_u32, 6);
    let c_7 = s.cu32(t_u32, 7);
    let c_8 = if fuse_residual { s.cu32(t_u32, 8) } else { 0 };
    let c_15 = s.cu32(t_u32, 15);
    let c_16 = s.cu32(t_u32, 16);
    let c_64 = s.cu32(t_u32, 64);
    let c_f0 = s.cf32(t_f32, 0.0);
    let c_lds_len = s.cu32(t_u32, 64 * 16);

    let (v_params, t_pf32_sb) = s.storage_buf(t_f32, 4, 1);
    let (v_act32, _) = s.storage_buf(t_f32, 4, 3);
    let (v_meta, t_pu32_sb) = s.storage_buf(t_u32, 4, 5);
    let (v_out, _) = s.storage_buf(t_f32, 4, 6);
    let v_dst = if out_to_d2h { v_out } else { v_act32 };
    let pc_count = if fuse_residual { 9 } else { 8 };
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, pc_count);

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

    let r_m_meta_idx = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_m = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, r_m_meta_idx);
    let r_n = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_k = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_off_a = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_off_b = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_off_scale = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let r_off_bias = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_6);
    let r_off_out = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_7);
    let r_off_res = if fuse_residual {
        s.ld_pc(t_u32, t_pu32_pc, v_pc, c_8)
    } else {
        0
    };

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

    let lbl_hdr = s.alloc();
    let lbl_body = s.alloc();
    let lbl_cont = s.alloc();
    let lbl_end = s.alloc();
    s.op_f(OP_BRANCH, &[lbl_hdr]);

    s.op_f(OP_LABEL, &[lbl_hdr]);
    let phi_k = s.alloc();
    let k_next = s.alloc();
    s.op_f(OP_PHI, &[t_u32, phi_k, c_0, lbl_entry, k_next, lbl_cont]);
    let phi_acc = [
        [s.alloc(), s.alloc(), s.alloc(), s.alloc()],
        [s.alloc(), s.alloc(), s.alloc(), s.alloc()],
        [s.alloc(), s.alloc(), s.alloc(), s.alloc()],
        [s.alloc(), s.alloc(), s.alloc(), s.alloc()],
    ];
    let acc_next = [
        [s.alloc(), s.alloc(), s.alloc(), s.alloc()],
        [s.alloc(), s.alloc(), s.alloc(), s.alloc()],
        [s.alloc(), s.alloc(), s.alloc(), s.alloc()],
        [s.alloc(), s.alloc(), s.alloc(), s.alloc()],
    ];
    for r in 0..4 {
        for c in 0..4 {
            s.op_f(
                OP_PHI,
                &[
                    t_f32,
                    phi_acc[r][c],
                    c_f0,
                    lbl_entry,
                    acc_next[r][c],
                    lbl_cont,
                ],
            );
        }
    }
    let cond = s.ult(t_bool, phi_k, r_k);
    s.op_f(OP_LOOP_MERGE, &[lbl_end, lbl_cont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[cond, lbl_body, lbl_end]);

    s.op_f(OP_LABEL, &[lbl_body]);
    let gk = s.iadd(t_u32, phi_k, l_col);
    let in_k = s.ult(t_bool, gk, r_k);
    for i in 0..4u32 {
        let rc = s.cu32(t_u32, i * 16);
        let lr = s.iadd(t_u32, l_row0, rc);
        let lr16 = s.imul(t_u32, lr, c_16);
        let lds_idx = s.iadd(t_u32, lr16, l_col);

        let gm = s.iadd(t_u32, tile_m, lr);
        let gm_ok = s.ult(t_bool, gm, r_m);
        let in_m = s.bin(OP_LOGICAL_AND, t_bool, gm_ok, in_k);
        let gmk = s.imul(t_u32, gm, r_k);
        let gmgk = s.iadd(t_u32, gmk, gk);
        let a_phi = cond_load_f32(
            &mut s, t_u32, t_f32, t_bool, t_pf32_sb, v_act32, c_0, in_m, r_off_a, gmgk, c_f0,
        );
        s.st_wg(t_pf32_wg, v_as, lds_idx, a_phi);

        let gn = s.iadd(t_u32, tile_n, lr);
        let gn_ok = s.ult(t_bool, gn, r_n);
        let in_n = s.bin(OP_LOGICAL_AND, t_bool, gn_ok, in_k);
        let gnk = s.imul(t_u32, gn, r_k);
        let gngk = s.iadd(t_u32, gnk, gk);
        let b_phi = cond_load_f32(
            &mut s, t_u32, t_f32, t_bool, t_pf32_sb, v_params, c_0, in_n, r_off_b, gngk, c_f0,
        );
        // Transpose Bs to [16, 64] in LDS so varying tx reads stride-1 (0 bank conflicts).
        let kc64 = s.shl(t_u32, l_col, c_6);
        let b_lds_idx = s.iadd(t_u32, kc64, lr);
        s.st_wg(t_pf32_wg, v_bs, b_lds_idx, b_phi);
    }
    s.barrier_wg(t_u32);

    let mut cur = phi_acc;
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
            acc_next
        } else {
            [
                [s.alloc(), s.alloc(), s.alloc(), s.alloc()],
                [s.alloc(), s.alloc(), s.alloc(), s.alloc()],
                [s.alloc(), s.alloc(), s.alloc(), s.alloc()],
                [s.alloc(), s.alloc(), s.alloc(), s.alloc()],
            ]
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
    s.op_f(OP_BRANCH, &[lbl_cont]);

    s.op_f(OP_LABEL, &[lbl_cont]);
    s.op_f(OP_IADD, &[t_u32, k_next, phi_k, c_16]);
    s.op_f(OP_BRANCH, &[lbl_hdr]);

    s.op_f(OP_LABEL, &[lbl_end]);
    // Hoist scale/bias loads outside `r in 0..4` (4x fewer Params reads).
    for c in 0..4u32 {
        let cc = s.cu32(t_u32, c * 16);
        let txc = s.iadd(t_u32, tx, cc);
        let col = s.iadd(t_u32, tile_n, txc);
        let in_n = s.ult(t_bool, col, r_n);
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
            let in_m = s.ult(t_bool, row, r_m);
            let lbl_st = s.alloc();
            let lbl_af = s.alloc();
            s.op_f(OP_SELECTION_MERGE, &[lbl_af, 0]);
            s.op_f(OP_BRANCH_CONDITIONAL, &[in_m, lbl_st, lbl_af]);
            s.op_f(OP_LABEL, &[lbl_st]);
            let sc = s.fmul(t_f32, phi_acc[r as usize][c as usize], scale);
            let mut v = s.fadd(t_f32, sc, bias);
            if fuse_gelu {
                v = s.gelu(glsl, t_f32, t_bool, v);
            } else if fuse_tanh {
                v = s.tanh(glsl, t_f32, t_bool, v);
            }
            let rn = s.imul(t_u32, row, r_n);
            let rnc = s.iadd(t_u32, rn, col);
            if fuse_residual {
                let ri = s.iadd(t_u32, r_off_res, rnc);
                let rv = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, ri);
                v = s.fadd(t_f32, v, rv);
            }
            let out_off = s.iadd(t_u32, r_off_out, rnc);
            s.st_sb(t_pf32_sb, v_dst, c_0, out_off, v);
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

/// Embedding + LayerNorm (+ optional FP16 vec4 output).
/// Workgroup `(64, 1, 1)`, Grid `(M_pad, 1, 1)`.
/// Push constants (15 × u32):
/// `[0]=T, [1]=D, [2]=off_pos, [3]=off_kind, [4]=off_ln_w, [5]=off_ln_b, [6]=eps_bits,
///  [7]=off_hidden, [8]=off_act16_v4, [9]=word_zero, [10]=word_scale_bits,
///  [11]=meta_word_ids, [12]=meta_pos_ids, [13]=meta_type_ids, [14]=M_pad`.
pub(super) fn emit_embed_layernorm(
    quantized_word: bool,
    write_f16: bool,
    subgroup_reduce: bool,
) -> Vec<u32> {
    let mut s = Spv::new(if write_f16 || subgroup_reduce {
        0x0001_0600
    } else {
        0x0001_0300
    });
    s.cap(CAP_SHADER);
    if subgroup_reduce {
        s.cap(CAP_GROUP_NON_UNIFORM);
        s.cap(CAP_GROUP_NON_UNIFORM_ARITHMETIC);
    }
    if write_f16 {
        s.cap(CAP_FLOAT16);
        s.cap(CAP_STORAGE_BUFFER_16BIT);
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
    let (t_f16, t_vf16_4) = if write_f16 {
        let h = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[h, 16]);
        let hv = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[hv, h, 4]);
        (h, hv)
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
    let c_10 = s.cu32(t_u32, 10);
    let c_11 = s.cu32(t_u32, 11);
    let c_12 = s.cu32(t_u32, 12);
    let c_13 = s.cu32(t_u32, 13);
    let c_64 = s.cu32(t_u32, 64);
    let c_ff = s.cu32(t_u32, 0xFF);
    let c_f0 = s.cf32(t_f32, 0.0);
    let c_lds_len = s.cu32(t_u32, 1024);

    let (v_params, t_pf32_sb) = s.storage_buf(t_f32, 4, 1);
    let (v_word, t_pu32_sb) = s.storage_buf(t_u32, 4, 2);
    let (v_act32, _) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, t_pv4_sb) = if write_f16 {
        s.storage_buf(t_vf16_4, 8, 4)
    } else {
        (0, 0)
    };
    let (v_meta, _) = s.storage_buf(t_u32, 4, 5);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 15);

    let (v_lds, t_pf32_wg) = s.wg_array(t_f32, c_lds_len);
    let (v_red, _) = s.wg_array(t_f32, c_64);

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

    let r_t = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_0);
    let r_d = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_off_pos = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_off_kind = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_off_lnw = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_off_lnb = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let eps_u = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_6);
    let r_eps = s.res(OP_BITCAST, t_f32, &[eps_u]);
    let r_off_hid = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_7);
    let r_off_a16 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_8);
    let wz_u = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_9);
    let r_wzero = s.res(OP_CONVERT_UTOF, t_f32, &[wz_u]);
    let ws_u = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_10);
    let r_wscale = s.res(OP_BITCAST, t_f32, &[ws_u]);
    let r_mword_idx = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_11);
    let r_mword = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, r_mword_idx);
    let r_mpos_idx = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_12);
    let r_mpos = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, r_mpos_idx);
    let r_mtype_idx = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_13);
    let r_mtype = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, r_mtype_idx);

    let wg = s.ld(t_vu3, v_wg);
    let tok = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 0]);
    let tid = s.ld(t_u32, v_li);
    let d4 = s.shr(t_u32, r_d, c_2);
    let is_real = s.ult(t_bool, tok, r_t);

    let lbl_real = s.alloc();
    let lbl_pad = s.alloc();
    let lbl_done = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_done, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[is_real, lbl_real, lbl_pad]);

    s.op_f(OP_LABEL, &[lbl_pad]);
    if write_f16 {
        let h0 = s.res(OP_FCONVERT, t_f16, &[c_f0]);
        let hv0 = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &[h0, h0, h0, h0]);
        let td4 = s.imul(t_u32, tok, d4);
        let base16 = s.iadd(t_u32, r_off_a16, td4);
        emit_for_step(&mut s, t_u32, t_bool, tid, d4, c_64, |s, j4| {
            let off = s.iadd(t_u32, base16, j4);
            s.st_sb(t_pv4_sb, v_act16, c_0, off, hv0);
        });
    }
    s.op_f(OP_BRANCH, &[lbl_done]);

    s.op_f(OP_LABEL, &[lbl_real]);
    let mw_i = s.iadd(t_u32, r_mword, tok);
    let wid = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, mw_i);
    let mp_i = s.iadd(t_u32, r_mpos, tok);
    let pid = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, mp_i);
    let mt_i = s.iadd(t_u32, r_mtype, tok);
    let kid = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, mt_i);
    let w_base = s.imul(t_u32, wid, r_d);
    let pd = s.imul(t_u32, pid, r_d);
    let p_base = s.iadd(t_u32, r_off_pos, pd);
    let kd = s.imul(t_u32, kid, r_d);
    let k_base = s.iadd(t_u32, r_off_kind, kd);

    let partial_sum = emit_for_step_accum(
        &mut s,
        t_u32,
        t_f32,
        t_bool,
        tid,
        r_d,
        c_64,
        c_f0,
        |s, j, acc| {
            let w_val = if quantized_word {
                let bidx = s.iadd(t_u32, w_base, j);
                let uidx = s.shr(t_u32, bidx, c_2);
                let rem = s.band(t_u32, bidx, c_3);
                let sh = s.shl(t_u32, rem, c_3);
                let word = s.ld_sb(t_u32, t_pu32_sb, v_word, c_0, uidx);
                let shifted = s.shr(t_u32, word, sh);
                let byte = s.band(t_u32, shifted, c_ff);
                let bf = s.res(OP_CONVERT_UTOF, t_f32, &[byte]);
                let diff = s.fsub(t_f32, bf, r_wzero);
                s.fmul(t_f32, diff, r_wscale)
            } else {
                let idx = s.iadd(t_u32, w_base, j);
                let bits = s.ld_sb(t_u32, t_pu32_sb, v_word, c_0, idx);
                s.res(OP_BITCAST, t_f32, &[bits])
            };
            let pi = s.iadd(t_u32, p_base, j);
            let pv = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, pi);
            let ki = s.iadd(t_u32, k_base, j);
            let kv = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, ki);
            let wp = s.fadd(t_f32, w_val, pv);
            let v = s.fadd(t_f32, wp, kv);
            s.st_wg(t_pf32_wg, v_lds, j, v);
            s.fadd(t_f32, acc, v)
        },
    );

    let sum_all = emit_wg_reduce_sum(
        &mut s,
        t_u32,
        t_f32,
        t_bool,
        t_pf32_wg,
        v_red,
        tid,
        partial_sum,
        subgroup_reduce,
    );
    let d_f = s.res(OP_CONVERT_UTOF, t_f32, &[r_d]);
    let mean = s.fdiv(t_f32, sum_all, d_f);

    let partial_var = emit_for_step_accum(
        &mut s,
        t_u32,
        t_f32,
        t_bool,
        tid,
        r_d,
        c_64,
        c_f0,
        |s, j, acc| {
            let v = s.ld_wg(t_f32, t_pf32_wg, v_lds, j);
            let diff = s.fsub(t_f32, v, mean);
            let sq = s.fmul(t_f32, diff, diff);
            s.fadd(t_f32, acc, sq)
        },
    );
    let var_sum = emit_wg_reduce_sum(
        &mut s,
        t_u32,
        t_f32,
        t_bool,
        t_pf32_wg,
        v_red,
        tid,
        partial_var,
        subgroup_reduce,
    );
    let var = s.fdiv(t_f32, var_sum, d_f);
    let var_eps = s.fadd(t_f32, var, r_eps);
    let inv_std = s.ext_f(glsl, t_f32, GLSL_INVERSE_SQRT, &[var_eps]);

    let tok_d = s.imul(t_u32, tok, r_d);
    let hid_base = s.iadd(t_u32, r_off_hid, tok_d);
    emit_for_step(&mut s, t_u32, t_bool, tid, r_d, c_64, |s, j| {
        let v = s.ld_wg(t_f32, t_pf32_wg, v_lds, j);
        let wi = s.iadd(t_u32, r_off_lnw, j);
        let w = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, wi);
        let bi = s.iadd(t_u32, r_off_lnb, j);
        let b = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, bi);
        let centered = s.fsub(t_f32, v, mean);
        let norm = s.fmul(t_f32, centered, inv_std);
        let scaled = s.fmul(t_f32, norm, w);
        let out = s.fadd(t_f32, scaled, b);
        let hi = s.iadd(t_u32, hid_base, j);
        s.st_sb(t_pf32_sb, v_act32, c_0, hi, out);
        if write_f16 {
            s.st_wg(t_pf32_wg, v_lds, j, out);
        }
    });
    if write_f16 {
        s.barrier_wg(t_u32);
        let td4 = s.imul(t_u32, tok, d4);
        let base16 = s.iadd(t_u32, r_off_a16, td4);
        emit_for_step(&mut s, t_u32, t_bool, tid, d4, c_64, |s, j4| {
            let j0 = s.shl(t_u32, j4, c_2);
            let mut hs = [0u32; 4];
            for k in 0..4u32 {
                let jk = if k == 0 {
                    j0
                } else {
                    let kc = s.cu32(t_u32, k);
                    s.iadd(t_u32, j0, kc)
                };
                let f = s.ld_wg(t_f32, t_pf32_wg, v_lds, jk);
                hs[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, f);
            }
            let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
            let off = s.iadd(t_u32, base16, j4);
            s.st_sb(t_pv4_sb, v_act16, c_0, off, hv);
        });
    }
    s.op_f(OP_BRANCH, &[lbl_done]);

    s.op_f(OP_LABEL, &[lbl_done]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Residual + LayerNorm (+ optional FP16 vec4 output).
/// Workgroup `(64, 1, 1)`, Grid `(M_pad, 1, 1)`.
/// Push constants (10 × u32):
/// `[0]=real_M, [1]=M_pad, [2]=D, [3]=off_y, [4]=off_x, [5]=off_dst, [6]=off_dst16_v4,
///  [7]=off_ln_w, [8]=off_ln_b, [9]=eps_bits`.
pub(super) fn emit_residual_layernorm(
    write_f16: bool,
    subgroup_reduce: bool,
    has_residual: bool,
) -> Vec<u32> {
    let mut s = Spv::new(if write_f16 || subgroup_reduce {
        0x0001_0600
    } else {
        0x0001_0300
    });
    s.cap(CAP_SHADER);
    if subgroup_reduce {
        s.cap(CAP_GROUP_NON_UNIFORM);
        s.cap(CAP_GROUP_NON_UNIFORM_ARITHMETIC);
    }
    if write_f16 {
        s.cap(CAP_FLOAT16);
        s.cap(CAP_STORAGE_BUFFER_16BIT);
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
    let (t_f16, t_vf16_4) = if write_f16 {
        let h = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[h, 16]);
        let hv = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[hv, h, 4]);
        (h, hv)
    } else {
        (0, 0)
    };

    let c_0 = s.cu32(t_u32, 0);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_4 = s.cu32(t_u32, 4);
    let c_5 = s.cu32(t_u32, 5);
    let c_6 = s.cu32(t_u32, 6);
    let c_7 = s.cu32(t_u32, 7);
    let c_8 = s.cu32(t_u32, 8);
    let c_9 = s.cu32(t_u32, 9);
    let c_64 = s.cu32(t_u32, 64);
    let c_f0 = s.cf32(t_f32, 0.0);
    let c_lds_len = s.cu32(t_u32, 1024);

    let (v_params, t_pf32_sb) = s.storage_buf(t_f32, 4, 1);
    let (v_act32, _) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, t_pv4_sb) = if write_f16 {
        s.storage_buf(t_vf16_4, 8, 4)
    } else {
        (0, 0)
    };
    let (v_meta, t_pu32_sb) = s.storage_buf(t_u32, 4, 5);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 10);

    let (v_lds, t_pf32_wg) = s.wg_array(t_f32, c_lds_len);
    let (v_red, _) = s.wg_array(t_f32, c_64);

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

    let r_m_meta_idx = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_0);
    let r_m = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, r_m_meta_idx);
    let r_d = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_off_y = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_off_x = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_off_dst = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let r_off_d16 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_6);
    let r_off_lnw = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_7);
    let r_off_lnb = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_8);
    let eps_u = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_9);
    let r_eps = s.res(OP_BITCAST, t_f32, &[eps_u]);

    let wg = s.ld(t_vu3, v_wg);
    let row = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 0]);
    let tid = s.ld(t_u32, v_li);
    let d4 = s.shr(t_u32, r_d, c_2);
    let is_real = s.ult(t_bool, row, r_m);

    let lbl_real = s.alloc();
    let lbl_pad = s.alloc();
    let lbl_done = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_done, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[is_real, lbl_real, lbl_pad]);

    s.op_f(OP_LABEL, &[lbl_pad]);
    if write_f16 {
        let h0 = s.res(OP_FCONVERT, t_f16, &[c_f0]);
        let hv0 = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &[h0, h0, h0, h0]);
        let rd4 = s.imul(t_u32, row, d4);
        let base16 = s.iadd(t_u32, r_off_d16, rd4);
        emit_for_step(&mut s, t_u32, t_bool, tid, d4, c_64, |s, j4| {
            let off = s.iadd(t_u32, base16, j4);
            s.st_sb(t_pv4_sb, v_act16, c_0, off, hv0);
        });
    }
    s.op_f(OP_BRANCH, &[lbl_done]);

    s.op_f(OP_LABEL, &[lbl_real]);
    let row_off = s.imul(t_u32, row, r_d);
    let yb = s.iadd(t_u32, r_off_y, row_off);
    let xb = s.iadd(t_u32, r_off_x, row_off);
    let db = s.iadd(t_u32, r_off_dst, row_off);

    let partial_sum = emit_for_step_accum(
        &mut s,
        t_u32,
        t_f32,
        t_bool,
        tid,
        r_d,
        c_64,
        c_f0,
        |s, j, acc| {
            let yi = s.iadd(t_u32, yb, j);
            let yv = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, yi);
            let v = if has_residual {
                let xi = s.iadd(t_u32, xb, j);
                let xv = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, xi);
                s.fadd(t_f32, yv, xv)
            } else {
                yv
            };
            s.st_wg(t_pf32_wg, v_lds, j, v);
            s.fadd(t_f32, acc, v)
        },
    );
    let sum_all = emit_wg_reduce_sum(
        &mut s,
        t_u32,
        t_f32,
        t_bool,
        t_pf32_wg,
        v_red,
        tid,
        partial_sum,
        subgroup_reduce,
    );
    let d_f = s.res(OP_CONVERT_UTOF, t_f32, &[r_d]);
    let mean = s.fdiv(t_f32, sum_all, d_f);

    let partial_var = emit_for_step_accum(
        &mut s,
        t_u32,
        t_f32,
        t_bool,
        tid,
        r_d,
        c_64,
        c_f0,
        |s, j, acc| {
            let v = s.ld_wg(t_f32, t_pf32_wg, v_lds, j);
            let diff = s.fsub(t_f32, v, mean);
            let sq = s.fmul(t_f32, diff, diff);
            s.fadd(t_f32, acc, sq)
        },
    );
    let var_sum = emit_wg_reduce_sum(
        &mut s,
        t_u32,
        t_f32,
        t_bool,
        t_pf32_wg,
        v_red,
        tid,
        partial_var,
        subgroup_reduce,
    );
    let var = s.fdiv(t_f32, var_sum, d_f);
    let var_eps = s.fadd(t_f32, var, r_eps);
    let inv_std = s.ext_f(glsl, t_f32, GLSL_INVERSE_SQRT, &[var_eps]);

    emit_for_step(&mut s, t_u32, t_bool, tid, r_d, c_64, |s, j| {
        let v = s.ld_wg(t_f32, t_pf32_wg, v_lds, j);
        let wi = s.iadd(t_u32, r_off_lnw, j);
        let w = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, wi);
        let bi = s.iadd(t_u32, r_off_lnb, j);
        let b = s.ld_sb(t_f32, t_pf32_sb, v_params, c_0, bi);
        let centered = s.fsub(t_f32, v, mean);
        let norm = s.fmul(t_f32, centered, inv_std);
        let scaled = s.fmul(t_f32, norm, w);
        let out = s.fadd(t_f32, scaled, b);
        let di = s.iadd(t_u32, db, j);
        s.st_sb(t_pf32_sb, v_act32, c_0, di, out);
        if write_f16 {
            s.st_wg(t_pf32_wg, v_lds, j, out);
        }
    });
    if write_f16 {
        s.barrier_wg(t_u32);
        let rd4 = s.imul(t_u32, row, d4);
        let base16 = s.iadd(t_u32, r_off_d16, rd4);
        emit_for_step(&mut s, t_u32, t_bool, tid, d4, c_64, |s, j4| {
            let j0 = s.shl(t_u32, j4, c_2);
            let mut hs = [0u32; 4];
            for k in 0..4u32 {
                let jk = if k == 0 {
                    j0
                } else {
                    let kc = s.cu32(t_u32, k);
                    s.iadd(t_u32, j0, kc)
                };
                let f = s.ld_wg(t_f32, t_pf32_wg, v_lds, jk);
                hs[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, f);
            }
            let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
            let off = s.iadd(t_u32, base16, j4);
            s.st_sb(t_pv4_sb, v_act16, c_0, off, hv);
        });
    }
    s.op_f(OP_BRANCH, &[lbl_done]);

    s.op_f(OP_LABEL, &[lbl_done]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Varlen FlashAttention (online softmax, FP32 accumulation, zero padding).
/// Workgroup `(32, 1, 1)`, Grid `(if cls_only { B_pad } else { M_pad }, num_heads, 1)`.
/// Push constants (14 × u32):
/// `[0]=real_T, [1]=num_spans, [2]=num_heads, [3]=H, [4]=qkv_stride, [5]=inv_sqrt_h_bits,
///  [6]=off_proj, [7]=off_q_cls, [8]=off_out_f32, [9]=off_out_f16_v4,
///  [10]=meta_tok_to_span, [11]=meta_span_starts, [12]=meta_span_lens, [13]=M_pad`.
pub(super) fn emit_flash_attn_varlen(
    cls_only: bool,
    write_f16: bool,
    subgroup_reduce: bool,
) -> Vec<u32> {
    let mut s = Spv::new(if write_f16 || subgroup_reduce {
        0x0001_0600
    } else {
        0x0001_0300
    });
    s.cap(CAP_SHADER);
    if subgroup_reduce {
        s.cap(CAP_GROUP_NON_UNIFORM);
        s.cap(CAP_GROUP_NON_UNIFORM_ARITHMETIC);
    }
    if write_f16 {
        s.cap(CAP_FLOAT16);
        s.cap(CAP_STORAGE_BUFFER_16BIT);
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
    let (t_f16, t_vf16_4) = if write_f16 {
        let h = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[h, 16]);
        let hv = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[hv, h, 4]);
        (h, hv)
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
    let c_10 = s.cu32(t_u32, 10);
    let c_32 = s.cu32(t_u32, 32);
    let c_f0 = s.cf32(t_f32, 0.0);
    let c_f1 = s.cf32(t_f32, 1.0);
    let c_fneg = s.cf32(t_f32, -1e30);
    let c_log2e = s.cf32(t_f32, std::f32::consts::LOG2_E);

    let (v_act32, t_pf32_sb) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, t_pv4_sb) = if write_f16 {
        s.storage_buf(t_vf16_4, 8, 4)
    } else {
        (0, 0)
    };
    let (v_meta, t_pu32_sb) = s.storage_buf(t_u32, 4, 5);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 14);

    let (v_red, t_pf32_wg) = s.wg_array(t_f32, c_32);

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
    Spv::emit(&mut s.exec_modes, OP_EXECUTION_MODE, &[fn_id, 17, 32, 1, 1]);

    s.op_f(OP_FUNCTION, &[t_void, fn_id, 0, t_fn]);
    let lbl_entry = s.alloc();
    s.op_f(OP_LABEL, &[lbl_entry]);

    let r_real_t = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_0);
    let r_nspans = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_2);
    let r_nheads = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_h = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_stride = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let scale_u = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let r_scale = s.res(OP_BITCAST, t_f32, &[scale_u]);
    let r_off_proj = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_6);
    let r_off_qcls = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_7);
    let r_off_out32 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_8);
    let r_off_out16 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_9);
    let r_mtok2span = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_8);
    let r_mstarts = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_9);
    let r_mlens = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_10);

    let wg = s.ld(t_vu3, v_wg);
    let q_idx = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 0]);
    let head = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 1]);
    let lane = s.ld(t_u32, v_li);
    let d = s.imul(t_u32, r_nheads, r_h);
    let d4 = s.shr(t_u32, d, c_2);
    let h4 = s.shr(t_u32, r_h, c_2);
    let head_off = s.imul(t_u32, head, r_h);
    let limit = if cls_only { r_nspans } else { r_real_t };
    let is_real = s.ult(t_bool, q_idx, limit);

    let lbl_real = s.alloc();
    let lbl_pad = s.alloc();
    let lbl_done = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_done, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[is_real, lbl_real, lbl_pad]);

    s.op_f(OP_LABEL, &[lbl_pad]);
    if write_f16 {
        let h0 = s.res(OP_FCONVERT, t_f16, &[c_f0]);
        let hv0 = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &[h0, h0, h0, h0]);
        let qd4 = s.imul(t_u32, q_idx, d4);
        let hh4 = s.imul(t_u32, head, h4);
        let t0 = s.iadd(t_u32, r_off_out16, qd4);
        let base16 = s.iadd(t_u32, t0, hh4);
        let in_h4 = s.ult(t_bool, lane, h4);
        let lbl_z = s.alloc();
        let lbl_ze = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_ze, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[in_h4, lbl_z, lbl_ze]);
        s.op_f(OP_LABEL, &[lbl_z]);
        let off = s.iadd(t_u32, base16, lane);
        s.st_sb(t_pv4_sb, v_act16, c_0, off, hv0);
        s.op_f(OP_BRANCH, &[lbl_ze]);
        s.op_f(OP_LABEL, &[lbl_ze]);
    }
    s.op_f(OP_BRANCH, &[lbl_done]);

    s.op_f(OP_LABEL, &[lbl_real]);
    let span_id = if cls_only {
        q_idx
    } else {
        let t2s = s.iadd(t_u32, r_mtok2span, q_idx);
        s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, t2s)
    };
    let si = s.iadd(t_u32, r_mstarts, span_id);
    let s_start = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, si);
    let li_i = s.iadd(t_u32, r_mlens, span_id);
    let s_len = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, li_i);
    let s_end = s.iadd(t_u32, s_start, s_len);

    if write_f16 {
        let h0 = s.res(OP_FCONVERT, t_f16, &[c_f0]);
        let hv0 = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &[h0, h0, h0, h0]);
        let r_stride4 = s.shr(t_u32, r_stride, c_2);
        let two_d4 = s.shl(t_u32, d4, c_1);
        let head_off4 = s.imul(t_u32, head, h4);
        let has_v4 = s.ult(t_bool, lane, h4);
        let q_base4 = if cls_only {
            let qd4 = s.imul(t_u32, q_idx, d4);
            let t0 = s.iadd(t_u32, r_off_qcls, qd4);
            s.iadd(t_u32, t0, head_off4)
        } else {
            let qs4 = s.imul(t_u32, q_idx, r_stride4);
            let t0 = s.iadd(t_u32, qs4, two_d4);
            let t1 = s.iadd(t_u32, r_off_proj, t0);
            s.iadd(t_u32, t1, head_off4)
        };
        let qv4 = cond_load_vf16_4(
            &mut s, t_u32, t_vf16_4, t_pv4_sb, v_act16, c_0, has_v4, q_base4, lane, hv0,
        );
        let qf: [u32; 4] = std::array::from_fn(|k| {
            let h = s.res(OP_COMPOSITE_EXTRACT, t_f16, &[qv4, k as u32]);
            s.res(OP_FCONVERT, t_f32, &[h])
        });

        let lbl_pre = s.alloc();
        let lbl_hdr = s.alloc();
        let lbl_body = s.alloc();
        let lbl_cont = s.alloc();
        let lbl_fin = s.alloc();
        s.op_f(OP_BRANCH, &[lbl_pre]);
        s.op_f(OP_LABEL, &[lbl_pre]);
        s.op_f(OP_BRANCH, &[lbl_hdr]);

        s.op_f(OP_LABEL, &[lbl_hdr]);
        let phi_k = s.alloc();
        let phi_m = s.alloc();
        let phi_l = s.alloc();
        let phi_o = [s.alloc(), s.alloc(), s.alloc(), s.alloc()];
        let k_next = s.alloc();
        let m_next = s.alloc();
        let l_next = s.alloc();
        let o_next = [s.alloc(), s.alloc(), s.alloc(), s.alloc()];

        s.op_f(OP_PHI, &[t_u32, phi_k, s_start, lbl_pre, k_next, lbl_cont]);
        s.op_f(OP_PHI, &[t_f32, phi_m, c_fneg, lbl_pre, m_next, lbl_cont]);
        s.op_f(OP_PHI, &[t_f32, phi_l, c_f0, lbl_pre, l_next, lbl_cont]);
        for i in 0..4 {
            s.op_f(
                OP_PHI,
                &[t_f32, phi_o[i], c_f0, lbl_pre, o_next[i], lbl_cont],
            );
        }
        let cond = s.ult(t_bool, phi_k, s_end);
        s.op_f(OP_LOOP_MERGE, &[lbl_fin, lbl_cont, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[cond, lbl_body, lbl_fin]);

        s.op_f(OP_LABEL, &[lbl_body]);
        let ks4 = s.imul(t_u32, phi_k, r_stride4);
        let pks4 = s.iadd(t_u32, r_off_proj, ks4);
        let k_base4 = s.iadd(t_u32, pks4, head_off4);
        let v_base4 = s.iadd(t_u32, k_base4, d4);
        let kv4 = cond_load_vf16_4(
            &mut s, t_u32, t_vf16_4, t_pv4_sb, v_act16, c_0, has_v4, k_base4, lane, hv0,
        );
        let mut prod = c_f0;
        for (k, &qfk) in qf.iter().enumerate() {
            let kh = s.res(OP_COMPOSITE_EXTRACT, t_f16, &[kv4, k as u32]);
            let kf = s.res(OP_FCONVERT, t_f32, &[kh]);
            let pk = s.fmul(t_f32, qfk, kf);
            prod = if k == 0 { pk } else { s.fadd(t_f32, prod, pk) };
        }
        let dot = if subgroup_reduce {
            s.res(OP_GROUP_NON_UNIFORM_FADD, t_f32, &[c_3, 0, prod])
        } else {
            s.st_wg(t_pf32_wg, v_red, lane, prod);
            s.barrier_wg(t_u32);
            for step in [16u32, 8, 4, 2, 1] {
                let sc = s.cu32(t_u32, step);
                let active = s.ult(t_bool, lane, sc);
                let l_do = s.alloc();
                let l_af = s.alloc();
                s.op_f(OP_SELECTION_MERGE, &[l_af, 0]);
                s.op_f(OP_BRANCH_CONDITIONAL, &[active, l_do, l_af]);
                s.op_f(OP_LABEL, &[l_do]);
                let va = s.ld_wg(t_f32, t_pf32_wg, v_red, lane);
                let lb = s.iadd(t_u32, lane, sc);
                let vb = s.ld_wg(t_f32, t_pf32_wg, v_red, lb);
                let s_ab = s.fadd(t_f32, va, vb);
                s.st_wg(t_pf32_wg, v_red, lane, s_ab);
                s.op_f(OP_BRANCH, &[l_af]);
                s.op_f(OP_LABEL, &[l_af]);
                s.barrier_wg(t_u32);
            }
            let d0 = s.ld_wg(t_f32, t_pf32_wg, v_red, c_0);
            s.barrier_wg(t_u32);
            d0
        };
        let score = s.fmul(t_f32, dot, r_scale);
        let mn = s.ext_f(glsl, t_f32, GLSL_FMAX, &[phi_m, score]);
        let dm = s.fsub(t_f32, phi_m, mn);
        let dml = s.fmul(t_f32, dm, c_log2e);
        let alpha = s.ext_f(glsl, t_f32, GLSL_EXP2, &[dml]);
        let ds = s.fsub(t_f32, score, mn);
        let dsl = s.fmul(t_f32, ds, c_log2e);
        let p = s.ext_f(glsl, t_f32, GLSL_EXP2, &[dsl]);
        let vv4 = cond_load_vf16_4(
            &mut s, t_u32, t_vf16_4, t_pv4_sb, v_act16, c_0, has_v4, v_base4, lane, hv0,
        );
        let la = s.fmul(t_f32, phi_l, alpha);
        s.op_f(OP_FADD, &[t_f32, l_next, la, p]);
        for k in 0..4 {
            let vh = s.res(OP_COMPOSITE_EXTRACT, t_f16, &[vv4, k as u32]);
            let vf = s.res(OP_FCONVERT, t_f32, &[vh]);
            let oa = s.fmul(t_f32, phi_o[k], alpha);
            let pv = s.fmul(t_f32, p, vf);
            s.op_f(OP_FADD, &[t_f32, o_next[k], oa, pv]);
        }
        s.op_f(OP_FADD, &[t_f32, m_next, mn, c_f0]);
        s.op_f(OP_BRANCH, &[lbl_cont]);

        s.op_f(OP_LABEL, &[lbl_cont]);
        s.op_f(OP_IADD, &[t_u32, k_next, phi_k, c_1]);
        s.op_f(OP_BRANCH, &[lbl_hdr]);

        s.op_f(OP_LABEL, &[lbl_fin]);
        let inv_l = s.fdiv(t_f32, c_f1, phi_l);
        let lbl_w = s.alloc();
        let lbl_we = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_we, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[has_v4, lbl_w, lbl_we]);
        s.op_f(OP_LABEL, &[lbl_w]);
        let hs: [u32; 4] = std::array::from_fn(|k| {
            let f = s.fmul(t_f32, phi_o[k], inv_l);
            s.f32_to_f16_clamped(glsl, t_f32, t_f16, f)
        });
        let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
        let qd4 = s.imul(t_u32, q_idx, d4);
        let hh4 = s.imul(t_u32, head, h4);
        let t0 = s.iadd(t_u32, r_off_out16, qd4);
        let base16 = s.iadd(t_u32, t0, hh4);
        let off = s.iadd(t_u32, base16, lane);
        s.st_sb(t_pv4_sb, v_act16, c_0, off, hv);
        s.op_f(OP_BRANCH, &[lbl_we]);
        s.op_f(OP_LABEL, &[lbl_we]);
    } else {
        let lane_hi = s.iadd(t_u32, lane, c_32);
        let has_lo = s.ult(t_bool, lane, r_h);
        let has_hi = s.ult(t_bool, lane_hi, r_h);

        let q_base = if cls_only {
            let qd = s.imul(t_u32, q_idx, d);
            let t0 = s.iadd(t_u32, r_off_qcls, qd);
            s.iadd(t_u32, t0, head_off)
        } else {
            let two_d = s.shl(t_u32, d, c_1);
            let qs = s.imul(t_u32, q_idx, r_stride);
            let t0 = s.iadd(t_u32, qs, two_d);
            let t1 = s.iadd(t_u32, r_off_proj, t0);
            s.iadd(t_u32, t1, head_off)
        };

        let q0 = cond_load_f32(
            &mut s, t_u32, t_f32, t_bool, t_pf32_sb, v_act32, c_0, has_lo, q_base, lane, c_f0,
        );
        let q1 = cond_load_f32(
            &mut s, t_u32, t_f32, t_bool, t_pf32_sb, v_act32, c_0, has_hi, q_base, lane_hi, c_f0,
        );

        let lbl_pre = s.alloc();
        let lbl_hdr = s.alloc();
        let lbl_body = s.alloc();
        let lbl_cont = s.alloc();
        let lbl_fin = s.alloc();
        s.op_f(OP_BRANCH, &[lbl_pre]);
        s.op_f(OP_LABEL, &[lbl_pre]);
        s.op_f(OP_BRANCH, &[lbl_hdr]);

        s.op_f(OP_LABEL, &[lbl_hdr]);
        let phi_k = s.alloc();
        let phi_m = s.alloc();
        let phi_l = s.alloc();
        let phi_o0 = s.alloc();
        let phi_o1 = s.alloc();
        let k_next = s.alloc();
        let m_next = s.alloc();
        let l_next = s.alloc();
        let o0_next = s.alloc();
        let o1_next = s.alloc();

        s.op_f(OP_PHI, &[t_u32, phi_k, s_start, lbl_pre, k_next, lbl_cont]);
        s.op_f(OP_PHI, &[t_f32, phi_m, c_fneg, lbl_pre, m_next, lbl_cont]);
        s.op_f(OP_PHI, &[t_f32, phi_l, c_f0, lbl_pre, l_next, lbl_cont]);
        s.op_f(OP_PHI, &[t_f32, phi_o0, c_f0, lbl_pre, o0_next, lbl_cont]);
        s.op_f(OP_PHI, &[t_f32, phi_o1, c_f0, lbl_pre, o1_next, lbl_cont]);
        let cond = s.ult(t_bool, phi_k, s_end);
        s.op_f(OP_LOOP_MERGE, &[lbl_fin, lbl_cont, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[cond, lbl_body, lbl_fin]);

        s.op_f(OP_LABEL, &[lbl_body]);
        let ks = s.imul(t_u32, phi_k, r_stride);
        let pks = s.iadd(t_u32, r_off_proj, ks);
        let k_base = s.iadd(t_u32, pks, head_off);
        let v_base = s.iadd(t_u32, k_base, d);
        let k0 = cond_load_f32(
            &mut s, t_u32, t_f32, t_bool, t_pf32_sb, v_act32, c_0, has_lo, k_base, lane, c_f0,
        );
        let k1 = cond_load_f32(
            &mut s, t_u32, t_f32, t_bool, t_pf32_sb, v_act32, c_0, has_hi, k_base, lane_hi, c_f0,
        );
        let p0 = s.fmul(t_f32, q0, k0);
        let p1 = s.fmul(t_f32, q1, k1);
        let prod = s.fadd(t_f32, p0, p1);

        let dot = if subgroup_reduce {
            s.res(OP_GROUP_NON_UNIFORM_FADD, t_f32, &[c_3, 0, prod])
        } else {
            s.st_wg(t_pf32_wg, v_red, lane, prod);
            s.barrier_wg(t_u32);
            for step in [16u32, 8, 4, 2, 1] {
                let sc = s.cu32(t_u32, step);
                let active = s.ult(t_bool, lane, sc);
                let l_do = s.alloc();
                let l_af = s.alloc();
                s.op_f(OP_SELECTION_MERGE, &[l_af, 0]);
                s.op_f(OP_BRANCH_CONDITIONAL, &[active, l_do, l_af]);
                s.op_f(OP_LABEL, &[l_do]);
                let va = s.ld_wg(t_f32, t_pf32_wg, v_red, lane);
                let lb = s.iadd(t_u32, lane, sc);
                let vb = s.ld_wg(t_f32, t_pf32_wg, v_red, lb);
                let s_ab = s.fadd(t_f32, va, vb);
                s.st_wg(t_pf32_wg, v_red, lane, s_ab);
                s.op_f(OP_BRANCH, &[l_af]);
                s.op_f(OP_LABEL, &[l_af]);
                s.barrier_wg(t_u32);
            }
            let d0 = s.ld_wg(t_f32, t_pf32_wg, v_red, c_0);
            s.barrier_wg(t_u32);
            d0
        };
        let score = s.fmul(t_f32, dot, r_scale);
        let mn = s.ext_f(glsl, t_f32, GLSL_FMAX, &[phi_m, score]);
        let dm = s.fsub(t_f32, phi_m, mn);
        let dml = s.fmul(t_f32, dm, c_log2e);
        let alpha = s.ext_f(glsl, t_f32, GLSL_EXP2, &[dml]);
        let ds = s.fsub(t_f32, score, mn);
        let dsl = s.fmul(t_f32, ds, c_log2e);
        let p = s.ext_f(glsl, t_f32, GLSL_EXP2, &[dsl]);
        let v0 = cond_load_f32(
            &mut s, t_u32, t_f32, t_bool, t_pf32_sb, v_act32, c_0, has_lo, v_base, lane, c_f0,
        );
        let v1 = cond_load_f32(
            &mut s, t_u32, t_f32, t_bool, t_pf32_sb, v_act32, c_0, has_hi, v_base, lane_hi, c_f0,
        );
        let la = s.fmul(t_f32, phi_l, alpha);
        s.op_f(OP_FADD, &[t_f32, l_next, la, p]);
        let oa0 = s.fmul(t_f32, phi_o0, alpha);
        let pv0 = s.fmul(t_f32, p, v0);
        s.op_f(OP_FADD, &[t_f32, o0_next, oa0, pv0]);
        let oa1 = s.fmul(t_f32, phi_o1, alpha);
        let pv1 = s.fmul(t_f32, p, v1);
        s.op_f(OP_FADD, &[t_f32, o1_next, oa1, pv1]);
        s.op_f(OP_FADD, &[t_f32, m_next, mn, c_f0]);
        s.op_f(OP_BRANCH, &[lbl_cont]);

        s.op_f(OP_LABEL, &[lbl_cont]);
        s.op_f(OP_IADD, &[t_u32, k_next, phi_k, c_1]);
        s.op_f(OP_BRANCH, &[lbl_hdr]);

        s.op_f(OP_LABEL, &[lbl_fin]);
        let inv_l = s.fdiv(t_f32, c_f1, phi_l);
        let out0 = s.fmul(t_f32, phi_o0, inv_l);
        let out1 = s.fmul(t_f32, phi_o1, inv_l);
        let qd = s.imul(t_u32, q_idx, d);
        let t0 = s.iadd(t_u32, r_off_out32, qd);
        let base = s.iadd(t_u32, t0, head_off);
        let lbl_s0 = s.alloc();
        let lbl_s0e = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_s0e, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[has_lo, lbl_s0, lbl_s0e]);
        s.op_f(OP_LABEL, &[lbl_s0]);
        let i0 = s.iadd(t_u32, base, lane);
        s.st_sb(t_pf32_sb, v_act32, c_0, i0, out0);
        s.op_f(OP_BRANCH, &[lbl_s0e]);
        s.op_f(OP_LABEL, &[lbl_s0e]);

        let lbl_s1 = s.alloc();
        let lbl_s1e = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_s1e, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[has_hi, lbl_s1, lbl_s1e]);
        s.op_f(OP_LABEL, &[lbl_s1]);
        let i1 = s.iadd(t_u32, base, lane_hi);
        s.st_sb(t_pf32_sb, v_act32, c_0, i1, out1);
        s.op_f(OP_BRANCH, &[lbl_s1e]);
        s.op_f(OP_LABEL, &[lbl_s1e]);
    }
    s.op_f(OP_BRANCH, &[lbl_done]);

    s.op_f(OP_LABEL, &[lbl_done]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Gather first (CLS) token per span into compact `[B_pad, D]` slab (+ optional f16).
/// Workgroup `(64, 1, 1)`, Grid `(B_pad, 1, 1)`.
/// Push constants (7 × u32):
/// `[0]=num_spans, [1]=B_pad, [2]=D, [3]=off_hidden, [4]=off_cls, [5]=off_cls16_v4, [6]=meta_span_starts`.
pub(super) fn emit_gather_cls(write_f16: bool) -> Vec<u32> {
    let mut s = Spv::new(if write_f16 { 0x0001_0600 } else { 0x0001_0300 });
    s.cap(CAP_SHADER);
    if write_f16 {
        s.cap(CAP_FLOAT16);
        s.cap(CAP_STORAGE_BUFFER_16BIT);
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
    let (t_f16, t_vf16_4) = if write_f16 {
        let h = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[h, 16]);
        let hv = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[hv, h, 4]);
        (h, hv)
    } else {
        (0, 0)
    };

    let c_0 = s.cu32(t_u32, 0);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_4 = s.cu32(t_u32, 4);
    let c_5 = s.cu32(t_u32, 5);
    let c_9 = s.cu32(t_u32, 9);
    let c_64 = s.cu32(t_u32, 64);
    let c_f0 = s.cf32(t_f32, 0.0);

    let (v_act32, t_pf32_sb) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, t_pv4_sb) = if write_f16 {
        s.storage_buf(t_vf16_4, 8, 4)
    } else {
        (0, 0)
    };
    let (v_meta, t_pu32_sb) = s.storage_buf(t_u32, 4, 5);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 7);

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

    let r_nspans = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_2);
    let r_d = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_off_hid = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_off_cls = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let r_off_c16 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let r_mstarts = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_9);

    let wg = s.ld(t_vu3, v_wg);
    let span = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 0]);
    let tid = s.ld(t_u32, v_li);
    let d4 = s.shr(t_u32, r_d, c_2);
    let is_real = s.ult(t_bool, span, r_nspans);

    let lbl_real = s.alloc();
    let lbl_pad = s.alloc();
    let lbl_done = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_done, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[is_real, lbl_real, lbl_pad]);

    s.op_f(OP_LABEL, &[lbl_pad]);
    if write_f16 {
        let h0 = s.res(OP_FCONVERT, t_f16, &[c_f0]);
        let hv0 = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &[h0, h0, h0, h0]);
        let sd4 = s.imul(t_u32, span, d4);
        let b16 = s.iadd(t_u32, r_off_c16, sd4);
        emit_for_step(&mut s, t_u32, t_bool, tid, d4, c_64, |s, j4| {
            let off = s.iadd(t_u32, b16, j4);
            s.st_sb(t_pv4_sb, v_act16, c_0, off, hv0);
        });
    }
    let sd = s.imul(t_u32, span, r_d);
    let db = s.iadd(t_u32, r_off_cls, sd);
    emit_for_step(&mut s, t_u32, t_bool, tid, r_d, c_64, |s, j| {
        let off = s.iadd(t_u32, db, j);
        s.st_sb(t_pf32_sb, v_act32, c_0, off, c_f0);
    });
    s.op_f(OP_BRANCH, &[lbl_done]);

    s.op_f(OP_LABEL, &[lbl_real]);
    let si = s.iadd(t_u32, r_mstarts, span);
    let src_tok = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, si);
    let std = s.imul(t_u32, src_tok, r_d);
    let sb = s.iadd(t_u32, r_off_hid, std);
    let sd = s.imul(t_u32, span, r_d);
    let db = s.iadd(t_u32, r_off_cls, sd);
    emit_for_step(&mut s, t_u32, t_bool, tid, r_d, c_64, |s, j| {
        let si = s.iadd(t_u32, sb, j);
        let v = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, si);
        let di = s.iadd(t_u32, db, j);
        s.st_sb(t_pf32_sb, v_act32, c_0, di, v);
    });
    if write_f16 {
        let sd4 = s.imul(t_u32, span, d4);
        let b16 = s.iadd(t_u32, r_off_c16, sd4);
        emit_for_step(&mut s, t_u32, t_bool, tid, d4, c_64, |s, j4| {
            let j0 = s.shl(t_u32, j4, c_2);
            let mut hs = [0u32; 4];
            for k in 0..4u32 {
                let jk = if k == 0 {
                    j0
                } else {
                    let kc = s.cu32(t_u32, k);
                    s.iadd(t_u32, j0, kc)
                };
                let si = s.iadd(t_u32, sb, jk);
                let v = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, si);
                hs[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, v);
            }
            let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
            let off = s.iadd(t_u32, b16, j4);
            s.st_sb(t_pv4_sb, v_act16, c_0, off, hv);
        });
    }
    s.op_f(OP_BRANCH, &[lbl_done]);

    s.op_f(OP_LABEL, &[lbl_done]);
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Pool (CLS or mean) and L2-normalize directly into `binding 6` (`Out_f32`).
/// Workgroup `(64, 1, 1)`, Grid `(num_spans, 1, 1)`.
/// Push constants (6 × u32):
/// `[0]=num_spans, [1]=D, [2]=off_src, [3]=off_out_f32, [4]=meta_span_starts, [5]=meta_span_lens`.
pub(super) fn emit_pool_l2(mean_pool: bool, subgroup_reduce: bool) -> Vec<u32> {
    let mut s = Spv::new(if subgroup_reduce {
        0x0001_0600
    } else {
        0x0001_0300
    });
    s.cap(CAP_SHADER);
    if subgroup_reduce {
        s.cap(CAP_GROUP_NON_UNIFORM);
        s.cap(CAP_GROUP_NON_UNIFORM_ARITHMETIC);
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

    let c_0 = s.cu32(t_u32, 0);
    let c_1 = s.cu32(t_u32, 1);
    let c_2 = s.cu32(t_u32, 2);
    let c_3 = s.cu32(t_u32, 3);
    let c_9 = s.cu32(t_u32, 9);
    let c_10 = s.cu32(t_u32, 10);
    let c_64 = s.cu32(t_u32, 64);
    let c_f0 = s.cf32(t_f32, 0.0);
    let c_f1 = s.cf32(t_f32, 1.0);
    let c_eps = s.cf32(t_f32, 1e-24);
    let c_lds_len = s.cu32(t_u32, 1024);

    let (v_act32, t_pf32_sb) = s.storage_buf(t_f32, 4, 3);
    let (v_meta, t_pu32_sb) = s.storage_buf(t_u32, 4, 5);
    let (v_out, _) = s.storage_buf(t_f32, 4, 6);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 6);

    let (v_lds, t_pf32_wg) = s.wg_array(t_f32, c_lds_len);
    let (v_red, _) = s.wg_array(t_f32, c_64);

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

    let r_d = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_1);
    let r_off_src = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_off_out = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_mstarts = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_9);
    let r_mlens = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_10);

    let wg = s.ld(t_vu3, v_wg);
    let span = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 0]);
    let tid = s.ld(t_u32, v_li);

    let partial_sq = if mean_pool {
        let si = s.iadd(t_u32, r_mstarts, span);
        let s_start = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, si);
        let li_i = s.iadd(t_u32, r_mlens, span);
        let s_len = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, li_i);
        let sl_f = s.res(OP_CONVERT_UTOF, t_f32, &[s_len]);
        let inv_len = s.fdiv(t_f32, c_f1, sl_f);
        emit_for_step_accum(
            &mut s,
            t_u32,
            t_f32,
            t_bool,
            tid,
            r_d,
            c_64,
            c_f0,
            |s, j, acc_sq| {
                let sum = emit_for_step_accum(
                    s,
                    t_u32,
                    t_f32,
                    t_bool,
                    c_0,
                    s_len,
                    c_1,
                    c_f0,
                    |s, ti, acc| {
                        let tok = s.iadd(t_u32, s_start, ti);
                        let td = s.imul(t_u32, tok, r_d);
                        let tdj = s.iadd(t_u32, td, j);
                        let idx = s.iadd(t_u32, r_off_src, tdj);
                        let v = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, idx);
                        s.fadd(t_f32, acc, v)
                    },
                );
                let mv = s.fmul(t_f32, sum, inv_len);
                s.st_wg(t_pf32_wg, v_lds, j, mv);
                let sq = s.fmul(t_f32, mv, mv);
                s.fadd(t_f32, acc_sq, sq)
            },
        )
    } else {
        let sd = s.imul(t_u32, span, r_d);
        let sb = s.iadd(t_u32, r_off_src, sd);
        emit_for_step_accum(
            &mut s,
            t_u32,
            t_f32,
            t_bool,
            tid,
            r_d,
            c_64,
            c_f0,
            |s, j, acc_sq| {
                let si = s.iadd(t_u32, sb, j);
                let v = s.ld_sb(t_f32, t_pf32_sb, v_act32, c_0, si);
                s.st_wg(t_pf32_wg, v_lds, j, v);
                let sq = s.fmul(t_f32, v, v);
                s.fadd(t_f32, acc_sq, sq)
            },
        )
    };

    let norm_sq = emit_wg_reduce_sum(
        &mut s,
        t_u32,
        t_f32,
        t_bool,
        t_pf32_wg,
        v_red,
        tid,
        partial_sq,
        subgroup_reduce,
    );
    let clamped = s.ext_f(glsl, t_f32, GLSL_FMAX, &[norm_sq, c_eps]);
    let inv_norm = s.ext_f(glsl, t_f32, GLSL_INVERSE_SQRT, &[clamped]);
    let sd = s.imul(t_u32, span, r_d);
    let db = s.iadd(t_u32, r_off_out, sd);
    emit_for_step(&mut s, t_u32, t_bool, tid, r_d, c_64, |s, j| {
        let v = s.ld_wg(t_f32, t_pf32_wg, v_lds, j);
        let nv = s.fmul(t_f32, v, inv_norm);
        let di = s.iadd(t_u32, db, j);
        s.st_sb(t_pf32_sb, v_out, c_0, di, nv);
    });
    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

fn cond_load_f32(
    s: &mut Spv,
    t_u32: u32,
    t_f32: u32,
    _t_bool: u32,
    t_pf32_sb: u32,
    buf: u32,
    c_0: u32,
    cond: u32,
    base: u32,
    off: u32,
    fallback: u32,
) -> u32 {
    let l_yes = s.alloc();
    let l_no = s.alloc();
    let l_m = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[l_m, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[cond, l_yes, l_no]);
    s.op_f(OP_LABEL, &[l_yes]);
    let idx = s.iadd(t_u32, base, off);
    let v = s.ld_sb(t_f32, t_pf32_sb, buf, c_0, idx);
    s.op_f(OP_BRANCH, &[l_m]);
    s.op_f(OP_LABEL, &[l_no]);
    s.op_f(OP_BRANCH, &[l_m]);
    s.op_f(OP_LABEL, &[l_m]);
    s.res(OP_PHI, t_f32, &[v, l_yes, fallback, l_no])
}

fn cond_load_vf16_4(
    s: &mut Spv,
    t_u32: u32,
    t_vf16_4: u32,
    t_pv4_sb: u32,
    buf: u32,
    c_0: u32,
    cond: u32,
    base: u32,
    off: u32,
    fallback: u32,
) -> u32 {
    let l_yes = s.alloc();
    let l_no = s.alloc();
    let l_m = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[l_m, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[cond, l_yes, l_no]);
    s.op_f(OP_LABEL, &[l_yes]);
    let idx = s.iadd(t_u32, base, off);
    let v = s.ld_sb(t_vf16_4, t_pv4_sb, buf, c_0, idx);
    s.op_f(OP_BRANCH, &[l_m]);
    s.op_f(OP_LABEL, &[l_no]);
    s.op_f(OP_BRANCH, &[l_m]);
    s.op_f(OP_LABEL, &[l_m]);
    s.res(OP_PHI, t_vf16_4, &[v, l_yes, fallback, l_no])
}

fn emit_for_step(
    s: &mut Spv,
    t_u32: u32,
    t_bool: u32,
    start: u32,
    end: u32,
    step: u32,
    body: impl FnOnce(&mut Spv, u32),
) {
    let l_pre = s.alloc();
    let l_hdr = s.alloc();
    let l_body = s.alloc();
    let l_cont = s.alloc();
    let l_end = s.alloc();
    s.op_f(OP_BRANCH, &[l_pre]);
    s.op_f(OP_LABEL, &[l_pre]);
    s.op_f(OP_BRANCH, &[l_hdr]);
    s.op_f(OP_LABEL, &[l_hdr]);
    let j = s.alloc();
    let j_next = s.alloc();
    s.op_f(OP_PHI, &[t_u32, j, start, l_pre, j_next, l_cont]);
    let cond = s.ult(t_bool, j, end);
    s.op_f(OP_LOOP_MERGE, &[l_end, l_cont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[cond, l_body, l_end]);
    s.op_f(OP_LABEL, &[l_body]);
    body(s, j);
    s.op_f(OP_BRANCH, &[l_cont]);
    s.op_f(OP_LABEL, &[l_cont]);
    s.op_f(OP_IADD, &[t_u32, j_next, j, step]);
    s.op_f(OP_BRANCH, &[l_hdr]);
    s.op_f(OP_LABEL, &[l_end]);
}

fn emit_for_step_accum(
    s: &mut Spv,
    t_u32: u32,
    t_f32: u32,
    t_bool: u32,
    start: u32,
    end: u32,
    step: u32,
    init: u32,
    body: impl FnOnce(&mut Spv, u32, u32) -> u32,
) -> u32 {
    let l_pre = s.alloc();
    let l_hdr = s.alloc();
    let l_body = s.alloc();
    let l_cont = s.alloc();
    let l_end = s.alloc();
    s.op_f(OP_BRANCH, &[l_pre]);
    s.op_f(OP_LABEL, &[l_pre]);
    s.op_f(OP_BRANCH, &[l_hdr]);
    s.op_f(OP_LABEL, &[l_hdr]);
    let j = s.alloc();
    let acc = s.alloc();
    let j_next = s.alloc();
    let acc_next = s.alloc();
    s.op_f(OP_PHI, &[t_u32, j, start, l_pre, j_next, l_cont]);
    s.op_f(OP_PHI, &[t_f32, acc, init, l_pre, acc_next, l_cont]);
    let cond = s.ult(t_bool, j, end);
    s.op_f(OP_LOOP_MERGE, &[l_end, l_cont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[cond, l_body, l_end]);
    s.op_f(OP_LABEL, &[l_body]);
    let new_acc = body(s, j, acc);
    let l_body_end = s.alloc();
    s.op_f(OP_BRANCH, &[l_body_end]);
    s.op_f(OP_LABEL, &[l_body_end]);
    s.op_f(OP_BRANCH, &[l_cont]);
    s.op_f(OP_LABEL, &[l_cont]);
    s.op_f(OP_IADD, &[t_u32, j_next, j, step]);
    let zero = s.cf32(t_f32, 0.0);
    s.op_f(OP_FADD, &[t_f32, acc_next, new_acc, zero]);
    s.op_f(OP_BRANCH, &[l_hdr]);
    s.op_f(OP_LABEL, &[l_end]);
    acc
}

fn emit_wg_reduce_sum(
    s: &mut Spv,
    t_u32: u32,
    t_f32: u32,
    t_bool: u32,
    t_pf32_wg: u32,
    v_red: u32,
    tid: u32,
    val: u32,
    subgroup_reduce: bool,
) -> u32 {
    let c_0 = s.cu32(t_u32, 0);
    if subgroup_reduce {
        // Workgroup is (64, 1, 1) = two Wave32 subgroups: 1 hardware reduce + 1 barrier.
        let c_1 = s.cu32(t_u32, 1);
        let c_3 = s.cu32(t_u32, 3);
        let c_5 = s.cu32(t_u32, 5);
        let c_31 = s.cu32(t_u32, 31);
        let sg_sum = s.res(OP_GROUP_NON_UNIFORM_FADD, t_f32, &[c_3, 0, val]);
        let lane = s.band(t_u32, tid, c_31);
        let is_lead = s.ult(t_bool, lane, c_1);
        let l_st = s.alloc();
        let l_af = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[l_af, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[is_lead, l_st, l_af]);
        s.op_f(OP_LABEL, &[l_st]);
        let sg = s.shr(t_u32, tid, c_5);
        s.st_wg(t_pf32_wg, v_red, sg, sg_sum);
        s.op_f(OP_BRANCH, &[l_af]);
        s.op_f(OP_LABEL, &[l_af]);
        s.barrier_wg(t_u32);
        let s0 = s.ld_wg(t_f32, t_pf32_wg, v_red, c_0);
        let s1 = s.ld_wg(t_f32, t_pf32_wg, v_red, c_1);
        let total = s.fadd(t_f32, s0, s1);
        s.barrier_wg(t_u32);
        return total;
    }
    s.st_wg(t_pf32_wg, v_red, tid, val);
    s.barrier_wg(t_u32);
    for step in [32u32, 16, 8, 4, 2, 1] {
        let sc = s.cu32(t_u32, step);
        let active = s.ult(t_bool, tid, sc);
        let l_do = s.alloc();
        let l_af = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[l_af, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[active, l_do, l_af]);
        s.op_f(OP_LABEL, &[l_do]);
        let va = s.ld_wg(t_f32, t_pf32_wg, v_red, tid);
        let tb = s.iadd(t_u32, tid, sc);
        let vb = s.ld_wg(t_f32, t_pf32_wg, v_red, tb);
        let sum = s.fadd(t_f32, va, vb);
        s.st_wg(t_pf32_wg, v_red, tid, sum);
        s.op_f(OP_BRANCH, &[l_af]);
        s.op_f(OP_LABEL, &[l_af]);
        s.barrier_wg(t_u32);
    }
    let total = s.ld_wg(t_f32, t_pf32_wg, v_red, c_0);
    // Prevent Warp 0 from overwriting v_red[0] in a back-to-back reduction
    // before Warp 1 has finished reading the previous reduction result.
    s.barrier_wg(t_u32);
    total
}

/// Tiled multi-query varlen FlashAttention (`Br = 8, Bc = 16`, workgroup `(256, 1, 1)` = 8 Wave32 subgroups).
/// Loads each 16-token K/V tile cooperatively into LDS (10 KB total), cutting global K/V reads by 8×.
/// Requires `VK_SUBGROUP_FEATURE_ARITHMETIC_BIT` and forced Wave32 subgroup size.
/// Push constants (13 × u32):
/// `[0]=num_tiles, [1]=num_spans, [2]=num_heads, [3]=H, [4]=qkv_stride, [5]=inv_sqrt_h_bits,
///  [6]=off_proj, [7]=off_out_f32, [8]=off_out_f16_v4,
///  [9]=meta_span_starts, [10]=meta_span_lens, [11]=meta_tile_span, [12]=meta_tile_qoff`.
pub(super) fn emit_flash_attn_tiled(write_f16: bool) -> Vec<u32> {
    let mut s = Spv::new(0x0001_0600);
    s.cap(CAP_SHADER);
    s.cap(CAP_GROUP_NON_UNIFORM);
    s.cap(CAP_GROUP_NON_UNIFORM_ARITHMETIC);
    if write_f16 {
        s.cap(CAP_FLOAT16);
        s.cap(CAP_STORAGE_BUFFER_16BIT);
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
    let (t_f16, t_vf16_4) = if write_f16 {
        let h = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_FLOAT, &[h, 16]);
        let hv = s.alloc();
        Spv::emit(&mut s.types, OP_TYPE_VECTOR, &[hv, h, 4]);
        (h, hv)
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
    let c_10 = s.cu32(t_u32, 10);
    let c_11 = s.cu32(t_u32, 11);
    let c_12 = s.cu32(t_u32, 12);
    let c_15 = s.cu32(t_u32, 15);
    let c_16 = s.cu32(t_u32, 16);
    let c_31 = s.cu32(t_u32, 31);
    let c_32 = s.cu32(t_u32, 32);
    let c_64 = s.cu32(t_u32, 64);
    let c_512 = s.cu32(t_u32, 8 * 64);
    let c_1024 = s.cu32(t_u32, 16 * 64);
    let c_f0 = s.cf32(t_f32, 0.0);
    let c_f1 = s.cf32(t_f32, 1.0);
    let c_fneg = s.cf32(t_f32, -1e30);
    let c_log2e = s.cf32(t_f32, std::f32::consts::LOG2_E);

    let (v_act32, t_pf32_sb) = s.storage_buf(t_f32, 4, 3);
    let (v_act16, t_pv4_sb) = if write_f16 {
        s.storage_buf(t_vf16_4, 8, 4)
    } else {
        (0, 0)
    };
    let (v_meta, t_pu32_sb) = s.storage_buf(t_u32, 4, 5);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 13);

    let (v_k_lds, t_pf32_wg) = s.wg_array(t_f32, c_1024);
    let (v_v_lds, _) = s.wg_array(t_f32, c_1024);
    let (v_o_lds, _) = s.wg_array(t_f32, c_512);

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

    let r_nheads = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_h = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_stride = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let scale_u = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let r_scale = s.res(OP_BITCAST, t_f32, &[scale_u]);
    let r_off_proj = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_6);
    let r_off_out32 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_7);
    let r_off_out16 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_8);
    let r_mstarts = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_9);
    let r_mlens = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_10);
    let r_mtspan = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_11);
    let r_mtqoff = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_12);

    let wg = s.ld(t_vu3, v_wg);
    let tile_id = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 0]);
    let head = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 1]);
    let tid = s.ld(t_u32, v_li);
    let sg = s.shr(t_u32, tid, c_5);
    let lane = s.band(t_u32, tid, c_31);
    let lane_hi = s.iadd(t_u32, lane, c_32);

    let d = s.imul(t_u32, r_nheads, r_h);
    let two_d = s.shl(t_u32, d, c_1);
    let d4 = s.shr(t_u32, d, c_2);
    let h4 = s.shr(t_u32, r_h, c_2);
    let head_off = s.imul(t_u32, head, r_h);

    let ts_i = s.iadd(t_u32, r_mtspan, tile_id);
    let span_id = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, ts_i);
    let tq_i = s.iadd(t_u32, r_mtqoff, tile_id);
    let tile_qoff = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, tq_i);
    let ss_i = s.iadd(t_u32, r_mstarts, span_id);
    let s_start = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, ss_i);
    let sl_i = s.iadd(t_u32, r_mlens, span_id);
    let s_len = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, sl_i);

    let q_local = s.iadd(t_u32, tile_qoff, sg);
    let is_valid_q = s.ult(t_bool, q_local, s_len);
    let q_idx = s.iadd(t_u32, s_start, q_local);

    let has_lo = s.ult(t_bool, lane, r_h);
    let has_hi = s.ult(t_bool, lane_hi, r_h);
    let q_ok_lo = s.bin(OP_LOGICAL_AND, t_bool, is_valid_q, has_lo);
    let q_ok_hi = s.bin(OP_LOGICAL_AND, t_bool, is_valid_q, has_hi);

    let qs = s.imul(t_u32, q_idx, r_stride);
    let qt0 = s.iadd(t_u32, qs, two_d);
    let qt1 = s.iadd(t_u32, r_off_proj, qt0);
    let q_base = s.iadd(t_u32, qt1, head_off);
    let q0 = cond_load_f32(
        &mut s, t_u32, t_f32, t_bool, t_pf32_sb, v_act32, c_0, q_ok_lo, q_base, lane, c_f0,
    );
    let q1 = cond_load_f32(
        &mut s, t_u32, t_f32, t_bool, t_pf32_sb, v_act32, c_0, q_ok_hi, q_base, lane_hi, c_f0,
    );

    let ld_row = s.shr(t_u32, tid, c_4);
    let ld_col_blk = s.band(t_u32, tid, c_15);
    let ld_col0 = s.shl(t_u32, ld_col_blk, c_2);
    let ld_row_64 = s.imul(t_u32, ld_row, c_64);

    let lbl_pre = s.alloc();
    let lbl_ohdr = s.alloc();
    let lbl_obody = s.alloc();
    let lbl_ocont = s.alloc();
    let lbl_fin = s.alloc();
    s.op_f(OP_BRANCH, &[lbl_pre]);
    s.op_f(OP_LABEL, &[lbl_pre]);
    s.op_f(OP_BRANCH, &[lbl_ohdr]);

    s.op_f(OP_LABEL, &[lbl_ohdr]);
    let phi_kb = s.alloc();
    let phi_m = s.alloc();
    let phi_l = s.alloc();
    let phi_o0 = s.alloc();
    let phi_o1 = s.alloc();
    let kb_next = s.alloc();
    let m_next = s.alloc();
    let l_next = s.alloc();
    let o0_next = s.alloc();
    let o1_next = s.alloc();

    s.op_f(OP_PHI, &[t_u32, phi_kb, c_0, lbl_pre, kb_next, lbl_ocont]);
    s.op_f(OP_PHI, &[t_f32, phi_m, c_fneg, lbl_pre, m_next, lbl_ocont]);
    s.op_f(OP_PHI, &[t_f32, phi_l, c_f0, lbl_pre, l_next, lbl_ocont]);
    s.op_f(OP_PHI, &[t_f32, phi_o0, c_f0, lbl_pre, o0_next, lbl_ocont]);
    s.op_f(OP_PHI, &[t_f32, phi_o1, c_f0, lbl_pre, o1_next, lbl_ocont]);
    let o_cond = s.ult(t_bool, phi_kb, s_len);
    s.op_f(OP_LOOP_MERGE, &[lbl_fin, lbl_ocont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[o_cond, lbl_obody, lbl_fin]);

    s.op_f(OP_LABEL, &[lbl_obody]);
    let k_local = s.iadd(t_u32, phi_kb, ld_row);
    let valid_k = s.ult(t_bool, k_local, s_len);
    let k_tok = s.iadd(t_u32, s_start, k_local);
    let ks = s.imul(t_u32, k_tok, r_stride);
    let pks = s.iadd(t_u32, r_off_proj, ks);
    let k_base = s.iadd(t_u32, pks, head_off);
    let v_base = s.iadd(t_u32, k_base, d);
    for co in 0..4u32 {
        let col = if co == 0 {
            ld_col0
        } else {
            let cc = s.cu32(t_u32, co);
            s.iadd(t_u32, ld_col0, cc)
        };
        let col_ok = s.ult(t_bool, col, r_h);
        let ld_ok = s.bin(OP_LOGICAL_AND, t_bool, valid_k, col_ok);
        let kv = cond_load_f32(
            &mut s, t_u32, t_f32, t_bool, t_pf32_sb, v_act32, c_0, ld_ok, k_base, col, c_f0,
        );
        let vv = cond_load_f32(
            &mut s, t_u32, t_f32, t_bool, t_pf32_sb, v_act32, c_0, ld_ok, v_base, col, c_f0,
        );
        let lds_idx = s.iadd(t_u32, ld_row_64, col);
        s.st_wg(t_pf32_wg, v_k_lds, lds_idx, kv);
        s.st_wg(t_pf32_wg, v_v_lds, lds_idx, vv);
    }
    s.barrier_wg(t_u32);

    let rem = s.bin(OP_ISUB, t_u32, s_len, phi_kb);
    let rem_lt16 = s.ult(t_bool, rem, c_16);
    let tile_len = s.res(OP_SELECT, t_u32, &[rem_lt16, rem, c_16]);

    // Bc = 16 block-max and single rescaling per tile.
    let mut scores = [c_fneg; 16];
    let mut m_blk = c_fneg;
    for tk in 0..16u32 {
        let tk_c = s.cu32(t_u32, tk);
        let tk_64 = s.cu32(t_u32, tk * 64);
        let idx_lo = s.iadd(t_u32, tk_64, lane);
        let idx_hi = s.iadd(t_u32, tk_64, lane_hi);
        let k0 = s.ld_wg(t_f32, t_pf32_wg, v_k_lds, idx_lo);
        let k1 = s.ld_wg(t_f32, t_pf32_wg, v_k_lds, idx_hi);
        let p0 = s.fmul(t_f32, q0, k0);
        let p1 = s.fmul(t_f32, q1, k1);
        let prod = s.fadd(t_f32, p0, p1);
        let dot = s.res(OP_GROUP_NON_UNIFORM_FADD, t_f32, &[c_3, 0, prod]);
        let raw_score = s.fmul(t_f32, dot, r_scale);
        let tk_ok = s.ult(t_bool, tk_c, tile_len);
        let sc = s.res(OP_SELECT, t_f32, &[tk_ok, raw_score, c_fneg]);
        scores[tk as usize] = sc;
        m_blk = if tk == 0 {
            sc
        } else {
            s.ext_f(glsl, t_f32, GLSL_FMAX, &[m_blk, sc])
        };
    }

    let mn = s.ext_f(glsl, t_f32, GLSL_FMAX, &[phi_m, m_blk]);
    let dm = s.fsub(t_f32, phi_m, mn);
    let dml = s.fmul(t_f32, dm, c_log2e);
    let alpha = s.ext_f(glsl, t_f32, GLSL_EXP2, &[dml]);
    let mut l_acc = s.fmul(t_f32, phi_l, alpha);
    let mut o0_acc = s.fmul(t_f32, phi_o0, alpha);
    let mut o1_acc = s.fmul(t_f32, phi_o1, alpha);

    for tk in 0..16u32 {
        let tk_c = s.cu32(t_u32, tk);
        let tk_ok = s.ult(t_bool, tk_c, tile_len);
        let ds = s.fsub(t_f32, scores[tk as usize], mn);
        let dsl = s.fmul(t_f32, ds, c_log2e);
        let p_raw = s.ext_f(glsl, t_f32, GLSL_EXP2, &[dsl]);
        let p = s.res(OP_SELECT, t_f32, &[tk_ok, p_raw, c_f0]);
        let tk_64 = s.cu32(t_u32, tk * 64);
        let idx_lo = s.iadd(t_u32, tk_64, lane);
        let idx_hi = s.iadd(t_u32, tk_64, lane_hi);
        let v0 = s.ld_wg(t_f32, t_pf32_wg, v_v_lds, idx_lo);
        let v1 = s.ld_wg(t_f32, t_pf32_wg, v_v_lds, idx_hi);
        let pv0 = s.fmul(t_f32, p, v0);
        let pv1 = s.fmul(t_f32, p, v1);
        l_acc = s.fadd(t_f32, l_acc, p);
        o0_acc = s.fadd(t_f32, o0_acc, pv0);
        o1_acc = s.fadd(t_f32, o1_acc, pv1);
    }

    s.barrier_wg(t_u32);
    s.op_f(OP_FADD, &[t_f32, m_next, mn, c_f0]);
    s.op_f(OP_FADD, &[t_f32, l_next, l_acc, c_f0]);
    s.op_f(OP_FADD, &[t_f32, o0_next, o0_acc, c_f0]);
    s.op_f(OP_FADD, &[t_f32, o1_next, o1_acc, c_f0]);
    s.op_f(OP_BRANCH, &[lbl_ocont]);

    s.op_f(OP_LABEL, &[lbl_ocont]);
    s.op_f(OP_IADD, &[t_u32, kb_next, phi_kb, c_16]);
    s.op_f(OP_BRANCH, &[lbl_ohdr]);

    s.op_f(OP_LABEL, &[lbl_fin]);
    if write_f16 {
        let sg_64 = s.imul(t_u32, sg, c_64);
        let lbl_wv = s.alloc();
        let lbl_wve = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_wve, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[is_valid_q, lbl_wv, lbl_wve]);
        s.op_f(OP_LABEL, &[lbl_wv]);
        let inv_l = s.fdiv(t_f32, c_f1, phi_l);
        let out0 = s.fmul(t_f32, phi_o0, inv_l);
        let out1 = s.fmul(t_f32, phi_o1, inv_l);
        let l0 = s.iadd(t_u32, sg_64, lane);
        let l1 = s.iadd(t_u32, sg_64, lane_hi);
        let lbl_s0 = s.alloc();
        let lbl_s0e = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_s0e, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[has_lo, lbl_s0, lbl_s0e]);
        s.op_f(OP_LABEL, &[lbl_s0]);
        s.st_wg(t_pf32_wg, v_o_lds, l0, out0);
        s.op_f(OP_BRANCH, &[lbl_s0e]);
        s.op_f(OP_LABEL, &[lbl_s0e]);

        let lbl_s1 = s.alloc();
        let lbl_s1e = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_s1e, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[has_hi, lbl_s1, lbl_s1e]);
        s.op_f(OP_LABEL, &[lbl_s1]);
        s.st_wg(t_pf32_wg, v_o_lds, l1, out1);
        s.op_f(OP_BRANCH, &[lbl_s1e]);
        s.op_f(OP_LABEL, &[lbl_s1e]);
        s.op_f(OP_BRANCH, &[lbl_wve]);
        s.op_f(OP_LABEL, &[lbl_wve]);

        s.barrier_wg(t_u32);
        let in_h4 = s.ult(t_bool, lane, h4);
        let do_pack = s.bin(OP_LOGICAL_AND, t_bool, is_valid_q, in_h4);
        let lbl_pk = s.alloc();
        let lbl_pke = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_pke, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[do_pack, lbl_pk, lbl_pke]);
        s.op_f(OP_LABEL, &[lbl_pk]);
        let j0 = s.shl(t_u32, lane, c_2);
        let base_lds = s.iadd(t_u32, sg_64, j0);
        let mut hs = [0u32; 4];
        for k in 0..4u32 {
            let jk = if k == 0 {
                base_lds
            } else {
                let kc = s.cu32(t_u32, k);
                s.iadd(t_u32, base_lds, kc)
            };
            let f = s.ld_wg(t_f32, t_pf32_wg, v_o_lds, jk);
            hs[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, f);
        }
        let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
        let qd4 = s.imul(t_u32, q_idx, d4);
        let hh4 = s.imul(t_u32, head, h4);
        let t0 = s.iadd(t_u32, r_off_out16, qd4);
        let base16 = s.iadd(t_u32, t0, hh4);
        let off = s.iadd(t_u32, base16, lane);
        s.st_sb(t_pv4_sb, v_act16, c_0, off, hv);
        s.op_f(OP_BRANCH, &[lbl_pke]);
        s.op_f(OP_LABEL, &[lbl_pke]);
    } else {
        let lbl_wv = s.alloc();
        let lbl_wve = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_wve, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[is_valid_q, lbl_wv, lbl_wve]);
        s.op_f(OP_LABEL, &[lbl_wv]);
        let inv_l = s.fdiv(t_f32, c_f1, phi_l);
        let out0 = s.fmul(t_f32, phi_o0, inv_l);
        let out1 = s.fmul(t_f32, phi_o1, inv_l);
        let qd = s.imul(t_u32, q_idx, d);
        let t0 = s.iadd(t_u32, r_off_out32, qd);
        let base = s.iadd(t_u32, t0, head_off);
        let lbl_s0 = s.alloc();
        let lbl_s0e = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_s0e, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[has_lo, lbl_s0, lbl_s0e]);
        s.op_f(OP_LABEL, &[lbl_s0]);
        let i0 = s.iadd(t_u32, base, lane);
        s.st_sb(t_pf32_sb, v_act32, c_0, i0, out0);
        s.op_f(OP_BRANCH, &[lbl_s0e]);
        s.op_f(OP_LABEL, &[lbl_s0e]);

        let lbl_s1 = s.alloc();
        let lbl_s1e = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_s1e, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[has_hi, lbl_s1, lbl_s1e]);
        s.op_f(OP_LABEL, &[lbl_s1]);
        let i1 = s.iadd(t_u32, base, lane_hi);
        s.st_sb(t_pf32_sb, v_act32, c_0, i1, out1);
        s.op_f(OP_BRANCH, &[lbl_s1e]);
        s.op_f(OP_LABEL, &[lbl_s1e]);
        s.op_f(OP_BRANCH, &[lbl_wve]);
        s.op_f(OP_LABEL, &[lbl_wve]);
    }

    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}

/// Cooperative-matrix (`VK_KHR_cooperative_matrix` 16×16×16 FP16×FP16+FP32→FP32)
/// FlashAttention-2 (`Br = 32, Bc = 32`, workgroup `(64, 1, 1)` = 2 Wave32 subgroups).
/// `hd_tiles = H.div_ceil(16)` in `1..=4` (supports H=32, 36, 64).
/// Reads FP16 Q/K/V from `Act_f16` (binding 4) and writes FP16 output to `Act_f16`.
/// Push constants (13 × u32):
/// `[0]=num_tiles, [1]=num_spans, [2]=num_heads, [3]=H, [4]=qkv_stride, [5]=inv_sqrt_h_bits,
///  [6]=off_proj16_v4, [7]=off_out32(unused), [8]=off_out16_v4,
///  [9]=meta_span_starts, [10]=meta_span_lens, [11]=meta_tile_span, [12]=meta_tile_qoff`.
pub(super) fn emit_flash_attn_coop_f16(hd_tiles: usize) -> Vec<u32> {
    assert!((1..=4).contains(&hd_tiles));
    let hd_cols4 = (hd_tiles * 4) as u32;
    let hd_stride4 = hd_cols4 + 2; // +16 B bank-conflict padding

    let mut s = Spv::new(0x0001_0600);
    for c in [
        CAP_SHADER,
        CAP_FLOAT16,
        CAP_STORAGE_BUFFER_16BIT,
        CAP_STORAGE_UNIFORM_16,
        CAP_GROUP_NON_UNIFORM,
        CAP_GROUP_NON_UNIFORM_ARITHMETIC,
        CAP_VULKAN_MEMORY_MODEL,
        CAP_VULKAN_MEMORY_MODEL_DEV_SCOPE,
        CAP_COOP_MAT_KHR,
    ] {
        s.cap(c);
    }
    s.ext("SPV_KHR_cooperative_matrix");
    s.ext("SPV_KHR_16bit_storage");
    s.ext("SPV_KHR_vulkan_memory_model");
    let glsl = s.import_glsl();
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
    let c_31 = s.cu32(t_u32, 31);
    let c_32 = s.cu32(t_u32, 32);
    let c_512 = s.cu32(t_u32, 512);
    let c_hd_cols4 = s.cu32(t_u32, hd_cols4);
    let c_hd_stride4 = s.cu32(t_u32, hd_stride4);
    let c_kv_lds_len = s.cu32(t_u32, 32 * hd_stride4);
    let c_s_lds_len = s.cu32(t_u32, 2 * 16 * 32);
    let c_p_lds_len = s.cu32(t_u32, 2 * 16 * 10);
    let c_f0 = s.cf32(t_f32, 0.0);
    let c_f1 = s.cf32(t_f32, 1.0);
    let c_fneg = s.cf32(t_f32, -1e30);
    let c_log2e = s.cf32(t_f32, std::f32::consts::LOG2_E);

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
    let c_vf16_0 = s.alloc();
    Spv::emit(&mut s.types, OP_CONSTANT_NULL, &[t_vf16_4, c_vf16_0]);

    let (v_act16, t_pv4_sb) = s.storage_buf(t_vf16_4, 8, 4);
    let (v_meta, t_pu32_sb) = s.storage_buf(t_u32, 4, 5);
    let (v_pc, t_pu32_pc) = s.push_const_u32(t_u32, 13);

    let (v_k_lds, t_pv4_wg) = s.wg_array(t_vf16_4, c_kv_lds_len);
    let (v_v_lds, _) = s.wg_array(t_vf16_4, c_kv_lds_len);
    let (v_s_lds, t_pf32_wg) = s.wg_array(t_f32, c_s_lds_len);
    let (v_p_lds, _) = s.wg_array(t_vf16_4, c_p_lds_len);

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

    let r_nheads = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_2);
    let r_h = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_3);
    let r_stride = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_4);
    let scale_u = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_5);
    let r_scale = s.res(OP_BITCAST, t_f32, &[scale_u]);
    let r_off_proj = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_6);
    let r_off_out16 = s.ld_pc(t_u32, t_pu32_pc, v_pc, c_8);
    let r_mstarts = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_9);
    let r_mlens = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_10);
    let r_mtspan = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_11);
    let r_mtqoff = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, c_12);

    let wg = s.ld(t_vu3, v_wg);
    let tile_id = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 0]);
    let head = s.res(OP_COMPOSITE_EXTRACT, t_u32, &[wg, 1]);
    let tid = s.ld(t_u32, v_li);
    let sg = s.shr(t_u32, tid, c_5);
    let lane = s.band(t_u32, tid, c_31);

    let d = s.imul(t_u32, r_nheads, r_h);
    let d4 = s.shr(t_u32, d, c_2);
    let two_d4 = s.shl(t_u32, d4, c_1);
    let h4 = s.shr(t_u32, r_h, c_2);
    let r_stride4 = s.shr(t_u32, r_stride, c_2);
    let head_off4 = s.imul(t_u32, head, h4);

    let ts_i = s.iadd(t_u32, r_mtspan, tile_id);
    let span_id = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, ts_i);
    let tq_i = s.iadd(t_u32, r_mtqoff, tile_id);
    let tile_qoff = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, tq_i);
    let ss_i = s.iadd(t_u32, r_mstarts, span_id);
    let s_start = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, ss_i);
    let sl_i = s.iadd(t_u32, r_mlens, span_id);
    let s_len = s.ld_sb(t_u32, t_pu32_sb, v_meta, c_0, sl_i);

    let ld_row0 = s.shr(t_u32, tid, c_4);
    let ld_col4 = s.band(t_u32, tid, c_15);
    let in_hd_cols = s.ult(t_bool, ld_col4, c_hd_cols4);
    let in_h4 = s.ult(t_bool, ld_col4, h4);

    // 1. Load Q[32, H] cooperatively into v_k_lds, then into Q_mat[0..hd_tiles].
    let lbl_q_en = s.alloc();
    let lbl_q_ex = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_q_ex, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[in_hd_cols, lbl_q_en, lbl_q_ex]);
    s.op_f(OP_LABEL, &[lbl_q_en]);
    for r in 0..8u32 {
        let rc = s.cu32(t_u32, r * 4);
        let row = s.iadd(t_u32, ld_row0, rc);
        let q_local = s.iadd(t_u32, tile_qoff, row);
        let q_ok = s.ult(t_bool, q_local, s_len);
        let ld_ok = s.bin(OP_LOGICAL_AND, t_bool, q_ok, in_h4);
        let q_idx = s.iadd(t_u32, s_start, q_local);
        let qs4 = s.imul(t_u32, q_idx, r_stride4);
        let qt0 = s.iadd(t_u32, qs4, two_d4);
        let qt1 = s.iadd(t_u32, r_off_proj, qt0);
        let q_base4 = s.iadd(t_u32, qt1, head_off4);
        let qv4 = cond_load_vf16_4(
            &mut s, t_u32, t_vf16_4, t_pv4_sb, v_act16, c_0, ld_ok, q_base4, ld_col4, c_vf16_0,
        );
        let lds_r = s.imul(t_u32, row, c_hd_stride4);
        let lds_i = s.iadd(t_u32, lds_r, ld_col4);
        s.st_wg(t_pv4_wg, v_k_lds, lds_i, qv4);
    }
    s.op_f(OP_BRANCH, &[lbl_q_ex]);
    s.op_f(OP_LABEL, &[lbl_q_ex]);
    s.barrier_wg(t_u32);

    let sg_16 = s.imul(t_u32, sg, c_16);
    let sg_q_lds = s.imul(t_u32, sg_16, c_hd_stride4);
    let mut q_mats = [0u32; 4];
    for (kt, q_mat) in q_mats.iter_mut().enumerate().take(hd_tiles) {
        let off = if kt == 0 {
            sg_q_lds
        } else {
            let kc4 = s.cu32(t_u32, (kt * 4) as u32);
            s.iadd(t_u32, sg_q_lds, kc4)
        };
        let p = s.ac(t_pv4_wg, &[v_k_lds, off]);
        *q_mat = s.res(OP_COOP_MAT_LOAD_KHR, t_mat_a, &[p, c_0, c_hd_stride4]);
    }
    s.barrier_wg(t_u32);

    let sg_s_base = s.imul(t_u32, sg, c_512);
    let sg_p_row0 = s.imul(t_u32, sg_16, c_10);

    let lbl_pre = s.alloc();
    let lbl_ohdr = s.alloc();
    let lbl_obody = s.alloc();
    let lbl_ocont = s.alloc();
    let lbl_fin = s.alloc();
    s.op_f(OP_BRANCH, &[lbl_pre]);
    s.op_f(OP_LABEL, &[lbl_pre]);
    s.op_f(OP_BRANCH, &[lbl_ohdr]);

    s.op_f(OP_LABEL, &[lbl_ohdr]);
    let phi_kb = s.alloc();
    let kb_next = s.alloc();
    let phi_m: [u32; 16] = std::array::from_fn(|_| s.alloc());
    let phi_l: [u32; 16] = std::array::from_fn(|_| s.alloc());
    let phi_o_lo: [u32; 16] = std::array::from_fn(|_| s.alloc());
    let phi_o_hi: [u32; 16] = std::array::from_fn(|_| s.alloc());
    let m_next: [u32; 16] = std::array::from_fn(|_| s.alloc());
    let l_next: [u32; 16] = std::array::from_fn(|_| s.alloc());
    let o_lo_next: [u32; 16] = std::array::from_fn(|_| s.alloc());
    let o_hi_next: [u32; 16] = std::array::from_fn(|_| s.alloc());

    s.op_f(OP_PHI, &[t_u32, phi_kb, c_0, lbl_pre, kb_next, lbl_ocont]);
    for r in 0..16 {
        s.op_f(
            OP_PHI,
            &[t_f32, phi_m[r], c_fneg, lbl_pre, m_next[r], lbl_ocont],
        );
        s.op_f(
            OP_PHI,
            &[t_f32, phi_l[r], c_f0, lbl_pre, l_next[r], lbl_ocont],
        );
        s.op_f(
            OP_PHI,
            &[t_f32, phi_o_lo[r], c_f0, lbl_pre, o_lo_next[r], lbl_ocont],
        );
        if hd_tiles > 2 {
            s.op_f(
                OP_PHI,
                &[t_f32, phi_o_hi[r], c_f0, lbl_pre, o_hi_next[r], lbl_ocont],
            );
        }
    }
    let o_cond = s.ult(t_bool, phi_kb, s_len);
    s.op_f(OP_LOOP_MERGE, &[lbl_fin, lbl_ocont, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[o_cond, lbl_obody, lbl_fin]);

    s.op_f(OP_LABEL, &[lbl_obody]);
    // 2a. Cooperatively load K[32, H] and V[32, H] into v_k_lds / v_v_lds.
    let lbl_kv_en = s.alloc();
    let lbl_kv_ex = s.alloc();
    s.op_f(OP_SELECTION_MERGE, &[lbl_kv_ex, 0]);
    s.op_f(OP_BRANCH_CONDITIONAL, &[in_hd_cols, lbl_kv_en, lbl_kv_ex]);
    s.op_f(OP_LABEL, &[lbl_kv_en]);
    for r in 0..8u32 {
        let rc = s.cu32(t_u32, r * 4);
        let row = s.iadd(t_u32, ld_row0, rc);
        let k_local = s.iadd(t_u32, phi_kb, row);
        let k_ok = s.ult(t_bool, k_local, s_len);
        let ld_ok = s.bin(OP_LOGICAL_AND, t_bool, k_ok, in_h4);
        let k_tok = s.iadd(t_u32, s_start, k_local);
        let ks4 = s.imul(t_u32, k_tok, r_stride4);
        let pks4 = s.iadd(t_u32, r_off_proj, ks4);
        let k_base4 = s.iadd(t_u32, pks4, head_off4);
        let v_base4 = s.iadd(t_u32, k_base4, d4);
        let kv4 = cond_load_vf16_4(
            &mut s, t_u32, t_vf16_4, t_pv4_sb, v_act16, c_0, ld_ok, k_base4, ld_col4, c_vf16_0,
        );
        let vv4 = cond_load_vf16_4(
            &mut s, t_u32, t_vf16_4, t_pv4_sb, v_act16, c_0, ld_ok, v_base4, ld_col4, c_vf16_0,
        );
        let lds_r = s.imul(t_u32, row, c_hd_stride4);
        let lds_i = s.iadd(t_u32, lds_r, ld_col4);
        s.st_wg(t_pv4_wg, v_k_lds, lds_i, kv4);
        s.st_wg(t_pv4_wg, v_v_lds, lds_i, vv4);
    }
    s.op_f(OP_BRANCH, &[lbl_kv_ex]);
    s.op_f(OP_LABEL, &[lbl_kv_ex]);
    s.barrier_wg(t_u32);

    // 2b. WMMA S[16, 32] = Q[16, H] * K[32, H]^T
    for bc in 0..2u32 {
        let mut s_acc = c_mat_c0;
        let bc_row = s.cu32(t_u32, bc * 16 * hd_stride4);
        for (kt, &q_mat) in q_mats.iter().enumerate().take(hd_tiles) {
            let k_off = if kt == 0 {
                bc_row
            } else {
                let kc4 = s.cu32(t_u32, (kt * 4) as u32);
                s.iadd(t_u32, bc_row, kc4)
            };
            let p_k = s.ac(t_pv4_wg, &[v_k_lds, k_off]);
            let k_mat = s.res(OP_COOP_MAT_LOAD_KHR, t_mat_b, &[p_k, c_1, c_hd_stride4]);
            s_acc = s.res(OP_COOP_MAT_MUL_ADD_KHR, t_mat_c, &[q_mat, k_mat, s_acc]);
        }
        let s_off = if bc == 0 {
            sg_s_base
        } else {
            s.iadd(t_u32, sg_s_base, c_16)
        };
        let p_s = s.ac(t_pf32_wg, &[v_s_lds, s_off]);
        s.op_f(OP_COOP_MAT_STORE_KHR, &[p_s, s_acc, c_0, c_32]);
    }
    s.barrier_wg(t_u32);

    // 2c. Row-wise online softmax over 32 columns (32 lanes = 1 lane per column).
    let k_col = s.iadd(t_u32, phi_kb, lane);
    let valid_k = s.ult(t_bool, k_col, s_len);
    let mut alpha = [c_f0; 16];
    let mut l_blk_arr = [c_f0; 16];
    let mut l_scaled_arr = [c_f0; 16];
    for r in 0..16usize {
        let r32 = s.cu32(t_u32, (r * 32) as u32);
        let s_row = s.iadd(t_u32, sg_s_base, r32);
        let s_idx = s.iadd(t_u32, s_row, lane);
        let s_raw = s.ld_wg(t_f32, t_pf32_wg, v_s_lds, s_idx);
        let s_sc = s.fmul(t_f32, s_raw, r_scale);
        let s_val = s.res(OP_SELECT, t_f32, &[valid_k, s_sc, c_fneg]);
        let m_blk = s.res(OP_GROUP_NON_UNIFORM_FMAX, t_f32, &[c_3, 0, s_val]);
        let m_new = s.ext_f(glsl, t_f32, GLSL_FMAX, &[phi_m[r], m_blk]);
        s.op_f(OP_FADD, &[t_f32, m_next[r], m_new, c_f0]);
        let dm = s.fsub(t_f32, phi_m[r], m_new);
        let dml = s.fmul(t_f32, dm, c_log2e);
        alpha[r] = s.ext_f(glsl, t_f32, GLSL_EXP2, &[dml]);
        let ds = s.fsub(t_f32, s_val, m_new);
        let dsl = s.fmul(t_f32, ds, c_log2e);
        let p_raw = s.ext_f(glsl, t_f32, GLSL_EXP2, &[dsl]);
        let p_val = s.res(OP_SELECT, t_f32, &[valid_k, p_raw, c_f0]);
        l_blk_arr[r] = s.res(OP_GROUP_NON_UNIFORM_FADD, t_f32, &[c_3, 0, p_val]);
        l_scaled_arr[r] = s.fmul(t_f32, phi_l[r], alpha[r]);
        s.op_f(OP_FADD, &[t_f32, l_next[r], l_scaled_arr[r], l_blk_arr[r]]);
        s.st_wg(t_pf32_wg, v_s_lds, s_idx, p_val);
    }
    s.barrier_wg(t_u32);

    // 2d. Pack P[16, 32] f32 -> vec4<f16> in v_p_lds (stride 10 vec4<f16>).
    for it in 0..4u32 {
        let idx4 = if it == 0 {
            lane
        } else {
            let ic = s.cu32(t_u32, it * 32);
            s.iadd(t_u32, lane, ic)
        };
        let pr = s.shr(t_u32, idx4, c_3);
        let pc4 = s.band(t_u32, idx4, c_7);
        let pr32 = s.shl(t_u32, pr, c_5);
        let pc0 = s.shl(t_u32, pc4, c_2);
        let s_r = s.iadd(t_u32, sg_s_base, pr32);
        let s_b = s.iadd(t_u32, s_r, pc0);
        let mut hs = [0u32; 4];
        for k in 0..4u32 {
            let sk = if k == 0 {
                s_b
            } else {
                let kc = s.cu32(t_u32, k);
                s.iadd(t_u32, s_b, kc)
            };
            let pv = s.ld_wg(t_f32, t_pf32_wg, v_s_lds, sk);
            hs[k as usize] = s.res(OP_FCONVERT, t_f16, &[pv]);
        }
        let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
        let pr10 = s.imul(t_u32, pr, c_10);
        let p_r = s.iadd(t_u32, sg_p_row0, pr10);
        let p_i = s.iadd(t_u32, p_r, pc4);
        s.st_wg(t_pv4_wg, v_p_lds, p_i, hv);
    }
    s.barrier_wg(t_u32);

    // 2e. WMMA dO[16, H] = P[16, 32] * V[32, H]
    let p_p0 = s.ac(t_pv4_wg, &[v_p_lds, sg_p_row0]);
    let p_mat0 = s.res(OP_COOP_MAT_LOAD_KHR, t_mat_a, &[p_p0, c_0, c_10]);
    let sg_p_row4 = s.iadd(t_u32, sg_p_row0, c_4);
    let p_p1 = s.ac(t_pv4_wg, &[v_p_lds, sg_p_row4]);
    let p_mat1 = s.res(OP_COOP_MAT_LOAD_KHR, t_mat_a, &[p_p1, c_0, c_10]);

    let mut do_mats = [0u32; 4];
    let v_bc1_row = s.cu32(t_u32, 16 * hd_stride4);
    for (dt, do_mat) in do_mats.iter_mut().enumerate().take(hd_tiles) {
        let dt4 = s.cu32(t_u32, (dt * 4) as u32);
        let p_v0 = s.ac(t_pv4_wg, &[v_v_lds, dt4]);
        let v_mat0 = s.res(OP_COOP_MAT_LOAD_KHR, t_mat_b, &[p_v0, c_0, c_hd_stride4]);
        let acc0 = s.res(
            OP_COOP_MAT_MUL_ADD_KHR,
            t_mat_c,
            &[p_mat0, v_mat0, c_mat_c0],
        );
        let v1_off = s.iadd(t_u32, v_bc1_row, dt4);
        let p_v1 = s.ac(t_pv4_wg, &[v_v_lds, v1_off]);
        let v_mat1 = s.res(OP_COOP_MAT_LOAD_KHR, t_mat_b, &[p_v1, c_0, c_hd_stride4]);
        *do_mat = s.res(OP_COOP_MAT_MUL_ADD_KHR, t_mat_c, &[p_mat1, v_mat1, acc0]);
    }

    // 2f. Rescale phi_o and add dO via v_s_lds (low 32 cols, then high 32 cols if hd_tiles > 2).
    let p_do0 = s.ac(t_pf32_wg, &[v_s_lds, sg_s_base]);
    s.op_f(OP_COOP_MAT_STORE_KHR, &[p_do0, do_mats[0], c_0, c_32]);
    if hd_tiles >= 2 {
        let sg_s_hi = s.iadd(t_u32, sg_s_base, c_16);
        let p_do1 = s.ac(t_pf32_wg, &[v_s_lds, sg_s_hi]);
        s.op_f(OP_COOP_MAT_STORE_KHR, &[p_do1, do_mats[1], c_0, c_32]);
    }
    s.barrier_wg(t_u32);
    for r in 0..16usize {
        let r32 = s.cu32(t_u32, (r * 32) as u32);
        let s_row = s.iadd(t_u32, sg_s_base, r32);
        let s_idx = s.iadd(t_u32, s_row, lane);
        let dv = s.ld_wg(t_f32, t_pf32_wg, v_s_lds, s_idx);
        let os = s.fmul(t_f32, phi_o_lo[r], alpha[r]);
        s.op_f(OP_FADD, &[t_f32, o_lo_next[r], os, dv]);
    }
    s.barrier_wg(t_u32);

    if hd_tiles > 2 {
        let p_do2 = s.ac(t_pf32_wg, &[v_s_lds, sg_s_base]);
        s.op_f(OP_COOP_MAT_STORE_KHR, &[p_do2, do_mats[2], c_0, c_32]);
        if hd_tiles == 4 {
            let sg_s_hi = s.iadd(t_u32, sg_s_base, c_16);
            let p_do3 = s.ac(t_pf32_wg, &[v_s_lds, sg_s_hi]);
            s.op_f(OP_COOP_MAT_STORE_KHR, &[p_do3, do_mats[3], c_0, c_32]);
        }
        s.barrier_wg(t_u32);
        for r in 0..16usize {
            let r32 = s.cu32(t_u32, (r * 32) as u32);
            let s_row = s.iadd(t_u32, sg_s_base, r32);
            let s_idx = s.iadd(t_u32, s_row, lane);
            let dv = s.ld_wg(t_f32, t_pf32_wg, v_s_lds, s_idx);
            let os = s.fmul(t_f32, phi_o_hi[r], alpha[r]);
            s.op_f(OP_FADD, &[t_f32, o_hi_next[r], os, dv]);
        }
        s.barrier_wg(t_u32);
    }

    s.op_f(OP_BRANCH, &[lbl_ocont]);
    s.op_f(OP_LABEL, &[lbl_ocont]);
    s.op_f(OP_IADD, &[t_u32, kb_next, phi_kb, c_32]);
    s.op_f(OP_BRANCH, &[lbl_ohdr]);

    // 3. Finalize: O * (1 / l) -> vec4<f16> in Act_f16[off_out16_v4].
    s.op_f(OP_LABEL, &[lbl_fin]);
    let inv_l: [u32; 16] = std::array::from_fn(|r| s.fdiv(t_f32, c_f1, phi_l[r]));
    for r in 0..16usize {
        let r32 = s.cu32(t_u32, (r * 32) as u32);
        let s_row = s.iadd(t_u32, sg_s_base, r32);
        let s_idx = s.iadd(t_u32, s_row, lane);
        let v = s.fmul(t_f32, phi_o_lo[r], inv_l[r]);
        s.st_wg(t_pf32_wg, v_s_lds, s_idx, v);
    }
    s.barrier_wg(t_u32);

    let sg_qoff = s.iadd(t_u32, tile_qoff, sg_16);
    for it in 0..4u32 {
        let idx4 = if it == 0 {
            lane
        } else {
            let ic = s.cu32(t_u32, it * 32);
            s.iadd(t_u32, lane, ic)
        };
        let pr = s.shr(t_u32, idx4, c_3);
        let pc4 = s.band(t_u32, idx4, c_7);
        let q_local = s.iadd(t_u32, sg_qoff, pr);
        let q_ok = s.ult(t_bool, q_local, s_len);
        let c_ok = s.ult(t_bool, pc4, h4);
        let st_ok = s.bin(OP_LOGICAL_AND, t_bool, q_ok, c_ok);
        let lbl_w = s.alloc();
        let lbl_we = s.alloc();
        s.op_f(OP_SELECTION_MERGE, &[lbl_we, 0]);
        s.op_f(OP_BRANCH_CONDITIONAL, &[st_ok, lbl_w, lbl_we]);
        s.op_f(OP_LABEL, &[lbl_w]);
        let pr32 = s.shl(t_u32, pr, c_5);
        let pc0 = s.shl(t_u32, pc4, c_2);
        let s_r = s.iadd(t_u32, sg_s_base, pr32);
        let s_b = s.iadd(t_u32, s_r, pc0);
        let mut hs = [0u32; 4];
        for k in 0..4u32 {
            let sk = if k == 0 {
                s_b
            } else {
                let kc = s.cu32(t_u32, k);
                s.iadd(t_u32, s_b, kc)
            };
            let f = s.ld_wg(t_f32, t_pf32_wg, v_s_lds, sk);
            hs[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, f);
        }
        let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
        let q_idx = s.iadd(t_u32, s_start, q_local);
        let qd4 = s.imul(t_u32, q_idx, d4);
        let t0 = s.iadd(t_u32, r_off_out16, qd4);
        let t1 = s.iadd(t_u32, t0, head_off4);
        let off = s.iadd(t_u32, t1, pc4);
        s.st_sb(t_pv4_sb, v_act16, c_0, off, hv);
        s.op_f(OP_BRANCH, &[lbl_we]);
        s.op_f(OP_LABEL, &[lbl_we]);
    }

    if hd_tiles > 2 {
        s.barrier_wg(t_u32);
        for r in 0..16usize {
            let r32 = s.cu32(t_u32, (r * 32) as u32);
            let s_row = s.iadd(t_u32, sg_s_base, r32);
            let s_idx = s.iadd(t_u32, s_row, lane);
            let v = s.fmul(t_f32, phi_o_hi[r], inv_l[r]);
            s.st_wg(t_pf32_wg, v_s_lds, s_idx, v);
        }
        s.barrier_wg(t_u32);
        for it in 0..4u32 {
            let idx4 = if it == 0 {
                lane
            } else {
                let ic = s.cu32(t_u32, it * 32);
                s.iadd(t_u32, lane, ic)
            };
            let pr = s.shr(t_u32, idx4, c_3);
            let pc4 = s.band(t_u32, idx4, c_7);
            let col4 = s.iadd(t_u32, pc4, c_8);
            let q_local = s.iadd(t_u32, sg_qoff, pr);
            let q_ok = s.ult(t_bool, q_local, s_len);
            let c_ok = s.ult(t_bool, col4, h4);
            let st_ok = s.bin(OP_LOGICAL_AND, t_bool, q_ok, c_ok);
            let lbl_w = s.alloc();
            let lbl_we = s.alloc();
            s.op_f(OP_SELECTION_MERGE, &[lbl_we, 0]);
            s.op_f(OP_BRANCH_CONDITIONAL, &[st_ok, lbl_w, lbl_we]);
            s.op_f(OP_LABEL, &[lbl_w]);
            let pr32 = s.shl(t_u32, pr, c_5);
            let pc0 = s.shl(t_u32, pc4, c_2);
            let s_r = s.iadd(t_u32, sg_s_base, pr32);
            let s_b = s.iadd(t_u32, s_r, pc0);
            let mut hs = [0u32; 4];
            for k in 0..4u32 {
                let sk = if k == 0 {
                    s_b
                } else {
                    let kc = s.cu32(t_u32, k);
                    s.iadd(t_u32, s_b, kc)
                };
                let f = s.ld_wg(t_f32, t_pf32_wg, v_s_lds, sk);
                hs[k as usize] = s.f32_to_f16_clamped(glsl, t_f32, t_f16, f);
            }
            let hv = s.res(OP_COMPOSITE_CONSTRUCT, t_vf16_4, &hs);
            let q_idx = s.iadd(t_u32, s_start, q_local);
            let qd4 = s.imul(t_u32, q_idx, d4);
            let t0 = s.iadd(t_u32, r_off_out16, qd4);
            let t1 = s.iadd(t_u32, t0, head_off4);
            let off = s.iadd(t_u32, t1, col4);
            s.st_sb(t_pv4_sb, v_act16, c_0, off, hv);
            s.op_f(OP_BRANCH, &[lbl_we]);
            s.op_f(OP_LABEL, &[lbl_we]);
        }
    }

    s.op_f(OP_RETURN, &[]);
    s.op_f(OP_FUNCTION_END, &[]);
    s.build()
}
