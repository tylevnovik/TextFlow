//! Local selection in original table coordinates. Screen geometry only decides
//! the hit. A linked chart receives a newly resolved set from the worker.
use super::*;
use std::collections::BTreeSet;
#[derive(Default)]
pub struct Brush {
    ids: BTreeSet<usize>,
    anchor: Option<usize>,
}
impl Brush {
    pub(crate) fn from_indices(ids: BTreeSet<usize>) -> Self {
        Self {
            anchor: ids.first().copied(),
            ids,
        }
    }
    pub(super) fn contains(&self, id: usize) -> bool {
        self.ids.contains(&id)
    }
    fn pick(&mut self, id: usize, area: bool, plot: &Plot) {
        if area
            && let Some(anchor) = self.anchor
            && let Some(rect) = plot.region(anchor, id)
        {
            self.ids.extend(rect);
            return;
        }
        if !self.ids.insert(id) {
            self.ids.remove(&id);
            self.anchor = self.ids.last().copied();
        } else {
            self.anchor = Some(id);
        }
    }
}
impl Plot {
    fn region(&self, a: usize, b: usize) -> Option<Vec<usize>> {
        let points = self
            .marks
            .iter()
            .filter_map(|m| Some((self.terms.get(m.row)?.0, m.x + m.w / 2., m.y + m.h / 2.)))
            .collect::<Vec<_>>();
        let (_, x1, y1) = *points.iter().find(|m| m.0 == a)?;
        let (_, x2, y2) = *points.iter().find(|m| m.0 == b)?;
        Some(
            points
                .into_iter()
                .filter_map(|(i, x, y)| {
                    ((x1.min(x2)..=x1.max(x2)).contains(&x)
                        && (y1.min(y2)..=y1.max(y2)).contains(&y))
                    .then_some(i)
                })
                .collect(),
        )
    }
}
impl Analysis {
    pub(crate) fn marked_rows(&self) -> Vec<usize> {
        if self.brush.ids.is_empty() || !mapped(&self.key) {
            return Vec::new();
        }
        let mut rows = self
            .plot
            .marks
            .iter()
            .filter_map(|m| self.plot.terms.get(m.row).map(|entry| entry.0))
            .filter(|i| self.brush.contains(*i))
            .collect::<Vec<_>>();
        rows.sort_unstable();
        rows.dedup();
        rows
    }
}
impl Studio {
    pub(super) fn brush_mark(
        &mut self,
        index: usize,
        area: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.analysis.brush.pick(index, area, &self.analysis.plot);
        if let Some(at) = self.grid.items.position(index) {
            self.grid.items.select_at(at);
            self.grid.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
        let count = self.analysis.marked_rows().len();
        if count == 0 {
            self.notice.done("已清空图中选集");
        } else {
            self.notice.done(format!(
                "选中 {count} 项 · Ctrl+Shift+E 查看这些标记的来源或关联图表"
            ));
        }
        w.focus(&self.focus, cx);
        cx.notify();
    }
}
#[cfg(test)]
mod tests {
    use super::{Analysis, BTreeSet, Brush, Plot};
    use textflow_core::figure::Mark;
    #[test]
    fn rectangle_uses_visible_centres_and_original_indices() {
        let plot = Plot {
            terms: [5, 7, 6, 8, 10]
                .into_iter()
                .map(|i| (i, String::new()))
                .collect(),
            marks: [(0, 1., 2.), (1, 4., 6.), (2, 3., 5.), (3, 11., 1.)]
                .into_iter()
                .map(|(row, x, y)| Mark {
                    row,
                    x,
                    y,
                    w: 4.,
                    h: 5.,
                })
                .collect(),
            ..Default::default()
        };
        let mut brush = Brush::default();
        brush.pick(7, false, &plot);
        brush.pick(5, true, &plot);
        assert_eq!(brush.ids, BTreeSet::from([5, 6, 7]));
        brush.pick(6, false, &plot);
        assert_eq!(brush.ids, BTreeSet::from([5, 7]));
        let mut analysis = Analysis {
            key: "scatter_plot".into(),
            plot,
            brush,
            ..Default::default()
        };
        analysis.plot.marks.remove(0);
        assert_eq!(analysis.marked_rows(), vec![7]);
    }
}
