use super::*;
mod orb;

/// The visible slot and its source record must still agree at dispatch.
/// Sorting or filtering may replace one without changing the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GridRow {
    pub slot: usize,
    pub record: usize,
}

impl GridRow {
    fn result_id(self) -> String {
        format!("result-row-{}", self.record)
    }
}

#[derive(Default)]
pub struct Grid {
    pub items: Selection,
    pub pending_only: bool,
    pub scroll: UniformListScrollHandle,
    pub detail: bool,
    pub job: Option<Task<()>>,
    pending_selected: Option<usize>,
    // Only the rendered column descriptors, never a copy of table rows.
    orb_headings: std::cell::RefCell<Columns>,
}
impl Grid {
    pub fn reset(&mut self) {
        *self = Self {
            detail: true,
            ..Default::default()
        };
    }
    // The scroll handle uses display slots. Never use a source index as a
    // slot after a sort, filter, or a change to the frequency limit.
    pub(super) fn reveal_record(&self, record: usize) -> bool {
        if self.job.is_some() {
            return false;
        }
        let Some(slot) = self.items.position(record) else {
            return false;
        };
        self.scroll
            .scroll_to_item_strict(slot, ScrollStrategy::Center);
        true
    }
}
pub type Columns = Vec<(String, String, f32)>;

pub fn columns(spec: &[(&str, &str, f32)]) -> Columns {
    spec.iter()
        .map(|(key, name, weight)| (key.to_string(), name.to_string(), *weight))
        .collect()
}

struct Filter {
    page: Page,
    scope: corpus::Scope,
    history_index: usize,
    history_tab: usize,
    open_only: bool,
    pending_column: Option<&'static str>,
    query: String,
    result: String,
    rank_limit: Option<usize>,
    network_order: results::charts::NetworkOrder,
}
impl Filter {
    fn apply(
        &self,
        records: &[Value],
        ws: &Workspace,
        items: &mut Selection,
    ) -> Option<results::charts::Plot> {
        // Limit the ranked source before search/sort. Row indices continue to
        // address the original, unmodified full result.
        let records = &records[..self.rank_limit.unwrap_or(records.len()).min(records.len())];
        let project = ws.current_project.as_ref();
        let view = if self.page == Page::Corpus {
            project.and_then(|pr| {
                pr.corpus_views
                    .iter()
                    .find(|v| self.scope.view().is_some_and(|id| v["id"] == id))
                    .map(|v| View::new(v, &pr.corpus_resources))
            })
        } else {
            None
        };
        let run = project.and_then(|pr| pr.run_history.get(self.history_index));
        let keys: &[&str] = match self.page {
            Page::Corpus => &[
                "doc_id",
                "title",
                "raw_text",
                "source",
                "author",
                "institution",
                "source_profile",
                "keyword_field",
                "year",
                "category_or_tag",
                "country_or_region",
                "extra_metadata",
            ],
            Page::History if self.history_tab == 0 => &[
                "workflow_name",
                "run_id",
                "started_at",
                "status",
                "variant_label",
            ],
            Page::Dictionary => &["source", "target", "notes", "tags"],
            _ => &[],
        };
        items.rebuild(records, &self.query, keys, |r| match self.page {
            Page::Corpus => self.scope.matches(r) && view.as_ref().is_none_or(|v| v.matches(r)),
            Page::Reviews if self.open_only => r["status"] == "open",
            Page::Results => self
                .pending_column
                .is_none_or(|column| results::classification_pending(column, |key| &r[key])),
            Page::History if self.history_tab == 3 => {
                run.is_some_and(|run| r["run_id"] == run["run_id"])
            }
            _ => true,
        });
        (self.page == Page::Results).then(|| {
            results::charts::Plot::dynamic(
                &self.result,
                records,
                &items.visible,
                self.network_order,
            )
        })
    }
}
struct View<'a> {
    ids: std::collections::HashSet<&'a Value>,
    files: std::collections::HashSet<&'a Value>,
    view: &'a Value,
}
impl<'a> View<'a> {
    fn new(view: &'a Value, resources: &'a [Value]) -> Self {
        let groups = rows(&view["resource_ids"])
            .iter()
            .collect::<std::collections::HashSet<_>>();
        let files = resources
            .iter()
            .filter(|r| groups.contains(&r["id"]))
            .flat_map(|r| rows(&r["source_files"]))
            .collect();
        Self {
            ids: rows(&view["doc_ids"]).iter().collect(),
            files,
            view,
        }
    }
    fn matches(&self, row: &Value) -> bool {
        if !self.ids.is_empty() && !self.ids.contains(&row["doc_id"]) {
            return false;
        }
        if !self.files.is_empty()
            && !self
                .files
                .contains(&row["extra_metadata"]["_source_relative_path"])
            && !self
                .files
                .contains(&row["extra_metadata"]["_source_file_name"])
        {
            return false;
        }
        let view = self.view;
        view["filter_spec"].as_object().is_none_or(|filters| {
            filters.iter().all(|(k, target)| {
                let value = if row[k].is_null() || row[k] == "" {
                    string(&row["extra_metadata"][k])
                } else {
                    string(&row[k])
                };
                if target.is_array() {
                    return rows(target).iter().any(|v| string(v) == value);
                }
                if target.is_object() {
                    let terms = &target["values"];
                    let list = if terms.is_array() {
                        rows(terms)
                    } else {
                        std::slice::from_ref(terms)
                    };
                    return match field(target, "operator") {
                        "contains" => list.iter().any(|v| value.contains(&string(v))),
                        "in" => list.iter().any(|v| string(v) == value),
                        "not_in" => list.iter().all(|v| string(v) != value),
                        _ => list.first().is_some_and(|v| string(v) == value),
                    };
                }
                string(target) == value
            })
        })
    }
}

#[cfg(test)]
fn matches_view(row: &Value, view: &Value, resources: &[Value]) -> bool {
    View::new(view, resources).matches(row)
}

fn data<'a>(
    ws: &'a Workspace,
    page: Page,
    dict: &'a dictionary::DictionaryState,
    analysis: &'a results::Analysis,
    history: &'a research::History,
) -> &'a [Value] {
    let Some(pr) = &ws.current_project else {
        return &[];
    };
    match page {
        Page::Corpus => &ws.corpus,
        Page::Dictionary => rows(&dict.loaded["entries"]),
        Page::Results => rows(analysis.full.as_ref().map(|v| v.data()).unwrap_or_else(|| {
            let results = analysis
                .quick
                .as_ref()
                .map_or(&pr.results, |v| &v["results"]);
            &results[&analysis.key]
        })),
        Page::History => match history.tab {
            0 => &pr.run_history,
            1 => pr
                .run_history
                .get(history.index)
                .map_or(&[], |r| rows(&r["node_runs"])),
            2 => pr
                .run_history
                .get(history.index)
                .map_or(&[], |r| rows(&r["logs"])),
            4 => rows(history.artifact.data()),
            5 => &[],
            _ => &pr.artifact_records,
        },
        Page::Reviews => &pr.review_tasks,
        Page::Experiments => &pr.experiment_specs,
        _ => &[],
    }
}

impl Studio {
    pub fn data(&self) -> &[Value] {
        data(
            &self.ws,
            self.page,
            &self.dict,
            &self.analysis,
            &self.history,
        )
    }
    fn packed(&self) -> Option<&table::Packed> {
        match self.page {
            Page::Results => self.analysis.active_table()?.packed(),
            Page::History if self.history.tab == 4 => self.history.artifact.packed(),
            _ => None,
        }
    }
    pub fn cell(&self, i: usize, key: &str) -> &Value {
        if let Some(table) = self.packed() {
            table.cell(i, key)
        } else {
            self.data().get(i).map_or(&Value::Null, |row| &row[key])
        }
    }
    pub fn record_count(&self) -> usize {
        self.packed()
            .map_or_else(|| self.data().len(), table::Packed::len)
    }
    pub fn record(&self, i: usize) -> Option<std::borrow::Cow<'_, Value>> {
        use std::borrow::Cow;
        if let Some(table) = self.packed() {
            table.row(i).map(Cow::Owned)
        } else {
            self.data().get(i).map(Cow::Borrowed)
        }
    }
    pub fn selected(&self) -> Option<std::borrow::Cow<'_, Value>> {
        self.record(self.grid.items.selected?)
    }
    pub fn rebuild_grid(&mut self, cx: &mut Context<Self>) {
        self.grid.job = None;
        self.grid.items.selected = self
            .grid
            .items
            .selected
            .or(self.grid.pending_selected.take());
        let records = data(
            &self.ws,
            self.page,
            &self.dict,
            &self.analysis,
            &self.history,
        );
        let length = self.packed().map_or(records.len(), table::Packed::len);
        let comparison = self.analysis.comparison.as_ref().map(|v| v.scope);
        let view = Filter {
            page: self.page,
            scope: self.import.scope.clone(),
            history_index: self.history.index,
            history_tab: self.history.tab,
            open_only: self.history.open_only,
            pending_column: if self.grid.pending_only && self.is_classification() {
                textflow_core::semantic::classification_column(textflow_core::result_base(
                    &self.analysis.key,
                ))
            } else {
                None
            },
            query: self.query.clone(),
            result: self.analysis.key.clone(),
            network_order: self.analysis.network_order,
            rank_limit: if self.page == Page::Results
                && comparison.is_none()
                && !self.analysis.all_frequencies
            {
                self.ws
                    .current_project
                    .as_ref()
                    .and_then(|pr| self.analysis.frequency_limit(pr, length))
            } else {
                None
            },
        };
        self.grid.scroll.scroll_to_item(0, ScrollStrategy::Top);
        reset(&self.inspector);
        // SVG layout and rasterization stay on a worker even for a one-row chart.
        let figure = self.page == Page::Results && results::charts::mapped(&view.result);
        if figure
            || (self.packed().is_some() || length >= 4096)
                && (self.page == Page::Corpus
                    || self.page == Page::Dictionary
                    || self.page == Page::History && self.history.tab == 4
                    || self.page == Page::Results && self.analysis.active_table().is_some())
        {
            let ws = self.ws.clone();
            let values = if self.page == Page::Results {
                self.analysis.active_table().cloned()
            } else if self.page == Page::History {
                Some(self.history.artifact.clone())
            } else {
                None
            };
            let dict = self.dict.loaded.clone();
            let preview = if figure && values.is_none() {
                records.iter().take(160).cloned().collect::<Vec<_>>()
            } else {
                vec![]
            };
            let mut selection = self.grid.items.for_rebuild();
            // While the filter is pending, no operation can accidentally use
            // a stale selection, e.g. running quick statistics on all rows.
            self.grid.pending_selected = self.grid.items.selected;
            self.grid.items.visible.clear();
            self.grid.items.selected = None;
            if self.page == Page::Results {
                self.analysis.plot = Default::default();
            }
            self.grid.job = Some(cx.spawn(async move |this, cx| {
                if !view.query.is_empty() {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(55))
                        .await;
                }
                let (items, plot) = cx
                    .background_spawn(async move {
                        if let Some(table) = values.as_ref().and_then(results::Complete::packed) {
                            table.select_changes(
                                &mut selection,
                                &view.query,
                                view.rank_limit,
                                comparison.unwrap_or_default(),
                            );
                            if let Some(column) = view.pending_column {
                                selection.visible.retain(|&i| {
                                    results::classification_pending(column, |key| {
                                        table.cell(i, key)
                                    })
                                });
                                let slot = selection
                                    .selected
                                    .and_then(|id| selection.position(id))
                                    .unwrap_or_default();
                                selection.select_at(slot);
                            }
                            let plot =
                                (view.page == Page::Results && comparison.is_none()).then(|| {
                                    results::charts::Plot::packed(
                                        &view.result,
                                        &selection.visible,
                                        table,
                                        view.network_order,
                                    )
                                });
                            return (selection, plot);
                        }
                        let items = match view.page {
                            Page::Corpus => ws.corpus.as_slice(),
                            Page::Dictionary => rows(&dict["entries"]),
                            _ => values.as_ref().map_or(preview.as_slice(), |table| {
                                table.index();
                                rows(table.data())
                            }),
                        };
                        let plot = view.apply(items, &ws, &mut selection);
                        (selection, plot)
                    })
                    .await;
                let _ = this.update(cx, |s, cx| {
                    s.grid.items = items;
                    s.grid.pending_selected = None;
                    if let Some(plot) = plot {
                        s.analysis.plot = plot
                    }
                    s.grid.job = None;
                    s.reveal_lesson_selection();
                    cx.notify();
                });
            }));
            return;
        }
        if self.page == Page::Results
            && let Some(table) = &self.analysis.full
        {
            table.index()
        }
        if self.page == Page::History && self.history.tab == 4 {
            self.history.artifact.index();
        }
        if let Some(plot) = view.apply(records, &self.ws, &mut self.grid.items) {
            self.analysis.plot = plot;
        }
        self.reveal_lesson_selection();
        if self.page == Page::History && self.history.tab == 0 {
            if self.grid.items.sort.is_none() {
                self.grid.items.visible.reverse()
            }
            self.grid.items.selected = if self.grid.items.visible.contains(&self.history.index) {
                Some(self.history.index)
            } else {
                self.grid.items.visible.first().copied()
            };
            if let Some(i) = self.grid.items.selected {
                self.history.index = i
            }
        }
    }

    pub fn grid_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(w) {
            return;
        }
        match key {
            "enter" => self.activate_row(w, cx),
            "up" | "down" | "home" | "end" => {
                let delta = match key {
                    "up" => -1,
                    "down" => 1,
                    "end" => isize::MAX,
                    _ => isize::MIN,
                };
                if let Some(i) = self.grid.items.step(delta) {
                    self.grid.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
                    self.row_selected();
                    cx.notify();
                }
            }
            _ => {}
        }
    }
    pub(crate) fn select_grid_row(
        &mut self,
        row: GridRow,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.grid.items.visible.get(row.slot) != Some(&row.record) {
            return false;
        }
        w.focus(&self.focus, cx);
        self.grid.items.select_at(row.slot);
        self.row_selected();
        cx.notify();
        true
    }

    pub(crate) fn sort_grid_column(&mut self, key: &str, cx: &mut Context<Self>) {
        self.grid.items.sort_by(key);
        self.rebuild_grid(cx);
        cx.notify();
    }

    fn row_selected(&mut self) {
        reset(&self.inspector);
        if self.page == Page::History
            && self.history.tab == 0
            && let Some(i) = self.grid.items.selected
        {
            self.history.index = i
        }
    }
    pub fn activate_row(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.classification_selected() {
            self.show_classification(w, cx);
            return;
        }
        let Some(i) = self.grid.items.selected else {
            return;
        };
        let Some(row) = self.record(i) else {
            return;
        };
        match self.page {
            Page::Corpus => self.edit_document(Some(i), w, cx),
            Page::Dictionary if self.dict.loaded["editable"] == true => {
                self.edit_entry(Some(i), w, cx)
            }
            Page::History if self.history.tab == 0 => self.run_tab(1, w, cx),
            Page::History if self.history.tab == 3 => self.read_artifact(false, w, cx),
            Page::History if self.history.tab == 1 => self.node_detail(i, w, cx),
            Page::Experiments => self.edit_experiment(Some(i), w, cx),
            _ => {
                let record = row.into_owned();
                let form = Self::details_form(format!("{} · 详细信息", self.page.label()), &record);
                let form = if self.page == Page::Reviews {
                    form.with_role(forms::FormRole::ReviewDetails)
                } else {
                    form
                };
                self.show(form, w, cx)
            }
        }
    }
    pub fn search_row(&self, p: Palette) -> Div {
        let input = div()
            .flex_1()
            .max_w(px(286.))
            .child(search_field(p, &self.search));
        #[cfg(feature = "capture")]
        let input = input.on_children_prepainted(|bounds, _, cx| {
            gpui_liquid_glass::capture::record("grid-search", &bounds, cx);
        });
        let bar = row()
            .flex_1()
            .gap(px(9.))
            .child(self.coach_frame("grid-search", input, p))
            .child(
                tiny(
                    {
                        let n = if self.page == Page::Results {
                            self.analysis.marked_rows().len()
                        } else {
                            0
                        };
                        if n == 0 {
                            format!("{} 项", count(self.grid.items.visible.len()))
                        } else {
                            format!("选中 {n}/{}", count(self.grid.items.visible.len()))
                        }
                    },
                    p,
                )
                .flex_shrink_0(),
            );
        #[cfg(feature = "capture")]
        let bar = bar.on_children_prepainted(|bounds, _, cx| {
            gpui_liquid_glass::capture::record("grid-tools", &bounds, cx);
        });
        bar
    }

    pub fn grid_view(&self, cols: Columns, p: Palette, cx: &Context<Self>) -> Div {
        if self.grid.job.is_some() {
            return blank(
                Icon::Search,
                "正在整理数据",
                "正在后台更新筛选与排序。可以继续输入搜索词。",
                p,
            );
        }
        let n = self.grid.items.visible.len();
        if n == 0 {
            if self.page == Page::Corpus
                && !self.ws.corpus.is_empty()
                && self.query.is_empty()
                && let corpus::Scope::Missing(key) = self.import.scope
            {
                let title = format!("{}已补齐", corpus::field_label(key));
                return blank(
                    Icon::CircleCheck,
                    &title,
                    format!(
                        "已核对全部 {} 篇文档，当前没有缺失项。",
                        count(self.ws.corpus.len())
                    ),
                    p,
                )
                .child(link("review-all", "查看全部语料", p).on_click(
                    cx.listener(|s, _, w, cx| s.jump_to_scope(corpus::Scope::All, w, cx)),
                ));
            }
            return blank(
                Icon::Search,
                if self.query.is_empty() {
                    "暂无数据"
                } else {
                    "未找到匹配项"
                },
                if self.query.is_empty() {
                    "所选范围内没有可显示的记录。"
                } else {
                    "请更换搜索词，或清除当前筛选。"
                },
                p,
            );
        }
        let id_width = px(43. + 8. * n.to_string().len().saturating_sub(5) as f32);
        let inspecting = self.orb_inspecting();
        let measure_columns = inspecting || self.orb_measure_grid();
        if inspecting && *self.grid.orb_headings.borrow() != cols {
            self.grid.orb_headings.borrow_mut().clone_from(&cols);
        }
        let total: f32 = cols.iter().map(|(_, _, weight)| *weight).sum();
        let widths = cols
            .into_iter()
            .map(|(a, b, w)| (a, b, w / total))
            .collect::<Vec<_>>();
        let headers = row()
            .w_full()
            .h(px(36.))
            .rounded(px(8.))
            .when(self.coach_target() == Some("grid-header"), |row| {
                self.coach_frame("grid-header", row, p)
            })
            .px(px(10.))
            .flex_shrink_0()
            .bg(rgb(wash(p)))
            .child(tiny("#", p).w(id_width).pl(px(6.)).flex_shrink_0())
            .child(row().flex_1().children(widths.iter().enumerate().map(
                |(j, (key, name, portion))| {
                    let k = key.clone();
                    let sorted = self.grid.items.sort.as_ref().filter(|(col, _)| col == key);
                    tap(("sort", j))
                        .w(relative(*portion))
                        .h(px(28.))
                        .gap(px(4.))
                        .px(px(4.))
                        .hover(move |s| s.bg(tint(p.blue, 16)))
                        .rounded(px(5.))
                        .aria_label(format!("按{name}排序"))
                        .child(bold(name.clone(), 12., muted(p)).truncate().when(
                            self.page == Page::Results,
                            |label| {
                                // Keep term and document counts distinguishable.
                                self.orb_mark(label.relative(), crate::coach::Subject::Reading)
                            },
                        ))
                        .when_some(sorted, |d, (_, rev)| {
                            d.child(icon(
                                if *rev { Icon::ArrowDown } else { Icon::ArrowUp },
                                12.,
                                brand(p),
                            ))
                        })
                        .when(measure_columns, |header| {
                            self.orb_mark(
                                header.relative(),
                                crate::coach::Subject::Column(key.clone(), None),
                            )
                        })
                        .on_click(cx.listener(move |s, _, _, cx| s.sort_grid_column(&k, cx)))
                },
            )))
            .child(div().w(px(18.)).flex_shrink_0());
        let guided_row = self.coach_result_row();
        let list = uniform_list(
            "grid",
            n,
            cx.processor(move |s, range: Range<usize>, _, cx| {
                range
                    .filter_map(|i| {
                        let index = *s.grid.items.visible.get(i)?;
                        let at = GridRow {
                            slot: i,
                            record: index,
                        };
                        let record = s.record(index)?;
                        let record = record.as_ref();
                        let selected = s.grid.items.selected == Some(index);
                        let key = [
                            "artifact_id",
                            "review_id",
                            "entry_id",
                            "id",
                            "node_id",
                            "experiment_id",
                            "run_id",
                        ]
                        .iter()
                        .find_map(|k| record[k].as_str())
                        .map_or_else(|| format!("data-{index}"), |k| format!("data-{k}-{index}"));
                        let cells = row().flex_1().children(widths.iter().enumerate().map(
                            |(j, (key, _, width))| {
                                let label = field(record, key);
                                let value = match key.as_str() {
                                    "created_at" | "updated_at" | "timestamp" | "started_at"
                                    | "ended_at" => timestamp(label),
                                    "status" => results::status(label).into(),
                                    "score"
                                    | "similarity"
                                    | "lexical_score"
                                    | "semantic_contribution"
                                    | "lexical_contribution"
                                        if record["semantic_rank"].is_number() =>
                                    {
                                        record[key].as_f64().map_or_else(
                                            || display(&record[key]),
                                            results::search_number,
                                        )
                                    }
                                    "review_type" => research::review_label(label).into(),
                                    "rule_type" => dictionary::dictionary_label(label).into(),
                                    "term" | "term_a" | "term_b" | "keyword"
                                        if s.page == Page::Results && record[key].is_string() =>
                                    {
                                        s.phrase_title(label).unwrap_or(label).to_owned()
                                    }
                                    "run_mode" => match label {
                                        "full" => "完整运行",
                                        "incremental" => "增量运行",
                                        _ => label,
                                    }
                                    .into(),
                                    "action" => match label {
                                        "drop" => "移除",
                                        "keep" => "保留",
                                        "replace" => "替换",
                                        "protect" => "保护",
                                        "merge" => "合并",
                                        _ => label,
                                    }
                                    .into(),
                                    "kind" if s.page == Page::History => match label {
                                        "table" => "数据表",
                                        "export" => "导出",
                                        "corpus" => "语料",
                                        _ => label,
                                    }
                                    .into(),
                                    "node_id" if s.page == Page::History => s
                                        .project()
                                        .and_then(|p| p.run_history.get(s.history.index))
                                        .and_then(|r| {
                                            rows(&r["node_runs"])
                                                .iter()
                                                .find(|n| n["node_id"] == label)
                                        })
                                        .map_or(label, |n| field(n, "label"))
                                        .to_owned(),
                                    "cluster_id"
                                        if s.page == Page::Results
                                            && s.analysis.quick.is_none() =>
                                    {
                                        let id = string(&record[key]);
                                        let name = s.project().and_then(|pr| {
                                            let map = &pr.results["cluster_label_map"];
                                            map[&s.analysis.key][&id]
                                                .as_str()
                                                .or_else(|| map[&id].as_str())
                                        });
                                        if let Some(name) = name {
                                            format!("{id} · {name}")
                                        } else {
                                            id
                                        }
                                    }
                                    "variant_matrix" => format!("{} 组", rows(&record[key]).len()),
                                    "enabled" if record[key] == true => "启用".into(),
                                    "ratio" | "coverage_ratio"
                                        if record["tf"].is_number() && record["df"].is_number() =>
                                    {
                                        record[key].as_f64().map_or_else(String::new, |r| {
                                            format!("{:.2}%", r * 100.)
                                        })
                                    }
                                    "count_delta"
                                        if record[key].as_i64().is_some_and(|n| n > 0) =>
                                    {
                                        format!("+{}", record[key])
                                    }
                                    "enabled" => "停用".into(),
                                    _ if s.page == Page::Results && !label.is_empty() => {
                                        results::metric_value(&s.analysis.key, key, record)
                                    }
                                    _ => display(&record[key]),
                                };
                                let value = if value.trim().is_empty() {
                                    "—".to_string()
                                } else {
                                    value
                                };
                                let fg = match key.as_str() {
                                    "status"
                                        if matches!(
                                            label,
                                            "completed" | "ready" | "resolved" | "success"
                                        ) =>
                                    {
                                        teal(p)
                                    }
                                    "status" if matches!(label, "failed" | "error") => p.minus,
                                    "status" if matches!(label, "open" | "warning") => p.amber,
                                    "count_change" if label == "增加" => teal(p),
                                    "count_change" if label == "减少" => p.minus,
                                    "count_delta"
                                        if record[key].as_i64().is_some_and(|n| n > 0) =>
                                    {
                                        teal(p)
                                    }
                                    "count_delta"
                                        if record[key].as_i64().is_some_and(|n| n < 0) =>
                                    {
                                        p.minus
                                    }
                                    "enabled" if record[key] == true => teal(p),
                                    _ if selected && j == 0 => brand(p),
                                    _ if j == 0 => ink(p),
                                    _ => muted(p),
                                };
                                div()
                                    .w(relative(*width))
                                    .pl(px(4.))
                                    .pr(px(10.))
                                    .child(
                                        text(clip(&value, 180), 13., fg)
                                            .whitespace_nowrap()
                                            .truncate()
                                            .font_weight(if selected && j == 0 {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            }),
                                    )
                                    .id(("cell", j))
                                    .when(
                                        s.page == Page::Results && record[key].is_number(),
                                        |cell| {
                                            s.orb_mark(
                                                cell.relative(),
                                                crate::coach::Subject::Number,
                                            )
                                        },
                                    )
                                    .when(measure_columns, |cell| {
                                        s.orb_mark(
                                            cell.relative(),
                                            crate::coach::Subject::Column(key.clone(), Some(at)),
                                        )
                                    })
                                    .when(!inspecting, |cell| {
                                        let tip = clip(&value, 165);
                                        cell.tooltip(move |w, cx| {
                                            Tooltip::new(tip.clone()).build(w, cx)
                                        })
                                    })
                            },
                        ));
                        let slot = row().h(px(41.)).w_full().py(px(1.));
                        #[cfg(feature = "capture")]
                        let slot = slot.when(s.page == Page::Results, |d| {
                            let plain = s.prefs.orb_hidden;
                            d.on_children_prepainted(move |bounds, w, cx| {
                                gpui_liquid_glass::capture::record(&at.result_id(), &bounds, cx);
                                if plain && let Some(b) = bounds.first() {
                                    gpui_liquid_glass::capture::record(
                                        &format!("plain-{}", at.result_id()),
                                        &[*b, w.content_mask().bounds],
                                        cx,
                                    );
                                }
                                if i == 0 {
                                    gpui_liquid_glass::capture::record(
                                        "result-first-row",
                                        &bounds,
                                        cx,
                                    )
                                }
                                if selected {
                                    gpui_liquid_glass::capture::record(
                                        "result-selected-row",
                                        &bounds,
                                        cx,
                                    )
                                }
                            })
                        });
                        Some(
                            slot.child(
                                row()
                                    .id(key)
                                    .cursor_pointer()
                                    .w_full()
                                    .h_full()
                                    .rounded(px(8.))
                                    .px(px(10.))
                                    .when(selected, |d| {
                                        d.bg(tint(brand(p), if p.dark { 45 } else { 23 }))
                                    })
                                    .when(!selected, |d| d.hover(move |s| s.bg(rgb(wash(p)))))
                                    .when(s.page == Page::Dictionary, |d| {
                                        s.mark_dictionary_entry(d, index)
                                    })
                                    .when(guided_row == Some(index), |d| {
                                        s.orb_mark(
                                            s.orb_reading_target(d.relative()),
                                            crate::coach::Subject::Control(at.result_id().into()),
                                        )
                                    })
                                    .when(selected && guided_row != Some(index), |d| {
                                        s.orb_mark(d.relative(), crate::coach::Subject::Reading)
                                    })
                                    .child(
                                        text(
                                            if s.page == Page::History && s.history.tab == 0 {
                                                format!("#{}", index + 1)
                                            } else {
                                                (i + 1).to_string()
                                            },
                                            11.5,
                                            if selected { brand(p) } else { p.faint },
                                        )
                                        .w(id_width)
                                        .pl(px(6.))
                                        .flex_shrink_0(),
                                    )
                                    .child(cells)
                                    .child(div().w(px(18.)).flex_shrink_0().child(icon(
                                        Icon::ChevronRight,
                                        13.,
                                        if selected { brand(p) } else { p.faint },
                                    )))
                                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                                        if s.select_grid_row(at, w, cx) && e.click_count() >= 2 {
                                            s.activate_row(w, cx)
                                        }
                                    })),
                            ),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.grid.scroll)
        .size_full();
        col().flex_1().gap(px(4.)).child(headers).child(
            div().relative().flex_1().min_h_0().child(list).child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::vertical(&self.grid.scroll)),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Grid, GridRow, matches_view};
    use serde_json::json;

    #[test]
    fn revealing_results_respects_filters_and_never_changes_the_selection() {
        let records = [
            json!({"term":"甲", "tf":2}),
            json!({"term":"乙", "tf":8}),
            json!({"term":"丙", "tf":4}),
        ];
        let mut grid = Grid::default();
        grid.items.sort_by("tf");
        grid.items.rebuild(&records, "", &[], |r| r["term"] != "乙");
        assert_eq!(grid.items.visible, [2, 0]);
        assert_eq!(grid.items.selected, Some(2));
        assert!(grid.reveal_record(0));
        assert!(!grid.reveal_record(1));
        assert_eq!(grid.items.selected, Some(2));
        assert_eq!(grid.items.ordinal(), Some(1));
        let id = |slot| {
            GridRow {
                slot,
                record: grid.items.visible[slot],
            }
            .result_id()
        };
        assert_eq!(id(0), "result-row-2");
        assert_eq!(id(1), "result-row-0");
    }
    #[test]
    fn resource_and_metadata_filters() {
        let r = json!({"doc_id":"d","year":2021,"extra_metadata":{"city":"北京","_source_file_name":"a.txt"}});
        let view = json!({"resource_ids":["1"],"filter_spec":{"year":{"operator":"in","values":[2021,2022]},"city":{"operator":"contains","values":["北"]}}});
        assert!(matches_view(
            &r,
            &view,
            &[json!({"id":"1","source_files":["a.txt"]})]
        ));
        assert!(!matches_view(
            &r,
            &view,
            &[json!({"id":"1","source_files":["b.txt"]})]
        ));
        assert!(!matches_view(&r, &json!({"doc_ids":["other"]}), &[]));
    }
}
