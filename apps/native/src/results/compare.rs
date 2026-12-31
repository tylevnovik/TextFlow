//! One immutable joined view, independent of the previews and display limits
//! in the normal results page. Escape restores the previous grid context.
use super::*;
use table::Changes;

/// The picker, capture probe and live measurement all identify the same side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompareSide {
    Left,
    Right,
}

impl CompareSide {
    pub(crate) fn control(self) -> &'static str {
        match self {
            Self::Left => "table-left",
            Self::Right => "table-right",
        }
    }

    pub(crate) fn from_control(id: &str) -> Option<Self> {
        [Self::Left, Self::Right]
            .into_iter()
            .find(|side| side.control() == id)
    }

    fn selection<'a>(
        self,
        left: &'a str,
        right: &'a str,
        picked: &'a str,
    ) -> Option<(&'a str, &'a str)> {
        match self {
            Self::Left if picked != left => {
                Some((picked, if picked == right { left } else { right }))
            }
            Self::Right if picked != right => {
                Some((if picked == left { right } else { left }, picked))
            }
            _ => None,
        }
    }
}

pub struct View {
    pub data: Complete,
    pub meta: Value,
    pub scope: Changes,
    original: Selection,
    query: String,
}

impl Analysis {
    pub fn active_table(&self) -> Option<&Complete> {
        self.comparison
            .as_ref()
            .map(|v| &v.data)
            .or(self.full.as_ref())
    }
}

fn metric(base: &str) -> Option<&'static str> {
    match base {
        "frequency_table" => Some("词频"),
        "cooccurrence_table" => Some("共现次数"),
        "term_document_table" => Some("篇内词频"),
        "term_year_table" => Some("年度词频"),
        _ => None,
    }
}

impl Studio {
    pub(crate) fn comparable_keys(&self) -> Vec<&str> {
        let mut keys = Vec::new();
        let key = self.analysis.key.as_str();
        let base = result_base(key);
        if self.analysis.quick.is_some() || metric(base).is_none() {
            return keys;
        }
        if let Some(run) = self.project().and_then(Project::latest) {
            for item in rows(&run["artifacts"]) {
                let name = field(item, "result_key");
                if item["kind"] == "table" && result_base(name) == base {
                    keys.push(name)
                }
            }
            keys.sort_by_key(|&k| {
                run["execution_plan"]["analysis_outputs"][k]["ordinal"]
                    .as_u64()
                    .unwrap_or(1)
            });
        }
        keys
    }
    pub fn can_compare_counts(&self) -> bool {
        let keys = self.comparable_keys();
        keys.len() > 1 && keys.contains(&self.analysis.key.as_str())
    }
    pub fn compare_counts(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.analysis.evidence.is_some() || self.analysis.comparison.is_some() {
            return;
        }
        let keys = self.comparable_keys();
        let key = self.analysis.key.as_str();
        let Some(&other) = keys.iter().find(|&&k| k != key) else {
            return;
        };
        let (left, right) = if keys.first() == Some(&key) {
            (key, other)
        } else {
            (other, key)
        };
        let (left, right) = (left.to_owned(), right.to_owned());
        self.load_pair(left, right, w, cx);
    }
    pub(crate) fn load_pair(
        &mut self,
        left: String,
        right: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(run) = self.project().and_then(Project::latest) {
            let data = json!({"left":left,"right":right,"run_id":run["run_id"]});
            self.analysis.loading = None;
            self.send(Op::CompareCounts, data, w, cx);
        }
    }
    pub fn show_counts(
        &mut self,
        meta: Value,
        table: std::sync::Arc<table::Packed>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page != Page::Results
            || self.analysis.quick.is_some()
            || self
                .project()
                .and_then(Project::latest)
                .is_none_or(|r| r["run_id"] != meta["run_id"])
            || result_base(field(&meta, "left")) != result_base(&self.analysis.key)
        {
            return;
        }
        let initial = self.analysis.comparison.is_none();
        let (original, query, scope) = if let Some(view) = self.analysis.comparison.take() {
            (view.original, view.query, view.scope)
        } else {
            (
                self.grid.items.for_rebuild(),
                self.query.clone(),
                Changes::All,
            )
        };
        self.analysis.comparison = Some(View {
            data: Complete::from_packed(table),
            meta,
            original,
            query,
            scope,
        });
        if initial {
            self.grid.reset();
            self.clear_query(w, cx)
        } else {
            self.grid.items.selected = None;
            self.rebuild_grid(cx);
        }
        w.focus(&self.focus, cx);
        cx.notify()
    }
    pub fn exit_counts(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.analysis.comparison.take() else {
            return;
        };
        self.grid.reset();
        self.grid.items = view.original;
        self.query = view.query;
        self.search
            .update(cx, |input, cx| input.set_value(self.query.clone(), w, cx));
        self.rebuild_grid(cx);
        w.focus(&self.focus, cx);
        self.prefetch_result(w, cx);
        cx.notify()
    }
    pub fn export_counts(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(v) = &self.analysis.comparison {
            if self.grid.job.is_some() || self.grid.items.visible.is_empty() {
                self.notice.attention("请等表格加载完成并选择有记录的范围");
                cx.notify();
                return;
            }
            let p = json!({"handle":v.meta["handle"],"scope":v.scope,"query":self.query,"sort":self.grid.items.sort});
            self.send(Op::ExportCounts, p, w, cx);
        }
    }
    pub(crate) fn set_changes(&mut self, scope: Changes, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.analysis.comparison.as_mut() {
            view.scope = scope;
            self.rebuild_grid(cx);
            w.focus(&self.focus, cx);
            cx.notify()
        }
    }
    pub fn count_columns(&self) -> grid::Columns {
        let mut spec = match result_base(&self.analysis.key) {
            "term_document_table" => vec![("term", "词项", 23.), ("doc_id", "文档编号", 24.)],
            "term_year_table" => vec![("term", "词项", 28.), ("year", "年份", 14.)],
            "cooccurrence_table" => vec![("term_a", "词项 A", 25.), ("term_b", "词项 B", 25.)],
            _ => vec![("term", "词项", 38.)],
        };
        spec.extend([
            ("left_count", "左表", 14.),
            ("right_count", "右表", 14.),
            ("count_delta", "差值", 14.),
            ("count_change", "变化", 15.),
        ]);
        grid::columns(&spec)
    }

    pub(super) fn counts_body(&self, v: &View, p: Palette, cx: &Context<Self>) -> Div {
        let wide = self.panel_width >= 800.;
        let high = self.height >= 610.;
        let kind = result_base(&self.analysis.key);
        let metric = metric(kind).unwrap_or("计数");
        let left = field(&v.meta, "left");
        let right = field(&v.meta, "right");
        let keys = self.comparable_keys();
        let source = |side: CompareSide| {
            let id = side.control();
            let (label, current) = match side {
                CompareSide::Left => ("左表", left),
                CompareSide::Right => ("右表", right),
            };
            let choices = keys
                .iter()
                .map(|&k| {
                    let name = self.result_title(k);
                    let name = name.strip_prefix(result_name(kind)).unwrap_or(&name).trim();
                    Choice::new(
                        clip(
                            if name.is_empty() {
                                result_name(kind)
                            } else {
                                name
                            },
                            if wide { 28 } else { 18 },
                        ),
                        k == current,
                        k.to_owned(),
                    )
                })
                .collect();
            let picker = Picker::new(
                id,
                label,
                choices,
                cx.listener(move |s, k: &String, w, cx| {
                    if let Some(view) = &s.analysis.comparison
                        && let Some((left, right)) =
                            side.selection(field(&view.meta, "left"), field(&view.meta, "right"), k)
                    {
                        s.load_pair(left.to_owned(), right.to_owned(), w, cx)
                    }
                }),
            )
            .probe(id);
            self.coach_frame(id, row().relative().child(picker), p)
        };
        let summary = &v.meta["summary"];
        let total = |scope: Changes| count(summary[scope.label()].as_u64().unwrap_or(0) as usize);
        let filters = Changes::OPTIONS
            .into_iter()
            .map(|scope| {
                Choice::new(
                    format!("{} · {}", scope.label(), total(scope)),
                    scope == v.scope,
                    scope,
                )
            })
            .collect();
        let title = row()
            .flex_shrink_0()
            .gap(px(10.))
            .when(wide, |d| {
                d.child(heading(format!("{metric}对照"), p)).child(gap())
            })
            .child(source(CompareSide::Left))
            .child(
                mini("swap-counts", Icon::ArrowRightLeft, "交换左右两张表", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| {
                        if let Some(view) = &s.analysis.comparison {
                            s.load_pair(
                                field(&view.meta, "right").to_owned(),
                                field(&view.meta, "left").to_owned(),
                                w,
                                cx,
                            )
                        }
                    })),
            )
            .child(source(CompareSide::Right));
        let options = row()
            .gap(px(10.))
            .flex_shrink_0()
            .child(
                self.coach_frame(
                    "count-scope",
                    row().child(
                        Picker::new(
                            "count-scope",
                            "查看",
                            filters,
                            cx.listener(|s, v: &Changes, w, cx| s.set_changes(*v, w, cx)),
                        )
                        .probe("count-scope"),
                    ),
                    p,
                ),
            )
            .child(self.search_row(p))
            .when(self.evidence_target().is_some(), |d| {
                let mut d = d;
                for (key, side, id) in [
                    ("left_count", "左表语境", "left-context"),
                    ("right_count", "右表语境", "right-context"),
                ] {
                    if self
                        .grid
                        .items
                        .selected
                        .is_some_and(|i| !self.cell(i, key).is_null())
                    {
                        let button = if wide {
                            link(id, side, p)
                        } else {
                            mini(id, Icon::BookOpen, side, p)
                                .child(tiny(if key == "left_count" { "左" } else { "右" }, p))
                                .w(px(40.))
                        };
                        d = d.child(button.guided(self, p).on_click(cx.listener(
                            move |s, _, w, cx| s.count_context(key == "left_count", w, cx),
                        )))
                    }
                }
                d
            })
            .child(
                mini("copy-counts", Icon::Copy, "复制选中行和列名  Ctrl+C", p)
                    .on_click(cx.listener(|s, _, _, cx| s.copy_result(false, cx))),
            );
        let mut body = col()
            .flex_1()
            .min_h_0()
            .p(px(if wide { 19. } else { 12. }))
            .gap(px(if high { 12. } else { 7. }))
            .child(self.orb_region(title.relative(), "compare-sources"));
        if high {
            let mut bands = row().flex_shrink_0().gap(px(6.));
            for filter in [
                Changes::Left,
                Changes::Right,
                Changes::Increased,
                Changes::Decreased,
                Changes::Same,
            ] {
                let fg = match filter {
                    Changes::Increased => teal(p),
                    Changes::Decreased => p.minus,
                    Changes::Left => brand(p),
                    Changes::Right => {
                        if p.dark {
                            0xbca9ff
                        } else {
                            0x7253bd
                        }
                    }
                    _ => muted(p),
                };
                let selected = filter == v.scope;
                bands = bands.child(
                    tap(("counts-filter", filter as usize))
                        .flex_1()
                        .h(px(62.))
                        .rounded(px(12.))
                        .bg(rgb(wash(p)))
                        .border_1()
                        .border_color(if selected {
                            rgb(fg).into()
                        } else {
                            transparent_black()
                        })
                        .hover(move |d| d.bg(rgba((fg << 8) | 20)))
                        .px(px(12.))
                        .child(
                            col()
                                .min_w_0()
                                .flex_1()
                                .child(tiny(filter.label(), p))
                                .child(bold(total(filter), 18., fg).truncate()),
                        )
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.set_changes(if selected { Changes::All } else { filter }, w, cx)
                        })),
                );
            }
            body = body.child(self.orb_region(bands.relative(), "compare-changes"));
        }
        body.child(self.orb_region(options.relative(), "compare-tools"))
            .child(self.grid_view(self.count_columns(),p,cx))
            .child(tiny(format!("{metric}差值 = 右表 − 左表。单侧缺失可能由筛选条件造成，差值留空。导出仅包含当前列表。"),p).flex_shrink_0())
    }
}

#[cfg(test)]
mod tests {
    use super::CompareSide::{self, Left, Right};

    #[test]
    fn source_pickers_have_distinct_ids_and_swap_an_already_selected_source() {
        assert_eq!(Left.control(), "table-left");
        assert_eq!(Right.control(), "table-right");
        assert_eq!(CompareSide::from_control("table-left"), Some(Left));
        assert_eq!(CompareSide::from_control("table-right"), Some(Right));
        assert_eq!(CompareSide::from_control("swap-counts"), None);
        assert_eq!(Left.selection("a", "b", "a"), None);
        assert_eq!(Right.selection("a", "b", "b"), None);
        for (side, picked) in [(Left, "b"), (Right, "a")] {
            assert_eq!(side.selection("a", "b", picked), Some(("b", "a")));
        }
        assert_eq!(Left.selection("a", "b", "c"), Some(("c", "b")));
        assert_eq!(Right.selection("a", "b", "c"), Some(("a", "c")));
    }
}
