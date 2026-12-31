//! Reading a page is different from pointing at one button. Group the real
//! controls registered in this frame. Never use a previous frame's position,
//! change the scroll offset or add a second interactive copy of a control.
use super::*;
use std::collections::BTreeMap;

type Rect = Bounds<Pixels>;

/// Going back to another document is still possible on the last page. Keep
/// its pager accessible even while the main prompt points to the toolbar.
pub(super) fn protect(entries: &Targets, avoid: &mut placement::Obstacles) {
    entries.for_each_visible(|subject, b| {
        if matches!(subject, Subject::Control(id) if matches!(
            id.as_str(), "evidence-doc-up" | "evidence-doc-down" | "evidence-full"
                | "occurrence-before" | "occurrence-after" | "confirm-import"
        )) {
            avoid.actions.push(b);
        }
    });
}

pub(super) struct Focus {
    pub source: Rect,
    // Both halves of a preview need to stay legible for a side-by-side check.
    pub pair: Option<Rect>,
    // Smallest to largest. A table may show fewer whole rows on a short
    // screen, but the header and at least one value must stay together.
    choices: Vec<Rect>,
}

fn padded(area: Rect) -> Rect {
    // Reserve room for the rim in addition to the normal control outline.
    area.dilate(px(placement::HIGHLIGHT_PADDING + 5.))
}

impl Focus {
    fn single(source: Rect) -> Self {
        Self {
            source,
            pair: None,
            choices: Vec::new(),
        }
    }

    pub fn area(&self) -> Rect {
        self.choices.last().copied().unwrap_or(self.source)
    }

    pub fn padded(&self) -> Rect {
        padded(self.pair.unwrap_or_else(|| self.area()))
    }

    pub fn place(
        &self,
        viewport: Size<Pixels>,
        home: Point<Pixels>,
        panel: Size<Pixels>,
        avoid: &mut placement::Obstacles,
    ) -> (Point<Pixels>, Point<Pixels>, Rect) {
        let clear = |ball, card, area: Rect| {
            let rim = area.dilate(px(5.));
            !Bounds::new(card, panel).intersects(&rim)
                && !Bounds::new(ball, size(px(ORB), px(ORB))).intersects(&rim)
        };
        if let Some(pair) = self.pair {
            avoid.target = Some(padded(pair));
            let (ball, card) = placement::place(viewport, home, panel, avoid);
            if clear(ball, card, pair) {
                return (ball, card, self.area());
            }
        }
        let mut n = self.choices.len();
        loop {
            let area = self.choices[..n].last().copied().unwrap_or(self.source);
            avoid.target = Some(padded(area));
            let (ball, card) = placement::place(viewport, home, panel, avoid);
            if n <= 1 || clear(ball, card, area) {
                return (ball, card, area);
            }
            n -= 1;
        }
    }
}

fn extend(area: &mut Option<Rect>, b: Rect) {
    *area = Some(area.map_or(b, |a| a.union(&b)));
}

fn table(entries: &Targets, target: &Subject, selected: Option<usize>) -> Option<Focus> {
    let mut heading = None;
    let mut rows = BTreeMap::<usize, Rect>::new();
    entries.for_each_visible(|subject, bounds| {
        let Subject::Column(key, at) = subject else {
            return;
        };
        if let Subject::Column(wanted, _) = target
            && (key != wanted || at.is_some_and(|at| Some(at.record) != selected))
        {
            return;
        }
        if let Some(at) = at {
            // A partially exposed row at a scroll boundary can be a sliver.
            if bounds.size.height >= px(12.) {
                rows.entry(at.slot)
                    .and_modify(|area| *area = area.union(&bounds))
                    .or_insert(bounds);
            }
        } else {
            extend(&mut heading, bounds);
        }
    });
    let mut area = heading?;
    if rows.is_empty() {
        return None;
    }
    let frame = entries
        .bounds_of(target, None)
        .filter(|_| matches!(target, Subject::Region("corpus-table")));
    let mut choices = Vec::new();
    for row in rows.into_values() {
        area = area.union(&row);
        if choices.len() < 3 {
            choices.push(frame.map_or(area, |b| {
                Bounds::from_corners(b.origin, point(b.right(), b.bottom().min(area.bottom())))
            }));
        }
    }
    Some(Focus {
        source: frame.unwrap_or(area),
        pair: None,
        choices,
    })
}

fn preview(entries: &Targets, target: &Subject) -> Option<Focus> {
    let pane = entries.bounds_of(&Subject::Region("import-fields"), None)?;
    let mut first = None;
    let mut largest = None;
    entries.for_each_visible(|subject, b| {
        if subject != target {
            return;
        }
        // The sides of a preview row have the same height. Prefer the first
        // complete pair and ignore pieces clipped at the scroll boundaries.
        if b.top() > pane.top()
            && b.bottom() < pane.bottom()
            && first.is_none_or(|a: Rect| b.top() < a.top())
        {
            first = Some(b);
        }
        if largest.is_none_or(|a: Rect| b.size.height > a.size.height) {
            largest = Some(b);
        }
    });
    let b = first.or(largest)?;
    let pair = Bounds::from_corners(point(pane.left(), b.top()), point(pane.right(), b.bottom()));
    Some(Focus {
        pair: Some(pair),
        ..Focus::single(b)
    })
}

pub(super) fn resolve(
    entries: &Targets,
    target: &Subject,
    selected: Option<usize>,
) -> Option<Focus> {
    let focus = match target {
        Subject::Region("first-terms" | "corpus-table") | Subject::Column(_, None) => {
            table(entries, target, selected)?
        }
        Subject::Region("import-columns" | "import-body") => preview(entries, target)?,
        // The real chart already registers its whole panel for picking a
        // bar. A collapsed chart must never fall back to the table below.
        Subject::Region("term-chart") => {
            let source = entries.bounds_of(&Subject::Control("select-chart".into()), None)?;
            let mut bars = None;
            entries.for_each_visible(|subject, b| {
                if matches!(subject, Subject::Reading) && source.contains(&b.center()) {
                    extend(&mut bars, b.intersect(&source));
                }
            });
            // In a chart-only view a wrapped card may fit above the bars
            // and selected value, but not above the chart's entire toolbar.
            Focus {
                choices: bars.map_or_else(Vec::new, |area| vec![area, source]),
                ..Focus::single(source)
            }
        }
        Subject::Field(key) if matches!(key.as_str(), "name" | "preview_three") => {
            let mut area = entries.bounds_of(target, None)?;
            if let Some(title) = entries.bounds_of(&Subject::Region("form-title"), None) {
                area = area.union(&title);
            }
            if key == "name"
                && let Some(goal) = entries.bounds_of(&Subject::Field("description".into()), None)
            {
                area = area.union(&goal);
            }
            Focus::single(area)
        }
        Subject::Region("reading-docs") => {
            let mut docs = entries.bounds_of(target, None)?;
            // In the compact layout the pager sits immediately above the
            // current title. In the wide layout the list has its own titles.
            if let Some(heading) = entries.bounds_of(&Subject::Region("reading-full"), None)
                && docs.bottom() <= heading.top()
                && docs.right() > heading.left()
                && docs.left() < heading.right()
            {
                docs = docs.union(&heading);
            }
            Focus::single(docs)
        }
        Subject::Region("corpus-empty") => {
            // The drop zone fills the entire work area. Its real heading,
            // file formats and actions are what the user needs to read.
            let source = entries.bounds_of(target, None)?;
            let mut content = None;
            entries.for_each_visible(|subject, b| {
                if source.contains(&b.center())
                    && (matches!(subject, Subject::Reading)
                        || matches!(subject, Subject::Control(id) if matches!(id.as_str(), "import" | "new-document")))
                {
                    extend(&mut content, b.intersect(&source));
                }
            });
            Focus {
                source,
                pair: None,
                choices: vec![content?],
            }
        }
        _ => Focus::single(entries.bounds_of(target, None)?),
    };
    let b = focus.area();
    (b.size.width >= px(10.) && b.size.height >= px(10.)).then_some(focus)
}

#[cfg(test)]
mod tests {
    use super::{
        Bounds, Focus, ORB, Rect, Subject, Targets, placement, point, protect, px, resolve, size,
    };
    use crate::grid::GridRow;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    fn compact(focus: &Focus, width: f32) -> Rect {
        let viewport = size(px(724.), px(501.));
        let panel = size(px(width), px(214.));
        let mut avoid = placement::Obstacles::default();
        let (ball, card, actual) =
            focus.place(viewport, placement::orb(viewport, None), panel, &mut avoid);
        let rim = actual.dilate(px(4.));
        assert!(!Bounds::new(card, panel).intersects(&rim));
        assert!(!Bounds::new(ball, size(px(ORB), px(ORB))).intersects(&rim));
        assert_eq!(actual.intersect(&focus.source), actual);
        actual
    }

    #[test]
    fn a_form_title_identifies_the_page_but_cannot_replace_a_scrolled_out_field() {
        let hits = Targets::default();
        let name = Subject::Field("name".into());
        let title = rect(81., 46., 452., 25.);
        let field = rect(81., 124., 560., 59.);
        hits.record(Subject::Region("form-title"), false, title);
        assert!(resolve(&hits, &name, None).is_none());
        hits.record(name.clone(), false, field);
        assert_eq!(
            compact(&resolve(&hits, &name, None).unwrap(), 364.),
            title.union(&field)
        );
    }

    #[test]
    fn project_fields_stay_together_without_grouping_unrelated_options() {
        let hits = Targets::default();
        let title = rect(81., 46., 452., 25.);
        let name = rect(81., 124., 560., 59.);
        let goal = rect(81., 194., 560., 104.);
        let option = rect(81., 309., 560., 56.);
        hits.record(Subject::Region("form-title"), false, title);
        hits.record(Subject::Field("name".into()), false, name);
        hits.record(Subject::Field("description".into()), false, goal);
        let form = resolve(&hits, &Subject::Field("name".into()), None).unwrap();
        assert_eq!(form.area(), title.union(&goal));
        for key in ["starter", "dictionary"] {
            let field = Subject::Field(key.into());
            hits.record(field.clone(), false, option);
            assert_eq!(
                compact(&resolve(&hits, &field, None).unwrap(), 364.),
                option
            );
        }
    }

    #[test]
    fn compact_chart_keeps_its_data_and_switch_clear_and_disappears_with_the_plot() {
        let hits = Targets::default();
        let target = Subject::Region("term-chart");
        let switch = rect(632., 130., 32., 32.);
        let chart = rect(90., 169., 612., 283.);
        let bars = rect(108., 221., 576., 217.);
        hits.record(Subject::Control("chart-switch".into()), false, switch);
        hits.record(Subject::Reading, false, bars);
        assert!(resolve(&hits, &target, None).is_none());
        hits.record(Subject::Control("select-chart".into()), false, chart);
        let focus = resolve(&hits, &target, None).unwrap();
        let viewport = size(px(724.), px(501.));
        for height in [145., 168.] {
            let card = size(px(364.), px(height));
            let mut avoid = hits.obstacles(Some(&target), None, false, None);
            let (ball, panel, area) =
                focus.place(viewport, placement::orb(viewport, None), card, &mut avoid);
            assert_eq!(area.intersect(&bars), bars);
            for b in [switch, area] {
                assert!(!Bounds::new(panel, card).intersects(&b));
                assert!(!Bounds::new(ball, size(px(ORB), px(ORB))).intersects(&b));
            }
        }
    }

    #[test]
    fn preview_columns_share_a_clear_reading_position_above_the_footer_controls() {
        let hits = Targets::default();
        let viewport = size(px(724.), px(501.));
        let card = size(px(314.), px(145.));
        let confirm = rect(606., 449., 93., 31.);
        hits.record(Subject::Control("confirm-import".into()), false, confirm);
        hits.record(
            Subject::Region("import-fields"),
            false,
            rect(96., 154., 600., 287.),
        );
        let mut first = None;
        for (name, x, width) in [("import-columns", 98., 256.), ("import-body", 354., 339.)] {
            let target = Subject::Region(name);
            hits.record(target.clone(), false, rect(x, 161., width, 169.));
            let focus = resolve(&hits, &target, None).unwrap();
            let mut avoid = hits.obstacles(Some(&target), None, false, None);
            protect(&hits, &mut avoid);
            let (ball, panel, _) =
                focus.place(viewport, placement::orb(viewport, None), card, &mut avoid);
            for area in [focus.pair.unwrap(), confirm] {
                assert!(!Bounds::new(panel, card).intersects(&area));
                assert!(!Bounds::new(ball, size(px(ORB), px(ORB))).intersects(&area));
            }
            assert_eq!(*first.get_or_insert((ball, panel)), (ball, panel));
        }
    }

    #[test]
    fn short_clearance_below_a_paired_preview_keeps_both_columns_visible() {
        // Live desktop geometry, including the snapped row at 100% DPI.
        let viewport = size(px(1280.), px(800.));
        let confirm = rect(1131., 734., 118., 33.);
        let pair = rect(237., 268., 1013., 232.);
        let home = placement::orb(viewport, None);
        let bounds = Bounds::new(point(px(0.), px(0.)), viewport);
        for height in [281., 281.5, 282.] {
            let panel = size(px(480.), px(height));
            let mut positions = None;
            for source in [rect(254., 268., 423., 232.), rect(677., 268., 573., 232.)] {
                let focus = Focus {
                    pair: Some(pair),
                    ..Focus::single(source)
                };
                let mut avoid = placement::Obstacles {
                    actions: vec![confirm],
                    ..Default::default()
                };
                let (ball, card, area) = focus.place(viewport, home, panel, &mut avoid);
                assert_eq!(area, source);
                for item in [
                    Bounds::new(ball, size(px(ORB), px(ORB))),
                    Bounds::new(card, panel),
                ] {
                    assert!(item.is_contained_within(&bounds));
                    assert!(
                        !item.intersects(&pair.dilate(px(5.))),
                        "height={height} item={item:?}"
                    );
                    assert!(!item.intersects(&confirm));
                }
                assert_eq!(*positions.get_or_insert((ball, card)), (ball, card));
            }
        }
    }

    #[test]
    fn finishing_in_the_reader_keeps_both_document_arrows_clickable() {
        let hits = Targets::default();
        let back = Subject::Control("back-results".into());
        let target = rect(405., 27., 90., 28.);
        let up = rect(102., 140., 30., 30.);
        let down = rect(196., 140., 30., 30.);
        hits.record(back.clone(), false, target);
        hits.record(Subject::Control("evidence-doc-up".into()), false, up);
        hits.record(Subject::Control("evidence-doc-down".into()), false, down);
        hits.record(Subject::Reading, false, rect(102., 249., 588., 90.));
        hits.record(Subject::Reading, false, rect(102., 350., 588., 116.));
        let viewport = size(px(724.), px(501.));
        let card = size(px(364.), px(209.));
        let mut avoid = hits.obstacles(Some(&back), None, false, None);
        protect(&hits, &mut avoid);
        let (ball, panel) =
            placement::place(viewport, placement::orb(viewport, None), card, &avoid);
        for area in [target, up, down] {
            assert!(!Bounds::new(panel, card).intersects(&area));
            assert!(!Bounds::new(ball, size(px(ORB), px(ORB))).intersects(&area));
        }
    }

    #[test]
    fn preview_follows_a_complete_pair_after_scrolling() {
        let hits = Targets::default();
        hits.record(
            Subject::Region("import-fields"),
            false,
            rect(96., 150., 600., 280.),
        );
        for (name, x, width) in [("import-columns", 98., 256.), ("import-body", 354., 339.)] {
            let target = Subject::Region(name);
            let row = rect(x, 203., width, 166.);
            for b in [rect(x, 150., width, 47.), row, rect(x, 385., width, 45.)] {
                hits.record(target.clone(), false, b);
            }
            assert_eq!(compact(&resolve(&hits, &target, None).unwrap(), 314.), row);
        }
    }

    #[test]
    fn column_points_to_its_own_heading_and_current_record_only() {
        let hits = Targets::default();
        for (key, x) in [("tf", 329.), ("df", 429.)] {
            hits.record(
                Subject::Column(key.into(), None),
                false,
                rect(x, 173., 100., 28.),
            );
            for (slot, record) in [(0, 17), (1, 0)] {
                let row = GridRow { slot, record };
                hits.record(
                    Subject::Column(key.into(), Some(row)),
                    false,
                    rect(x, 220. + slot as f32 * 41., 100., 19.),
                );
            }
        }
        let target = Subject::Column("df".into(), None);
        let focus = resolve(&hits, &target, Some(17)).unwrap();
        assert_eq!(focus.area(), rect(429., 173., 100., 66.));
        assert!(resolve(&hits, &target, Some(91)).is_none());
        hits.reset();
        assert!(resolve(&hits, &target, Some(17)).is_none());
    }

    #[test]
    fn compact_table_preserves_heading_and_value_below_it() {
        let hits = Targets::default();
        hits.record(
            Subject::Column("term".into(), None),
            false,
            rect(141., 173., 536., 28.),
        );
        for slot in 10..18 {
            let row = GridRow {
                slot,
                record: slot + 100,
            };
            hits.record(
                Subject::Column("term".into(), Some(row)),
                false,
                rect(141., 220. + (slot - 10) as f32 * 41., 536., 19.),
            );
        }
        let focus = resolve(&hits, &Subject::Region("first-terms"), None).unwrap();
        let visible = compact(&focus, 364.);
        assert_eq!(visible.top(), px(173.));
        assert!(visible.bottom() >= px(239.) && visible.bottom() < focus.area().bottom());
    }

    #[test]
    fn title_is_grouped_with_a_compact_pager_but_not_a_side_list() {
        let hits = Targets::default();
        let docs = Subject::Region("reading-docs");
        let heading = rect(103., 192., 586., 45.);
        let pager = rect(103., 140., 127., 30.);
        hits.record(docs.clone(), false, pager);
        hits.record(Subject::Region("reading-full"), false, heading);
        assert_eq!(
            compact(&resolve(&hits, &docs, None).unwrap(), 364.),
            pager.union(&heading)
        );
        hits.reset();
        let list = rect(200., 131., 216., 484.);
        hits.record(docs.clone(), false, list);
        hits.record(
            Subject::Region("reading-full"),
            false,
            rect(450., 150., 620., 45.),
        );
        assert_eq!(resolve(&hits, &docs, None).unwrap().area(), list);
    }
}
