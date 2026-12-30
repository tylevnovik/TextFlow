//! Shared visible slices and graph marks. Saving a chart never re-queries an
//! unfiltered result table or substitutes a project-wide report chart.
use super::*;
use textflow_core::figure::{Bar, Document, Group, Plot as Figure, Point, View};

pub(super) fn network_title(key: &str) -> &'static str {
    match key {
        "cooccurrence_table" => "共现网络",
        "semantic_duplicates" => "疑似重复",
        _ => "语义近邻网络",
    }
}

pub(super) fn similarity_method(r: &Value) -> &str {
    match field(r, "similarity_method") {
        "cosine" => "余弦相似度",
        "jaccard" => "Jaccard 交并比",
        "dice" => "Sørensen–Dice 系数",
        "" => "相似度",
        m => m,
    }
}
fn count_metric(r: &Value) -> &'static str {
    match field(r, "count_unit") {
        "document" => "共现篇数",
        "sentence" => "共现句数",
        "window" => "共现窗口数",
        _ => "共现命中数",
    }
}
fn score_metric(r: &Value) -> &str {
    match field(r, "score_method") {
        "log_count" => "对数计数",
        "count" => "计数",
        "share" => "计数占比",
        "pmi" => "PMI",
        "npmi" => "NPMI",
        "llr" => "LLR",
        "" => "共现得分",
        other => other,
    }
}
pub(super) fn score_limit(h: f32) -> usize {
    (((h - 54.) / 32.) as usize).clamp(1, 9)
}
pub(super) fn rank_limit(h: f32) -> usize {
    (((h - 54.) / 36.) as usize).clamp(1, 9)
}
pub(super) fn group_limit(h: f32) -> usize {
    (((h - 108.) / 23.) as usize).clamp(1, 8)
}
fn network_limit(h: f32) -> usize {
    if h < 199. { 4 } else { 8 }
}

pub(super) fn years(
    all: &[(i64, u64, usize)],
    width: f32,
    index: Option<usize>,
) -> &[(i64, u64, usize)] {
    let capacity = (((width - 88.) / 45.) as usize).clamp(1, 160);
    let selected = all.iter().position(|v| Some(v.2) == index).unwrap_or(0);
    let start = selected
        .saturating_sub(capacity / 2)
        .min(all.len().saturating_sub(capacity));
    &all[start..(start + capacity).min(all.len())]
}

impl Plot {
    pub(super) fn scatter_points(
        &self,
        index: Option<usize>,
    ) -> impl Iterator<Item = &(f32, f32, usize, usize)> {
        self.points
            .iter()
            .step_by(self.scatter_step())
            .filter(move |p| Some(p.3) != index)
            .chain(self.points.iter().find(|p| Some(p.3) == index))
    }

    fn cooccurrence<'a>(
        &self,
        r: &Value,
        flip: bool,
        limit: usize,
        cell: impl Fn(usize, &str) -> &'a Value,
    ) -> Option<Network> {
        let term = field(r, if flip { "term_b" } else { "term_a" });
        let edges = self.neighbors.get(term)?;
        let hits = &edges.best[..edges.best.len().min(limit)];
        let scored = self.order == NetworkOrder::Score;
        let measure = count_metric(r);
        let metric = if scored { score_metric(r) } else { measure };
        let lo = hits.iter().map(|e| e.score).fold(0., f64::min);
        let hi = hits.iter().map(|e| e.score).fold(0., f64::max);
        let links = hits
            .iter()
            .map(|e| {
                let i = e.index;
                let name = string(cell(i, if e.center_target { "term_a" } else { "term_b" }));
                let n = string(cell(i, "cooccurrence_count"));
                let mut tooltip = format!("{term} × {name}\n{measure} {n}");
                if let Some(value) = cell(i, "score").as_f64() {
                    tooltip.push_str(&format!("    {} {value:.5}", score_metric(r)));
                }
                Connection {
                    name: name.clone(),
                    identity: name,
                    quantity: if scored { format!("{:.4}", e.score) } else { n },
                    value: e.score,
                    tooltip,
                    strength: fraction(e.score, lo, hi),
                    index: i,
                }
            })
            .collect();
        Some(Network {
            center: term.into(),
            identity: term.into(),
            metric: metric.into(),
            order: if self.order == NetworkOrder::Table {
                "按表格顺序"
            } else {
                "从高到低，同值按表格顺序"
            }
            .into(),
            total: edges.total,
            limit,
            links,
        })
    }
}

impl Studio {
    pub(super) fn network_view(&self, r: &Value, h: f32) -> Option<Network> {
        let plot = &self.analysis.plot;
        let flip = self.analysis.flip;
        let capacity = network_limit(h);
        if result_base(&self.analysis.key) == "cooccurrence_table" {
            let limit = self
                .analysis
                .network_limit
                .unwrap_or(capacity)
                .min(capacity);
            return plot.cooccurrence(r, flip, limit, |i, k| self.cell(i, k));
        }
        let [unit, doc, title] = endpoints(flip);
        let center = first_text(&[&r[unit], &r[doc]]);
        let source = identity(&r[unit], &r[doc]);
        let nodes = plot.similar.get(center)?;
        let mut hits = nodes
            .best
            .iter()
            .take(capacity)
            .copied()
            .collect::<Vec<_>>();
        let mut pinned = false;
        if let Some(index) = self.grid.items.selected
            && !hits.iter().any(|e| e.index == index)
            && let Some(score) = r["similarity"].as_f64()
        {
            if hits.len() == capacity {
                hits.pop();
            }
            hits.push(Neighbor {
                score,
                index,
                center_target: flip,
            });
            pinned = true;
        }
        let links = hits
            .iter()
            .map(|hit| {
                let [u, d, t] = endpoints(!hit.center_target);
                let target = first_text(&[self.cell(hit.index, u), self.cell(hit.index, d)]);
                let full = first_text(&[self.cell(hit.index, t)]);
                let id = identity(self.cell(hit.index, u), self.cell(hit.index, d));
                Connection {
                    name: edge_caption(target, full),
                    quantity: format!("{:.3}", hit.score),
                    tooltip: format!(
                        "{source}  ↔  {id}\n{}\n余弦相似度 {:.6}",
                        clip(full, 72),
                        hit.score
                    ),
                    strength: ((hit.score as f32 + 1.) * 0.5).clamp(0., 1.),
                    index: hit.index,
                    value: hit.score,
                    identity: id,
                }
            })
            .collect();
        Some(Network {
            center: edge_caption(center, field(r, title)),
            identity: source,
            links,
            metric: "余弦相似度".into(),
            limit: capacity,
            total: nodes.total,
            order: if pinned {
                "降序，末项保留选中关系"
            } else {
                "从高到低"
            }
            .into(),
        })
    }

    pub(super) fn network_options(&mut self, h: f32, w: &mut Window, cx: &mut Context<Self>) {
        let selected = match self.analysis.plot.order {
            NetworkOrder::Count => "count",
            NetworkOrder::Score => "score",
            NetworkOrder::Table => "table",
        };
        let Some(r) = self.selected() else { return };
        let count = count_metric(&r);
        let mut orders = vec![
            ("count".into(), format!("{count}从高到低")),
            ("table".into(), "按当前表格顺序".into()),
        ];
        if r["score"].is_number() {
            orders.push(("score".into(), format!("{} 从高到低", score_metric(&r))));
        }
        let mut sizes = vec![("auto".into(), "随窗口调整".into())];
        sizes.extend((1..=8).map(|n| (n.to_string(), format!("最多 {n} 条"))));
        let limit = self
            .analysis
            .network_limit
            .map_or_else(|| "auto".into(), |n| n.to_string());
        self.show(Form::new("共现网络设置",vec![
            Item::pick("order","关系排序",selected,orders),
            Item::pick("limit","邻居数量",limit,sizes),
        ]).detail(format!("当前可放下 {} 条关系。扩大窗口最多显示 8 条。同值时沿用表格顺序。只调整视图，原始计数保持不变。",network_limit(h)))
          .commit("应用",|s,v,_,cx|{
              s.analysis.network_order=match field(&v,"order"){
                  "score"=>NetworkOrder::Score,"table"=>NetworkOrder::Table,_=>NetworkOrder::Count,
              };
              s.analysis.network_limit=field(&v,"limit").parse::<usize>().ok().filter(|k|(1..=8).contains(k));
              s.rebuild_grid(cx);
              cx.notify();
              Ok(())
          }),w,cx);
    }

    pub(super) fn frequency_detail(&self, r: &Value) -> (String, String) {
        let total = r["tf"]
            .as_u64()
            .zip(r["ratio"].as_f64())
            .and_then(|(tf, ratio)| {
                textflow_core::model::retained_tokens(tf, ratio, r["retained_tokens"].as_u64())
            });
        let docs = r["documents_in_scope"].as_u64().or_else(|| {
            if let Some(v) = &self.analysis.quick {
                return v["document_count"].as_u64();
            }
            let run = self.project()?.latest()?;
            let plan = &run["execution_plan"];
            let route = plan["count_inputs"][&self.analysis.key]["route"]
                .as_u64()
                .unwrap_or(1);
            let routes = rows(&plan["text_routes"]);
            if routes.is_empty() && route == 1 {
                return run["processed_document_count"].as_u64();
            }
            routes.get(route.checked_sub(1)? as usize)?["documents"].as_u64()
        });
        let ratio = |key: &str, total: Option<u64>, unit: &str| {
            if let (Some(n), Some(d)) = (r[key].as_u64(), total)
                && d > 0
                && n <= d
            {
                format!("{n}/{d} {unit} · {:.2}%", 100. * n as f64 / d as f64)
            } else {
                format!("{} {unit} · 分母未知", display(&r[key]))
            }
        };
        (ratio("tf", total, "次"), ratio("df", docs, "篇"))
    }

    pub(super) fn save_chart_button(&self, h: f32, p: Palette, cx: &Context<Self>) -> Div {
        row()
            .flex_shrink_0()
            .on_children_prepainted(|_bounds, _, _cx| {
                #[cfg(feature = "capture")]
                gpui_liquid_glass::capture::record("save-current-chart", &_bounds, _cx);
            })
            .child(
                link("save-current-chart", "保存当前图", p)
                    .guided(self, p)
                    .tooltip(|w, cx| {
                        Tooltip::new(
                            "保存 PNG、SVG 和图表数据 JSON。请核对项目名和搜索词，JSON 还可能含图中省略的编号、标题或机构名。",
                        )
                        .build(w, cx)
                    })
                    .on_click(cx.listener(move |s, _, w, cx| s.save_current_chart(h, p, w, cx))),
            )
    }

    fn save_current_chart(&mut self, h: f32, p: Palette, w: &mut Window, cx: &mut Context<Self>) {
        if self.grid.job.is_some() || self.analysis.loading.is_some() {
            self.notice.attention("图表还在更新，请稍后保存");
            cx.notify();
            return;
        }
        let Some(view) = self.chart_snapshot(h, p) else {
            self.notice
                .attention("当前没有可保存的图表，请先选择一条结果");
            cx.notify();
            return;
        };
        let (op, data) = if let Some(quick) = &self.analysis.quick {
            (
                Op::ExportQuick,
                json!({"input_sha256":quick["input_sha256"],"current_chart":view}),
            )
        } else {
            let Some(run) = self.project().and_then(Project::latest) else {
                return;
            };
            (
                Op::ExportProject,
                json!({"run_id":run["run_id"],"current_chart":view}),
            )
        };
        self.send(op, data, w, cx);
    }

    fn chart_snapshot(&self, h: f32, p: Palette) -> Option<View> {
        let project = self.project()?;
        let key = self.analysis.key.as_str();
        let base = result_base(key);
        let loaded = self.record_count();
        let total = self
            .analysis
            .quick
            .as_ref()
            .map_or_else(
                || project.result_counts.get(key).copied(),
                |m| m["result_counts"][key].as_u64().map(|n| n as usize),
            )
            .unwrap_or(loaded);
        let selected = self.grid.items.selected?;
        let r = self.record(selected)?;
        let plot = &self.analysis.plot;
        let mut title = self.result_title(key);
        let mut selection = format!("选中原表第 {} 行", selected + 1);
        let data = if textflow_core::figure::scene::family(base).is_some() {
            title = field(&r, "view_title").into();
            let indices = plot.terms.iter().map(|v| v.0).collect::<Vec<_>>();
            let rows = indices
                .iter()
                .map(|&i| self.record(i).map(|r| r.into_owned()))
                .collect::<Option<Vec<_>>>()?;
            Figure::Mapped { indices, rows }
        } else if matches!(base, "term_cloud" | "term_ranking") {
            title = field(&r, "view_title").into();
            let items = plot
                .terms
                .iter()
                .map(|&(index, _)| {
                    let value = self.cell(index, "weight").as_f64()?;
                    Some(Bar {
                        index,
                        name: self.cell(index, "term").as_str()?.into(),
                        value,
                        quantity: value.to_string(),
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Figure::Terms {
                cloud: base == "term_cloud",
                palette: field(&r, "palette").into(),
                items,
            }
        } else if base == "cooccurrence_table" || pair_key(key) {
            let network = self.network_view(&r, h)?;
            title = network_title(base).into();
            selection = format!("中心 · {}", network.identity);
            Figure::Network(network)
        } else if base == "term_year_table" {
            let term = field(&r, "term");
            let all = plot.years.get(term)?;
            let bars = years(all, self.panel_width, Some(selected))
                .iter()
                .map(|&(year, v, i)| Bar {
                    index: i,
                    name: year.to_string(),
                    value: v as f64,
                    quantity: v.to_string(),
                })
                .collect();
            title = format!("「{term}」的年度词频");
            selection = format!("选中 {} 年 · {} 次", r["year"], r["tf_in_year"]);
            Figure::Bars {
                bars,
                vertical: true,
                metric: format!("年度词频（次） · 共 {} 个有记录的年份", all.len()),
            }
        } else if matches!(base, "semantic_projection" | "clustering_result") {
            let semantic = base == "semantic_projection";
            title = if semantic {
                format!("语义地图 · {}", field(&r, "method").to_ascii_uppercase())
            } else {
                "文档聚类".into()
            };
            let color = |g| {
                if semantic && g == usize::MAX {
                    muted(p)
                } else {
                    group_color(g, p)
                }
            };
            let group = |g| group_name(g, semantic, plot.topic_colors);
            selection = format!(
                "选中 · {} {}",
                identity(&r["unit_id"], &r["doc_id"]),
                field(&r, "title")
            );
            let points = plot
                .scatter_points(Some(selected))
                .map(|&(x, y, g, i)| Point {
                    plot_x: x,
                    plot_y: y,
                    x: self.cell(i, "x").as_f64().unwrap_or_default(),
                    y: self.cell(i, "y").as_f64().unwrap_or_default(),
                    index: i,
                    group: group(g),
                    color: color(g),
                    label: identity(self.cell(i, "unit_id"), self.cell(i, "doc_id")),
                })
                .collect();
            let legend = plot
                .groups
                .iter()
                .take(group_limit(h))
                .map(|(&g, &n)| Group {
                    name: group(g),
                    color: color(g),
                    count: n,
                })
                .collect();
            Figure::Scatter {
                points,
                legend,
                groups: plot.groups.len(),
                step: plot.scatter_step(),
            }
        } else if base == "similarity_table" {
            let doc = |side: &str| Document {
                id: string(&r[format!("doc_id_{side}")]),
                title: string(&r[format!("title_{side}")]),
                institution: string(&r[format!("institution_{side}")]),
                year: string(&r[format!("year_{side}")]),
            };
            Figure::Pair {
                a: doc("a"),
                b: doc("b"),
                method: similarity_method(&r).into(),
                score: r["similarity"].as_f64()?,
            }
        } else if score_fields(base).is_some() {
            title = plot.title.into();
            let bars = plot
                .scores
                .iter()
                .take(score_limit(h))
                .map(|(name, v, i)| Bar {
                    name: name.clone(),
                    value: *v,
                    quantity: format!("{v:.4}"),
                    index: *i,
                })
                .collect();
            Figure::Bars {
                bars,
                vertical: false,
                metric: "按图中数值从高到低".into(),
            }
        } else {
            let (name, value) = self.rank_detail(base, &r);
            selection = if base == "frequency_table" {
                format!(
                    "选中 · {name}    保留词次占比 {value}    文档覆盖率 {}",
                    self.frequency_detail(&r).1
                )
            } else {
                format!("选中 · {name}    {value}")
            };
            title = self.rank_title().to_string();
            let bars = plot
                .ranks
                .iter()
                .take(rank_limit(h))
                .map(|(name, v, i)| Bar {
                    name: name.clone(),
                    value: *v as f64,
                    quantity: v.to_string(),
                    index: *i,
                })
                .collect();
            Figure::Bars {
                bars,
                vertical: false,
                metric: "按图中统计量从高到低".into(),
            }
        };
        let sort = self.grid.items.sort.clone();
        let sort_label = sort.as_ref().map_or_else(
            || "原顺序".to_string(),
            |(key, desc)| {
                format!(
                    "按{}{}",
                    column_name(key),
                    if *desc { "降序" } else { "升序" }
                )
            },
        );
        Some(View {
            title,
            key: key.into(),
            query: self.query.clone(),
            pending_only: self.grid.pending_only && self.is_classification(),
            sort,
            sort_label,
            visible: self.grid.items.visible.len(),
            loaded,
            total,
            rank_limit: if self.analysis.all_frequencies {
                None
            } else {
                self.analysis.frequency_limit(project, loaded)
            },
            selected,
            highlighted: self.analysis.marked_rows(),
            selection,
            plot: data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{NetworkOrder, Plot, group_limit, network_limit, years};
    use serde_json::{Value, json};

    #[test]
    fn shared_network_marks_preserve_filtered_indices_score_order_ties_and_center() {
        let records=(0..=60).map(|i|json!({"term_a":"数据","term_b":format!("词{i}"),
            "cooccurrence_count":60-i,"count_unit":"sentence","score_method":"pmi","score":i as f64-55.})).collect::<Vec<_>>();
        let ids = (1..=58).rev().collect::<Vec<_>>();
        let cell = |i: usize, k: &str| &records[i][k];
        let plot = Plot::dynamic("cooccurrence_table__2", &records, &ids, NetworkOrder::Count);
        let network = plot
            .cooccurrence(&records[1], false, network_limit(241.), cell)
            .unwrap();
        assert_eq!(network.total, 58);
        assert_eq!(network.center, "数据");
        assert_eq!(network.metric, "共现句数");
        assert_eq!(
            network.links.iter().map(|e| e.index).collect::<Vec<_>>(),
            (1..=8).collect::<Vec<_>>()
        );
        let saved = serde_json::to_value(textflow_core::figure::Plot::Network(network)).unwrap();
        assert_eq!(saved["kind"], "network");
        assert_eq!(saved["links"][7]["name"], "词8");
        let plot = Plot::dynamic("cooccurrence_table", &records, &ids, NetworkOrder::Score);
        let compact = plot
            .cooccurrence(&records[2], false, network_limit(160.), cell)
            .unwrap();
        assert_eq!(compact.links.len(), 4);
        assert_eq!(compact.metric, "PMI");
        assert_eq!(compact.links[0].index, 58);
        assert!(compact.links[0].strength > compact.links[3].strength);
        let flipped = plot.cooccurrence(&records[2], true, 8, cell).unwrap();
        assert_eq!(flipped.center, "词2");
        assert_eq!(flipped.links[0].name, "数据");
        assert_eq!(flipped.links[0].quantity, "-53.0000");
        let order = Plot::dynamic(
            "cooccurrence_table",
            &records,
            &[7, 6, 1, 2],
            NetworkOrder::Table,
        );
        let first = order.cooccurrence(&records[7], false, 2, cell).unwrap();
        assert_eq!(first.links[0].index, 7);
        assert_eq!(first.links[1].index, 6);
        let rows: Vec<Value> = records
            .into_iter()
            .map(|mut r| {
                r["score"] = 0.into();
                r
            })
            .collect();
        let tied = Plot::dynamic("cooccurrence_table", &rows, &[3, 1, 2], NetworkOrder::Score);
        assert_eq!(tied.neighbors["数据"].best[0].index, 3);
    }
    #[test]
    fn shared_years_points_and_group_count_match_the_visible_subset() {
        let all = (0..20).map(|i| (2000 + i as i64, 7, i)).collect::<Vec<_>>();
        assert_eq!(years(&all, 268., Some(15)), &all[13..17]);
        assert_eq!(years(&all, 268., Some(19)), &all[16..]);
        assert_eq!(group_limit(501.), 8);
        let plot = Plot {
            points: (0..4200).map(|i| (0., 0., 1, i)).collect(),
            ..Default::default()
        };
        let visible = plot.scatter_points(Some(7)).collect::<Vec<_>>();
        assert_eq!(visible.len(), 1401);
        assert_eq!(visible.last().unwrap().3, 7);
        assert_eq!(plot.scatter_points(Some(6)).count(), 1400);
    }
    #[test]
    fn document_mode_uses_the_document_metric_in_both_group_charts() {
        let data = [
            json!({"term":"反例","count_unit":"document","document_count":2,"term_count":100,
            "comparison_document_count":4,"comparison_term_count":72}),
        ];
        for (key, n) in [("group_compare_table", 2), ("keyness_table", 4)] {
            let plot = Plot::prepare(key, &data, &[0]);
            assert_eq!(plot.ranks[0].1, n);
            assert!(plot.title.contains("文档数"));
        }
    }
}
