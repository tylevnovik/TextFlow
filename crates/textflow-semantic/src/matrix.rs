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
#[inline]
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

impl<'a> Unit<'a> {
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

    #[inline]
    pub fn similarity(self, other: Self) -> f32 {
        let s = dot(self.row, other.row) * (self.scale * other.scale);
        s.clamp(-1., 1.) as f32
    }

    /// Compare one query against two targets in a single pass over `self.row`
    /// (fits comfortably in 8 XMM registers on baseline x86_64 SSE2), preserving
    /// the exact 16-lane reduction order of `dot()`.
    #[inline]
    pub fn similarity_2(self, a: Self, b: Self) -> (f32, f32) {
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
    #[inline]
    pub fn similarity_4(self, targets: [Self; 4]) -> [f32; 4] {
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
