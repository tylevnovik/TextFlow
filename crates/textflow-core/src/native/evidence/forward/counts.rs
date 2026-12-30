//! Build one inverted index for the chosen document only. Position pairs
//! within the recorded width and same segment share at least one window,
//! including the partial windows near the end.
use super::*;
use std::ops::Range;
#[derive(Default)]
pub(super) struct Tokens {
    pub present: bool,
    pub year: Option<i64>,
    pub items: Vec<String>,
}
#[derive(Default)]
pub(super) struct Counts {
    year: Option<i64>,
    positions: HashMap<String, Vec<(usize, usize)>>,
    width: Option<usize>,
}
impl Counts {
    pub(super) fn new(
        source: &ProjectSource,
        run: &Value,
        key: &str,
        doc: &Document,
        tokens: &Tokens,
    ) -> Result<Self> {
        let basis = concordance::Basis::archived(source, run, &json!({"result_key":key}))?;
        let mut words = tokens.items.clone();
        let parts = basis.project_segments(&mut words, doc.raw_text.as_deref())?;
        let mut out = Self::index(&words, &parts, basis.window);
        out.year = tokens.year.or(doc.year);
        Ok(out)
    }
    fn index(words: &[String], parts: &[Range<usize>], width: Option<usize>) -> Self {
        let mut out = Self {
            width,
            ..Self::default()
        };
        for (segment, part) in parts.iter().enumerate() {
            for i in part.clone() {
                let term = &words[i];
                if let Some(list) = out.positions.get_mut(term) {
                    list.push((segment, i));
                } else {
                    out.positions.insert(term.clone(), vec![(segment, i)]);
                }
            }
        }
        out
    }
    fn pair(&self, a: &str, b: &str) -> bool {
        let Some(left) = self.positions.get(a) else {
            return false;
        };
        let Some(right) = self.positions.get(b) else {
            return false;
        };
        let (mut i, mut j) = (0, 0);
        while let (Some(&l), Some(&r)) = (left.get(i), right.get(j)) {
            if l.0 == r.0 && self.width.is_none_or(|w| l.1.abs_diff(r.1) < w) {
                return true;
            }
            if l < r {
                i += 1;
            } else {
                j += 1;
            }
        }
        false
    }
    pub(super) fn contains(&self, row: &Value) -> bool {
        if row.get("term_a").is_some() {
            self.pair(field(row, "term_a"), field(row, "term_b"))
        } else {
            self.positions.contains_key(field(row, "term"))
                && row
                    .get("year")
                    .is_none_or(|y| self.year.is_some() && y.as_i64() == self.year)
        }
    }
}
#[test]
fn forward_membership_and_backward_windows_agree_after_projection() -> Result<()> {
    use textflow_compute::tuning::PairUnit;
    let raw = "alpha beta. Gamma alpha delta!";
    for (unit, cross, width) in [
        (PairUnit::Document, true, None),
        (PairUnit::Sentence, false, None),
        (PairUnit::Window, false, Some(2)),
        (PairUnit::Window, true, Some(2)),
        (PairUnit::Window, false, Some(3)),
    ] {
        let mut basis = concordance::Basis::default();
        basis.count_unit = Some(unit);
        basis.cross_sentence = cross;
        basis.window = width;
        let input = vec![
            "alpha".into(),
            "beta".into(),
            "gamma".into(),
            "alpha".into(),
            "delta".into(),
        ];
        let mut words = input.clone();
        let parts = basis.project_segments(&mut words, Some(raw))?;
        let index = Counts::index(&words, &parts, basis.window);
        for a in &input {
            for b in &input {
                if a == b {
                    continue;
                }
                let (matches, _) = basis.pair_hits(&mut input.clone(), Some(raw), a, b)?;
                assert_eq!(index.pair(a, b), !matches.is_empty(), "{a} {b} {unit:?}");
            }
        }
    }
    Ok(())
}
