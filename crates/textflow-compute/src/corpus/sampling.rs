//! Seeded sampling without replacement. Match the integer-seeded MT19937
//! sequence, random bit rejection and pool/set selection used by existing
//! workflows, including their final sort into input order.
use std::collections::HashSet;
pub(super) fn shuffle(total: usize, seed: i64) -> Vec<usize> {
    let mut rng = Generator::new(seed.unsigned_abs());
    let mut order = (0..total).collect::<Vec<_>>();
    for i in (1..total).rev() {
        order.swap(i, rng.below(i + 1));
    }
    order
}

pub(super) fn choose(total: usize, n: usize, seed: i64) -> Vec<usize> {
    if n >= total {
        return (0..total).collect();
    }
    let mut rng = Generator::new(seed.unsigned_abs());
    let mut limit = 21;
    if n > 5 {
        let mut size = 1usize;
        while size < n.saturating_mul(3) {
            size = size.saturating_mul(4)
        }
        limit = size.saturating_add(21);
    }
    let mut selected = if total <= limit {
        let mut pool = (0..total).collect::<Vec<_>>();
        (0..n)
            .map(|_| {
                let pos = rng.below(pool.len());
                pool.swap_remove(pos)
            })
            .collect::<Vec<_>>()
    } else {
        let mut chosen = HashSet::with_capacity(n);
        while chosen.len() < n {
            chosen.insert(rng.below(total));
        }
        chosen.into_iter().collect()
    };
    selected.sort_unstable();
    selected
}

struct Generator {
    x: [u32; 624],
    cursor: usize,
}
impl Generator {
    fn new(seed: u64) -> Self {
        let key = [seed as u32, (seed >> 32) as u32];
        let words = if key[1] == 0 { 1 } else { 2 };
        let mut x = [0u32; 624];
        x[0] = 19650218;
        let mix = |v: u32, m: u32| (v ^ (v >> 30)).wrapping_mul(m);
        for i in 1..624 {
            x[i] = mix(x[i - 1], 1812433253).wrapping_add(i as u32);
        }
        let mut i = 1;
        for j in 0..624 {
            let a = j % words;
            x[i] = (x[i] ^ mix(x[i - 1], 1664525))
                .wrapping_add(key[a])
                .wrapping_add(a as u32);
            i += 1;
            if i == 624 {
                x[0] = x[623];
                i = 1;
            }
        }
        for _ in 0..623 {
            x[i] = (x[i] ^ mix(x[i - 1], 1566083941)).wrapping_sub(i as u32);
            i += 1;
            if i == 624 {
                x[0] = x[623];
                i = 1;
            }
        }
        x[0] = 1 << 31;
        Self { x, cursor: 624 }
    }
    fn next(&mut self) -> u32 {
        if self.cursor == 624 {
            let x = &mut self.x;
            for i in 0..624 {
                let z = (x[i] & 0x80000000) | (x[(i + 1) % 624] & 0x7fffffff);
                x[i] = x[(i + 397) % 624] ^ (z >> 1) ^ if z & 1 == 1 { 0x9908b0df } else { 0 };
            }
            self.cursor = 0;
        }
        let mut y = self.x[self.cursor];
        self.cursor += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c5680;
        y ^= (y << 15) & 0xefc60000;
        y ^ (y >> 18)
    }
    fn below(&mut self, n: usize) -> usize {
        let bits = usize::BITS - n.leading_zeros();
        loop {
            let raw = self.next();
            let v = if bits <= 32 {
                (raw >> (32 - bits)) as u64
            } else {
                (raw as u64) | (((self.next() >> (64 - bits)) as u64) << 32)
            };
            if v < n as u64 {
                return v as usize;
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_rows_as_existing_integer_seeded_workflows() {
        assert_eq!(choose(10, 3, 42), [0, 1, 4]);
        assert_eq!(choose(200, 3, 1), [34, 145, 195]);
        assert_eq!(choose(123, 4, (1 << 42) + 43), [41, 62, 94, 120]);
        assert_eq!(choose(12, 8, -6), [0, 1, 4, 7, 8, 9, 10, 11]);
        for (n, k, s, checksum) in [(240, 180, 202601, 2600519), (360, 260, 202603, 8080980)] {
            let selected = choose(n, k, s);
            assert_eq!(selected.len(), k);
            assert!(selected.windows(2).all(|v| v[0] < v[1]));
            assert_eq!(
                selected
                    .iter()
                    .enumerate()
                    .map(|(i, v)| i * v)
                    .sum::<usize>(),
                checksum
            );
        }
    }
}
