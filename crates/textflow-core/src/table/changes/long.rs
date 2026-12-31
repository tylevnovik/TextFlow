//! Split long, mostly unchanged passages on nearby equal runs. A compact
//! local diff handles punctuation separated by only one or two graphemes.
//! Bound *work*, not wall time, so identical replays get identical ranges.
use super::*;

fn next(a: &[&str], b: &[&str], budget: &mut u32) -> Option<(usize, usize)> {
    for gap in 1..=48 {
        for i in 0..=gap {
            *budget = budget.checked_sub(1)?;
            let j = gap - i;
            if let (Some(x), Some(y)) = (a.get(i..i + 4), b.get(j..j + 4))
                && x == y
            {
                return Some((i, j));
            }
        }
    }
    None
}

pub(super) fn align(a: &[&str], b: &[&str], head: usize) -> (Vec<Change>, bool) {
    let (mut i, mut j) = (0, 0);
    let mut edits = vec![];
    let mut budget = 1_000_000;
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        }
        let (x, y) = (head + i, head + j);
        let (old, new) = (&a[i..], &b[j..]);
        let point = if old.len() + new.len() <= 48 {
            Some((old.len(), new.len()))
        } else if edits.len() < 40_000 {
            next(old, new, &mut budget)
        } else {
            None
        };
        let Some((na, nb)) = point else {
            edits.push(Change::from(x..head + a.len(), y..head + b.len()));
            return (edits, true);
        };
        if na == 0 || nb == 0 || (na == 1 && nb == 1) {
            edits.push(Change::from(x..x + na, y..y + nb));
        } else {
            let operations = capture_diff_slices(Algorithm::Myers, &old[..na], &new[..nb]);
            for op in operations {
                if op.tag() != DiffTag::Equal {
                    let r = op.old_range();
                    let s = op.new_range();
                    edits.push(Change::from(x + r.start..x + r.end, y + s.start..y + s.end));
                }
            }
        }
        i += na;
        j += nb;
    }
    (edits, false)
}
