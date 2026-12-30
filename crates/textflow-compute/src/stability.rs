//! Partition agreement over the same observations in the same order.
//! The contingency counts are independent of the numeric labels.
use foldhash::HashMap;

pub(crate) fn adjusted_rand(a: &[usize], b: &[usize]) -> f64 {
    assert_eq!(a.len(), b.len(), "partitions must cover the same samples");
    let small = a.iter().all(|&x| x < 32) && b.iter().all(|&y| y < 32);
    let (same, x, y) = if small {
        let mut rows = [0usize; 32];
        let mut cols = [0usize; 32];
        let mut joint = [0usize; 1024];
        for (&i, &j) in a.iter().zip(b) {
            rows[i] += 1;
            cols[j] += 1;
            joint[i * 32 + j] += 1;
        }
        let c2 = |n: usize| (n as u128) * (n.saturating_sub(1) as u128) / 2;
        let same: u128 = joint.iter().map(|&n| c2(n)).sum();
        let x: u128 = rows.iter().map(|&n| c2(n)).sum();
        let y: u128 = cols.iter().map(|&n| c2(n)).sum();
        (same as f64, x as f64, y as f64)
    } else {
        let mut joint = HashMap::<(usize, usize), usize>::default();
        let mut rows = HashMap::<usize, usize>::default();
        let mut cols = HashMap::<usize, usize>::default();
        let (mut same, mut x, mut y) = (0., 0., 0.);
        for (&i, &j) in a.iter().zip(b) {
            let n = joint.entry((i, j)).or_default();
            let r = rows.entry(i).or_default();
            let c = cols.entry(j).or_default();
            same += *n as f64;
            x += *r as f64;
            y += *c as f64;
            *n += 1;
            *r += 1;
            *c += 1;
        }
        (same, x, y)
    };
    let pairs = a.len() as f64 * a.len().saturating_sub(1) as f64 / 2.;
    if pairs == 0. || (x == y && x == same) {
        return 1.;
    }
    let expected = x * y / pairs;
    let denom = (x + y) * 0.5 - expected;
    if denom == 0. {
        1.
    } else {
        ((same - expected) / denom).clamp(-1., 1.)
    }
}

#[cfg(test)]
mod tests {
    use super::adjusted_rand;
    #[test]
    fn renumbering_is_not_a_change_of_partition() {
        let labels = [2, 2, 7, 7];
        assert_eq!(adjusted_rand(&labels, &[98, 98, 1, 1]), 1.);
        assert!((adjusted_rand(&labels, &[0, 1, 0, 1]) + 0.5).abs() < 1e-14);
        assert_eq!(adjusted_rand(&labels, &[0; 4]), 0.);
        assert_eq!(adjusted_rand(&[42], &[usize::MAX]), 1.);
    }
}
