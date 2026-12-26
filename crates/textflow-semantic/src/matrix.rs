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
        let norm2 = dot(row, row);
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
