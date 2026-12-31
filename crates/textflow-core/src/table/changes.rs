//! Bounded, deterministic change spans for two archived stages. Offsets in
//! saved data count displayed graphemes or tokens, never bytes. Byte ranges
//! exist only inside a display excerpt prepared for the native text shaper.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use similar::{Algorithm, DiffTag, capture_diff_slices};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

mod long;

#[derive(Debug, Serialize, Deserialize)]
pub struct Marked {
    pub text: String,
    pub ranges: Vec<Range<usize>>,
    pub clipped: bool,
    /// First and last displayed unit (inclusive). No position for an empty slice.
    pub first: Option<usize>,
    pub last: usize,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Pair {
    pub key: String,
    pub before: Marked,
    pub after: Marked,
    pub old_count: usize,
    pub new_count: usize,
    pub changes: usize,
    pub grouped: bool,
}
#[derive(Debug, Serialize)]
pub(crate) struct Change {
    before: usize,
    before_len: usize,
    after: usize,
    after_len: usize,
}
impl Change {
    fn from(a: Range<usize>, b: Range<usize>) -> Self {
        Self {
            before: a.start + 1,
            before_len: a.len(),
            after: b.start + 1,
            after_len: b.len(),
        }
    }
}
pub(crate) struct Compared {
    pub pair: Pair,
    pub positions: Vec<Change>,
}

fn edit(a: &[&str], b: &[&str]) -> (Vec<Change>, bool) {
    let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let x = head..a.len() - tail;
    let y = head..b.len() - tail;
    if x.is_empty() && y.is_empty() {
        return (vec![], false);
    }
    let grouped = x.len().saturating_mul(y.len()) > 4_000_000 || x.len() + y.len() > 8192;
    if x.is_empty() || y.is_empty() {
        return (vec![Change::from(x, y)], false);
    }
    if grouped {
        return long::align(&a[x], &b[y], head);
    }
    let with_head = |r: Range<usize>| r.start + head..r.end + head;
    let edits = capture_diff_slices(Algorithm::Patience, &a[x], &b[y])
        .into_iter()
        .filter(|op| op.tag() != DiffTag::Equal)
        .map(|op| Change::from(with_head(op.old_range()), with_head(op.new_range())))
        .collect();
    (edits, false)
}

/// A deletion is tied to the precise position the rule visited, including
/// equal tokens before or after the removed one. Never infer it by spelling.
fn retained(a: &[&str], b: &[&str], removed: &[usize]) -> Result<Vec<Change>> {
    let mut edits = vec![];
    let mut skip = removed.iter().copied().peekable();
    let mut target = 0;
    for (i, t) in a.iter().enumerate() {
        if skip.next_if_eq(&i).is_some() {
            edits.push(Change::from(i..i + 1, target..target));
        } else {
            let other = b
                .get(target)
                .ok_or_else(|| anyhow::anyhow!("复算词序比映射记录短"))?;
            if t != other {
                edits.push(Change::from(i..i + 1, target..target + 1));
            }
            target += 1;
        }
    }
    ensure!(
        target == b.len() && skip.next().is_none(),
        "复算词序与规则位置不符"
    );
    Ok(edits)
}
#[derive(Debug, Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum By {
    Before,
    After,
    Change,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Jump {
    pub phase: String,
    pub by: By,
    pub at: usize,
}

impl Jump {
    pub fn validate(&self, old: usize, new: usize, changes: usize) -> Result<()> {
        let (unit, n) = match self.by {
            By::Before => ("处理前的位置", old),
            By::After => ("处理后的位置", new),
            By::Change => ("变化范围", changes),
        };
        ensure!(n > 0, "本步没有可定位的{unit}");
        ensure!(
            (1..=n).contains(&self.at),
            "{unit}请输入 1 到 {n} 之间的整数"
        );
        Ok(())
    }
    /// Changes are ordered, disjoint edit spans. Outside an edit both sides
    /// have advanced by exactly the same amount. Inside substitutions only
    /// align on the start of that edit, never infer a token correspondence.
    fn starts(&self, edits: &[Change], old: usize, new: usize) -> Result<[usize; 2]> {
        self.validate(old, new, edits.len())?;
        let pos = self.at - 1;
        if matches!(self.by, By::Change) {
            let c = edits
                .get(pos)
                .ok_or_else(|| anyhow::anyhow!("此步骤没有第 {} 处变化", self.at))?;
            return Ok([c.before - 1, c.after - 1]);
        }
        let before = matches!(self.by, By::Before);
        let pair = |a, b| if before { [a, b] } else { [b, a] };
        let mut anchors = [0, 0];
        for c in edits {
            let [s, t] = pair(c.before - 1, c.after - 1);
            let [w, h] = pair(c.before_len, c.after_len);
            if pos < s {
                break;
            }
            if pos < s + w {
                return Ok(pair(pos, t));
            }
            anchors = [s + w, t + h];
        }
        Ok(pair(pos, anchors[1] + (pos - anchors[0])))
    }
}

fn excerpt<'a>(
    parts: &[&str],
    edits: &'a [Change],
    range: impl Fn(&'a Change) -> (usize, usize),
    tokens: bool,
    from: Option<usize>,
) -> Marked {
    let mut text = String::new();
    let mut ranges = Vec::<Range<usize>>::new();
    let mut spans = edits
        .iter()
        .map(range)
        .map(|(n, len)| n - 1..n - 1 + len)
        .peekable();
    let anchor = spans.peek().map_or(0, |r| r.start);
    let step = if tokens { 64 } else { 420 };
    let start = from.unwrap_or_else(|| {
        if parts.len() <= 2 * step {
            0
        } else {
            anchor.saturating_sub(if tokens { 8 } else { 40 })
        }
    });
    if start > 0 {
        text.push_str("… ");
    }
    let mut end = start;
    let mut characters = 0;
    for (i, &unit) in parts.iter().enumerate().skip(start).take(step * 2) {
        if tokens && i > start {
            text.push_str("  ");
        }
        while spans.peek().is_some_and(|r| r.end <= i) {
            spans.next();
        }
        let offset = text.len();
        let n = unit.chars().count();
        if characters + n > 1600 {
            if n > 1600 && i == start {
                text.push_str("（单项过长，请查看固定记录）");
            }
            break;
        }
        characters += n;
        text.push_str(unit);
        if spans.peek().is_some_and(|r| r.contains(&i)) && text.len() > offset {
            if let Some(last) = ranges.last_mut().filter(|r| r.end == offset) {
                last.end = text.len();
            } else {
                ranges.push(offset..text.len());
            }
        }
        end += 1;
    }
    if end < parts.len() {
        text.push_str(" …");
    }
    Marked {
        text,
        ranges,
        clipped: start > 0 || end < parts.len(),
        first: (start < end).then_some(start + 1),
        last: end,
    }
}

fn show(
    key: &str,
    a: &[&str],
    b: &[&str],
    tokens: bool,
    positions: Vec<Change>,
    grouped: bool,
    jump: Option<&Jump>,
) -> Result<Compared> {
    let start = jump
        .filter(|j| j.phase == key)
        .map(|j| j.starts(&positions, a.len(), b.len()))
        .transpose()?;
    let pair = Pair {
        key: key.into(),
        before: excerpt(
            a,
            &positions,
            |v| (v.before, v.before_len),
            tokens,
            start.map(|p| p[0]),
        ),
        after: excerpt(
            b,
            &positions,
            |v| (v.after, v.after_len),
            tokens,
            start.map(|p| p[1]),
        ),
        old_count: a.len(),
        new_count: b.len(),
        changes: positions.len(),
        grouped,
    };
    Ok(Compared { pair, positions })
}
pub(crate) fn text(key: &str, a: &str, b: &str, jump: Option<&Jump>) -> Result<Compared> {
    let a = a.graphemes(true).collect::<Vec<_>>();
    let b = b.graphemes(true).collect::<Vec<_>>();
    let (edits, grouped) = edit(&a, &b);
    show(key, &a, &b, false, edits, grouped, jump)
}
pub(crate) fn tokens(
    key: &str,
    a: &[String],
    b: &[String],
    removed: Option<&[usize]>,
    jump: Option<&Jump>,
) -> Result<Compared> {
    let a = a.iter().map(String::as_str).collect::<Vec<_>>();
    let b = b.iter().map(String::as_str).collect::<Vec<_>>();
    let (edits, grouped) = if let Some(drops) = removed {
        (retained(&a, &b, drops)?, false)
    } else {
        edit(&a, &b)
    };
    show(key, &a, &b, true, edits, grouped, jump)
}
#[cfg(test)]
mod tests;
