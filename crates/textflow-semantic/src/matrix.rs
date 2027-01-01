//! Unit vector views borrow the worker's buffers. We keep one reciprocal norm
//! per document; no extra embedding matrix is needed to compare two rows.
use anyhow::{Result, ensure};

#[derive(Debug, Clone, Copy)]
pub(super) struct Unit<'a> {
    pub row: &'a [f32],
    pub scale: f64,
}

/// Independent lanes permit SIMD vectorization without fast-math. Every
/// architecture and every thread reduces lanes in the same order.
#[inline(always)]
fn dot(a: &[f32], b: &[f32]) -> f64 {
    debug_assert_eq!(a.len(), b.len());
    let (a, tail_a) = a.as_chunks::<16>();
    let (b, tail_b) = b.as_chunks::<16>();
    let mut lanes = [0f32; 16];
    for (a, b) in a.iter().zip(b) {
        for lane in 0..16 {
            lanes[lane] += a[lane] * b[lane];
        }
    }
    for i in 0..tail_a.len() {
        lanes[i] += tail_a[i] * tail_b[i];
    }
    lanes.into_iter().map(f64::from).sum()
}

// Rust's ordinary multiply and add keep the existing lane order and rounding.
// These entry points specialize the same bounds-checked kernel on x86-64.
macro_rules! dispatch {
    ($name:ident, $portable:ident, $avx:ident, $wide:ident, ($($arg:ident: $ty:ty),*) -> $ret:ty) => {
        #[cfg(target_arch = "x86_64")]
        #[target_feature(enable = "avx2")]
        fn $avx(self, $($arg:$ty),*) -> $ret {
            self.$portable($($arg),*)
        }
        #[cfg(target_arch = "x86_64")]
        #[target_feature(enable = "avx512f")]
        fn $wide(self, $($arg:$ty),*) -> $ret {
            self.$portable($($arg),*)
        }

        #[inline]
        pub fn $name(self, $($arg:$ty),*) -> $ret {
            #[cfg(target_arch = "x86_64")]
            if self.row.len() >= 64 {
                // SAFETY: the runtime feature checks match the functions above.
                #[allow(unsafe_code)]
                unsafe {
                    if is_x86_feature_detected!("avx512f") {
                        return self.$wide($($arg),*);
                    }
                    if is_x86_feature_detected!("avx2") {
                        return self.$avx($($arg),*);
                    }
                }
            }
            self.$portable($($arg),*)
        }
    };
}

impl<'a> Unit<'a> {
    dispatch!(similarity, similarity_portable, pair_avx2, pair_avx512, (other: Self) -> f32);
    dispatch!(similarity_2, similarity_2_portable, two_avx2, two_avx512, (a:Self, b:Self) -> (f32,f32));
    dispatch!(similarity_4, similarity_4_portable, four_avx2, four_avx512, (targets:[Self;4]) -> [f32;4]);
    // Complete off-diagonal blocks have even height. Share all four target
    // loads between two queries while keeping each row's reduction independent.
    dispatch!(tile, tile_portable, tile_avx2, tile_avx512, (second:Self, targets:[Self;4]) -> [[f32;4];2]);

    #[inline(always)]
    fn tile_portable(self, second: Self, targets: [Self; 4]) -> [[f32; 4]; 2] {
        let (a, tail) = self.row.as_chunks::<16>();
        if !tail.is_empty() || self.row.len() < 64 {
            return [
                self.similarity_4_portable(targets),
                second.similarity_4_portable(targets),
            ];
        }
        let b = second.row.as_chunks::<16>().0;
        let [x, y, z, w] = targets.map(|t| t.row.as_chunks::<16>().0);
        let mut ax = [0f32; 16];
        let mut ay = ax;
        let mut az = ax;
        let mut aw = ax;
        let mut bx = ax;
        let mut by = ax;
        let mut bz = ax;
        let mut bw = ax;
        for (((((a, b), x), y), z), w) in a.iter().zip(b).zip(x).zip(y).zip(z).zip(w) {
            for i in 0..16 {
                ax[i] += a[i] * x[i];
                ay[i] += a[i] * y[i];
                az[i] += a[i] * z[i];
                aw[i] += a[i] * w[i];
                bx[i] += b[i] * x[i];
                by[i] += b[i] * y[i];
                bz[i] += b[i] * z[i];
                bw[i] += b[i] * w[i];
            }
        }
        let finish = |lanes: [f32; 16], scale: f64| {
            (lanes.into_iter().map(f64::from).sum::<f64>() * scale).clamp(-1., 1.) as f32
        };
        let [s, t, u, v] = targets.map(|t| t.scale);
        [
            [
                finish(ax, self.scale * s),
                finish(ay, self.scale * t),
                finish(az, self.scale * u),
                finish(aw, self.scale * v),
            ],
            [
                finish(bx, second.scale * s),
                finish(by, second.scale * t),
                finish(bz, second.scale * u),
                finish(bw, second.scale * v),
            ],
        ]
    }

    pub fn new(row: &'a [f32], id: &str) -> Result<Self> {
        let mut norm2 = dot(row, row);
        if norm2 == 0.0 || !norm2.is_finite() {
            norm2 = row.iter().map(|&x| (x as f64) * (x as f64)).sum();
        }
        ensure!(
            norm2.is_finite() && norm2 >= f32::MIN_POSITIVE as f64,
            "向量 {id} 为空、范数异常或包含无效数值"
        );
        Ok(Self {
            row,
            scale: norm2.sqrt().recip(),
        })
    }

    #[inline(always)]
    fn similarity_portable(self, other: Self) -> f32 {
        let s = dot(self.row, other.row) * (self.scale * other.scale);
        s.clamp(-1., 1.) as f32
    }

    /// Compare one query against two targets in a single pass over `self.row`
    /// (fits comfortably in 8 XMM registers on baseline x86_64 SSE2), preserving
    /// the exact 16-lane reduction order of `dot()`.
    #[inline(always)]
    fn similarity_2_portable(self, a: Self, b: Self) -> (f32, f32) {
        let q = self.row;
        let (qc, qt) = q.as_chunks::<16>();
        let (ac, at) = a.row.as_chunks::<16>();
        let (bc, bt) = b.row.as_chunks::<16>();
        let mut l0 = [0f32; 16];
        let mut l1 = [0f32; 16];
        for ((qv, av), bv) in qc.iter().zip(ac).zip(bc) {
            for lane in 0..16 {
                let x = qv[lane];
                l0[lane] += x * av[lane];
                l1[lane] += x * bv[lane];
            }
        }
        for (i, ((&qx, &ax), &bx)) in qt.iter().zip(at).zip(bt).enumerate() {
            l0[i] += qx * ax;
            l1[i] += qx * bx;
        }
        let s0 = l0.into_iter().map(f64::from).sum::<f64>() * (self.scale * a.scale);
        let s1 = l1.into_iter().map(f64::from).sum::<f64>() * (self.scale * b.scale);
        (s0.clamp(-1., 1.) as f32, s1.clamp(-1., 1.) as f32)
    }

    /// Compare one query against four targets in a single pass over `self.row`,
    /// preserving the exact 16-lane reduction order of `dot()`.
    #[inline(always)]
    fn similarity_4_portable(self, targets: [Self; 4]) -> [f32; 4] {
        let a = self.row;
        let (a_chunks, a_tail) = a.as_chunks::<16>();
        let (t0, t0_tail) = targets[0].row.as_chunks::<16>();
        let (t1, t1_tail) = targets[1].row.as_chunks::<16>();
        let (t2, t2_tail) = targets[2].row.as_chunks::<16>();
        let (t3, t3_tail) = targets[3].row.as_chunks::<16>();
        let mut l0 = [0f32; 16];
        let mut l1 = [0f32; 16];
        let mut l2 = [0f32; 16];
        let mut l3 = [0f32; 16];
        for ((((ac, b0), b1), b2), b3) in a_chunks.iter().zip(t0).zip(t1).zip(t2).zip(t3) {
            for lane in 0..16 {
                let av = ac[lane];
                l0[lane] += av * b0[lane];
                l1[lane] += av * b1[lane];
                l2[lane] += av * b2[lane];
                l3[lane] += av * b3[lane];
            }
        }
        for (i, ((((&av, &b0), &b1), &b2), &b3)) in a_tail
            .iter()
            .zip(t0_tail)
            .zip(t1_tail)
            .zip(t2_tail)
            .zip(t3_tail)
            .enumerate()
        {
            l0[i] += av * b0;
            l1[i] += av * b1;
            l2[i] += av * b2;
            l3[i] += av * b3;
        }
        let s0 = l0.into_iter().map(f64::from).sum::<f64>() * (self.scale * targets[0].scale);
        let s1 = l1.into_iter().map(f64::from).sum::<f64>() * (self.scale * targets[1].scale);
        let s2 = l2.into_iter().map(f64::from).sum::<f64>() * (self.scale * targets[2].scale);
        let s3 = l3.into_iter().map(f64::from).sum::<f64>() * (self.scale * targets[3].scale);
        [
            s0.clamp(-1., 1.) as f32,
            s1.clamp(-1., 1.) as f32,
            s2.clamp(-1., 1.) as f32,
            s3.clamp(-1., 1.) as f32,
        ]
    }

    pub fn iter(self) -> impl Iterator<Item = f64> + 'a {
        self.row.iter().map(move |&x| (x as f64) * self.scale)
    }
}

/// Return cosine in [-1,1]. Reject invalid or zero vectors instead of silently
/// assigning them a similarity of zero (or a null in a JSON table).
pub fn cosine(a: &[f32], b: &[f32]) -> Result<f32> {
    ensure!(a.len() == b.len(), "比较向量的维数不一致");
    Ok(Unit::new(a, "A")?.similarity(Unit::new(b, "B")?))
}

pub(super) fn distance(similarity: f32) -> f32 {
    (2.0 * (1.0 - similarity)).max(0.0).sqrt()
}

/// Small deterministic generator for fixed analysis schedules, never for keys.
pub(super) struct Sequence(u64);

impl Sequence {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut v = self.0;
        v = (v ^ (v >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        v = (v ^ (v >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        v ^ (v >> 31)
    }
    pub fn index(&mut self, len: usize) -> usize {
        ((self.next() as u128 * len as u128) >> 64) as usize
    }
    pub fn uniform(&mut self) -> f64 {
        (self.next() >> 11) as f64 / ((1u64 << 53) as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_dispatches_reproduce_ordered_scalar_products() -> Result<()> {
        let mut rng = Sequence::new(8080);
        for dim in [
            1, 2, 3, 15, 16, 17, 31, 32, 33, 63, 64, 65, 96, 384, 512, 513, 768, 1024,
        ] {
            let vectors: Vec<Vec<_>> = (0..6)
                .map(|id| {
                    (0..dim)
                        .map(|j| match (id, j) {
                            (0, _) => 1.,
                            (1, i) if i % 2 == 0 => -1.,
                            (1, _) => 1.,
                            (_, 1) => -0.,
                            _ => (rng.uniform() - 0.5) as f32,
                        })
                        .collect()
                })
                .collect();
            let units: Vec<_> = vectors
                .iter()
                .map(|v| Unit::new(v, "test"))
                .collect::<Result<_>>()?;
            let a = units[0];
            let b = units[2];
            let target = [units[1], units[3], units[4], units[5]];
            let expected = [a, b].map(|q| target.map(|t| q.similarity_portable(t).to_bits()));
            let bits = |v: [[f32; 4]; 2]| v.map(|r| r.map(f32::to_bits));
            assert_eq!(bits(a.tile(b, target)), expected);
            assert_eq!(a.similarity_4(target).map(f32::to_bits), expected[0]);
            #[cfg(target_arch = "x86_64")]
            {
                macro_rules! verify {
                    ($feature:tt,$one:ident,$two:ident,$four:ident,$tile:ident) => {
                        if is_x86_feature_detected!($feature) {
                            // SAFETY: only execute the matching locally supported variant.
                            #[allow(unsafe_code)]
                            unsafe {
                                assert_eq!(a.$one(target[0]).to_bits(), expected[0][0]);
                                let (x, y) = a.$two(target[0], target[1]);
                                assert_eq!([x.to_bits(), y.to_bits()], expected[0][..2]);
                                assert_eq!(a.$four(target).map(f32::to_bits), expected[0]);
                                assert_eq!(bits(a.$tile(b, target)), expected);
                            }
                        }
                    };
                }
                verify!("avx2", pair_avx2, two_avx2, four_avx2, tile_avx2);
                verify!("avx512f", pair_avx512, two_avx512, four_avx512, tile_avx512);
            }
        }
        Ok(())
    }
}
