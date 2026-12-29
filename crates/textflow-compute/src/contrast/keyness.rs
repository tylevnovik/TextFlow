//! Unsigned, two-sided G² test on the observed 2×2 table. The displayed
//! smoothing choice never enters this calculation or the testing family.
use super::PAdjustment;

pub(super) struct Test {
    pub g2: f64,
    pub expected_min: f64,
    pub p: Option<f64>,
    pub adjusted: Option<f64>,
}

impl Test {
    pub fn new(a: usize, n: usize, b: usize, m: usize) -> Self {
        debug_assert!(a <= n && b <= m && n != 0 && m != 0);
        // Work directly with the four cells. Computing by subtraction of
        // large x·ln(x) terms loses precision for nearly equal frequencies.
        let cells = [(a, n), (n - a, n), (b, m), (m - b, m)];
        let mut expected_min = f64::INFINITY;
        let mut sum = 0.;
        for (i, (observed, row_total)) in cells.into_iter().enumerate() {
            let column_total = if i % 2 == 0 { a + b } else { (n - a) + (m - b) };
            let expected = column_total as f64 * row_total as f64 / (n as f64 + m as f64);
            expected_min = expected_min.min(expected);
            if observed > 0 {
                let x = observed as f64;
                sum += x * ((x - expected) / expected).ln_1p();
            }
        }
        let g2 = (2. * sum).max(0.);
        // Survival function of χ²(1). A zero marginal means no testable
        // variation. Do not include such terms in the multiplicity adjustment.
        let p = (expected_min > 0.).then(|| libm::erfc((g2 / 2.).sqrt()));
        Self {
            g2,
            expected_min,
            p,
            adjusted: None,
        }
    }

    pub fn note(&self) -> &'static str {
        if self.p.is_none() {
            "没有可检验的变异"
        } else if self.expected_min < 5. {
            "期望频数小于 5，近似 p 值需谨慎"
        } else {
            "卡方近似"
        }
    }
}

/// One family per comparison. Correct *before* filtering on rate difference
/// or significance, so tightening either threshold does not change q-values.
pub(super) fn adjust<'a>(tests: impl Iterator<Item = &'a mut Test>, method: PAdjustment) -> usize {
    let mut family = tests
        .filter_map(|t| Some((t.p?, &mut t.adjusted)))
        .collect::<Vec<_>>();
    let count = family.len();
    if method == PAdjustment::Bh {
        family.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    }
    let mut upper: f64 = 1.;
    for (i, (p, adjusted)) in family.into_iter().enumerate().rev() {
        *adjusted = Some(match method {
            PAdjustment::Bh => {
                upper = upper.min(p * count as f64 / (i + 1) as f64);
                upper
            }
            PAdjustment::Bonferroni => (p * count as f64).min(1.),
            PAdjustment::None => p,
        });
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn likelihood_is_symmetric_and_matches_the_chi_square_tail() {
        let test = Test::new(0, 4, 3, 4);
        let reversed = Test::new(3, 4, 0, 4);
        assert!((test.g2 - 6.086330653577244).abs() < 1e-12);
        assert!((test.g2 - reversed.g2).abs() < 1e-12);
        assert!((test.p.unwrap() - 0.013623172272003648).abs() < 1e-12);
        assert_eq!(test.expected_min, 1.5);
        assert_eq!(Test::new(1, 2, 2, 4).p, Some(1.));
        assert_eq!(Test::new(2, 2, 4, 4).p, None);
    }

    #[test]
    fn adjustments_handle_ties_and_omit_degenerate_tables() {
        let mut tests = [Some(0.05), Some(0.01), None, Some(0.03), Some(0.03)].map(|p| Test {
            g2: 0.,
            expected_min: 5.,
            p,
            adjusted: None,
        });
        for (method, expected) in [
            (PAdjustment::Bh, [0.05, 0.04, 0., 0.04, 0.04]),
            (PAdjustment::Bonferroni, [0.2, 0.04, 0., 0.12, 0.12]),
            (PAdjustment::None, [0.05, 0.01, 0., 0.03, 0.03]),
        ] {
            assert_eq!(adjust(tests.iter_mut(), method), 4);
            for (t, value) in tests.iter().zip(expected) {
                assert!((t.adjusted.unwrap_or_default() - value).abs() < 1e-12);
            }
        }
    }
}
